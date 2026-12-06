import { useEffect, useMemo, useRef, useState } from "react";
import { useStore, wireEngine } from "../lib/store";
import { api, type SearchHit, type SessionRow, type WorktreeRow } from "../lib/engine";
import { sessionTitle } from "../lib/labels";
import { useFocusTrap } from "../lib/focus";
import { useI18n } from "../lib/useI18n";
import { notifyOS, useToast } from "../lib/toast";
import { ChatWorkspace } from "./ChatWorkspace";
import { CommandPalette } from "./CommandPalette";
import { Rules } from "./Rules";
import { DiffReview } from "./DiffReview";
import { SettingsScreen } from "./Settings";
import { ResumePicker } from "./ResumePicker";
import { BottomDrawer } from "./BottomDrawer";
import { WorktreesPanel } from "./WorktreesPanel";
import { Badge, Button, IconButton } from "./primitives";

export type ScreenId = "s01" | "s06" | "s08" | "s10" | "s14";

function dateGroupKey(iso?: string): "today" | "yesterday" | "older" {
  if (!iso) return "older";
  const ts = new Date(iso).getTime();
  if (!Number.isFinite(ts)) return "older";
  const now = new Date();
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const yesterdayStart = todayStart - 86_400_000;
  if (ts >= todayStart) return "today";
  if (ts >= yesterdayStart) return "yesterday";
  return "older";
}

function ToastContainer() {
  const items = useToast((s) => s.items);
  const dismiss = useToast((s) => s.dismiss);
  const { t } = useI18n();
  if (items.length === 0) return null;
  return (
    <div className="k-toasts" aria-live="polite" aria-atomic="false">
      {items.map((item) => (
        <div key={item.id} className={`k-toast k-toast--${item.level}`} role="status">
          <span>{item.text}</span>
          <IconButton label={t("إغلاق")} onClick={() => dismiss(item.id)}>×</IconButton>
        </div>
      ))}
    </div>
  );
}

function formatShortTime(value: string, now: string, lang: string): string {
  const elapsed = Date.now() - new Date(value).getTime();
  if (!Number.isFinite(elapsed) || elapsed < 60_000) return now;
  const rtf = new Intl.RelativeTimeFormat(lang, { numeric: "auto", style: "narrow" });
  const mins = Math.floor(elapsed / 60_000);
  if (mins < 60) return rtf.format(-mins, "minute");
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return rtf.format(-hrs, "hour");
  const days = Math.floor(hrs / 24);
  return rtf.format(-days, "day");
}

function DeleteSessionDialog(props: { session: SessionRow; onCancel: () => void; onConfirm: () => void }) {
  const { t, tf } = useI18n();
  const [draft, setDraft] = useState("");
  const cancelRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const title = sessionTitle(props.session.title);
  useFocusTrap(dialogRef, true, props.onCancel);
  useEffect(() => cancelRef.current?.focus(), []);

  return (
    <div className="k-scrim">
      <div ref={dialogRef} className="k-dialog" role="dialog" aria-modal="true" aria-labelledby="delete-session-title">
        <h2 id="delete-session-title">{t("حذف الجلسة")}</h2>
        <p>{tf("اكتب اسم الجلسة «{title}» لتأكيد الحذف. لا يمكن التراجع عن هذا الإجراء.", { title })}</p>
        <label className="k-field"><span className="k-label">{t("اسم الجلسة")}</span>
          <input className="k-input" value={draft} onChange={(event) => setDraft(event.target.value)} autoComplete="off" />
        </label>
        <div className="k-dialog__actions">
          <button ref={cancelRef} type="button" className="k-btn k-btn--secondary k-btn--md" onClick={props.onCancel}>{t("إلغاء")}</button>
          <Button variant="danger" disabled={draft !== title} onClick={props.onConfirm}>{t("حذف نهائي")}</Button>
        </div>
      </div>
    </div>
  );
}

export function Shell() {
  const s = useStore();
  const route = s.screen;
  const setScreen = s.setScreen;

  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [inspectorOpen, setInspectorOpen] = useState(false);
  const [inspectorTab, setInspectorTab] = useState<"context" | "tasks" | "extensions">("context");
  const [resumeOpen, setResumeOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [worktrees, setWorktrees] = useState<WorktreeRow[]>([]);
  const [deleteTarget, setDeleteTarget] = useState<SessionRow>();
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [searched, setSearched] = useState(false);
  const [customTitles, setCustomTitles] = useState<Record<string, string>>({});
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingValue, setEditingValue] = useState("");
  const [theme, setTheme] = useState<"light" | "dark">(() =>
    document.documentElement.getAttribute("data-theme") === "light" ? "light" : "dark",
  );

  const resumeRef = useRef<HTMLDivElement>(null);
  useFocusTrap(resumeRef, resumeOpen, () => setResumeOpen(false));

  const { t, lang, setLang } = useI18n();
  const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

  function displayTitle(row: SessionRow): string {
    return customTitles[row.id] || sessionTitle(row.title);
  }

  function startRename(row: SessionRow) {
    setEditingId(row.id);
    setEditingValue(displayTitle(row));
  }

  async function commitRename(id: string) {
    const trimmed = editingValue.trim();
    setEditingId(null);
    if (!trimmed) return;
    setCustomTitles((prev) => ({ ...prev, [id]: trimmed }));
    if (s.activeProject) {
      try {
        await api.renameSession(s.activeProject.id, id, trimmed);
        const sessions = await api.listSessions(s.activeProject.id);
        useStore.setState((st) => ({
          sessions,
          activeSession:
            st.activeSession?.id === id ? { ...st.activeSession, title: trimmed } : st.activeSession,
        }));
      } catch (e) {
        useToast.getState().push(String(e), "error");
        return;
      }
    }
    useToast.getState().push(t("تمت إعادة التسمية"), "success");
  }

  function toggleTheme() {
    const next = theme === "dark" ? "light" : "dark";
    setTheme(next);
    document.documentElement.setAttribute("data-theme", next);
    try { localStorage.setItem("kiri.theme", next); } catch { /* ignore */ }
  }

  const toggleThemeRef = useRef(toggleTheme);
  toggleThemeRef.current = toggleTheme;

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (!(event.ctrlKey || event.metaKey)) return;
      const key = event.key.toLowerCase();
      if (key === "k" && !event.shiftKey) {
        event.preventDefault();
        setPaletteOpen((v) => !v);
      } else if (key === "n" && !event.shiftKey) {
        event.preventDefault();
        setScreen("s01");
        void useStore.getState().newSession();
      } else if (key === "b" && !event.shiftKey) {
        event.preventDefault();
        setSidebarOpen((v) => !v);
      } else if (key === "d" && event.shiftKey) {
        event.preventDefault();
        toggleThemeRef.current();
      } else if ((event.code === "Backquote" || key === "`") && !event.shiftKey) {
        event.preventDefault();
        setDrawerOpen((v) => !v);
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [setScreen]);

  const needsApproval =
    s.stream.prompts.some((p) => p.status === "pending") ||
    s.stream.questions.some((q) => q.status === "pending");
  const prevStatus = useRef(s.stream.status);
  const hadPending = useRef(needsApproval);

  useEffect(() => {
    if (needsApproval && !hadPending.current && document.hidden) {
      notifyOS(t("بانتظار موافقتك"), t("مطلوب إذن لتشغيل أداة أو الإجابة"));
    }
    hadPending.current = needsApproval;

    if (prevStatus.current === "running" && s.stream.status !== "running" && document.hidden) {
      const label = s.activeSession ? displayTitle(s.activeSession) : t("محادثة جديدة");
      if (s.stream.status === "error") {
        notifyOS(t("توقفت الجلسة بخطأ"), label);
      } else {
        notifyOS(t("انتهى الوكيل من العمل"), label);
      }
    }
    prevStatus.current = s.stream.status;
  });

  useEffect(() => {
    if (!s.activeProject || !inTauri) {
      setWorktrees([]);
      return;
    }
    let alive = true;
    void api
      .listWorktrees(s.activeProject.id)
      .then((res) => {
        if (alive) setWorktrees(res.isGitRepo ? res.worktrees : []);
      })
      .catch(() => {
        if (alive) setWorktrees([]);
      });
    return () => {
      alive = false;
    };
  }, [s.activeProject, route, inTauri]);

  const sessionGroups = useMemo(() => {
    const groups: { key: "today" | "yesterday" | "older"; label: string; rows: SessionRow[] }[] = [
      { key: "today", label: t("اليوم"), rows: [] },
      { key: "yesterday", label: t("الأمس"), rows: [] },
      { key: "older", label: t("أقدم"), rows: [] },
    ];
    for (const row of s.sessions) {
      const g = dateGroupKey(row.updatedAt);
      const bucket = groups.find((x) => x.key === g) ?? groups[2];
      bucket.rows.push(row);
    }
    return groups.filter((g) => g.rows.length > 0);
  }, [s.sessions, t]);

  useEffect(() => {
    void useStore.getState().bootstrap();
    void useStore.getState().loadProviders();
    let unwire: (() => void) | undefined;
    void wireEngine()
      .then((fn) => { unwire = fn; })
      .catch(() => {
        if (inTauri && !useStore.getState().error) {
          useStore.setState({ error: t("تعذّر الوصول إلى مضيف kiri. هذه الواجهة تعمل داخل تطبيق kiri فقط.") });
        }
      });
    return () => unwire?.();
  }, [inTauri, t]);

  async function search() {
    if (!s.activeProject || !query.trim()) return;
    try {
      setHits(await api.searchBlocks(s.activeProject.id, query.trim()));
      setSearched(true);
    } catch (e) {
      setHits([]);
      setSearched(true);
      useStore.setState({ error: String(e) });
    }
  }

  function openSession(row: SessionRow) {
    setScreen("s01");
    void s.selectSession(row);
    if (window.innerWidth <= 820) setSidebarOpen(false);
  }

  async function forkSessionRow(row: SessionRow) {
    if (!s.activeProject) return;
    try {
      await api.spawnSession({
        projectId: s.activeProject.id,
        cwd: s.activeProject.path,
        permissionMode: row.permissionMode || s.stream.permissionMode || "default",
        forkOf: row.id,
        providerId: s.activeProvider?.id,
      });
      await s.selectProject(s.activeProject);
      setScreen("s01");
    } catch (e) {
      useStore.setState({ error: String(e) });
    }
  }

  const noProviders = inTauri && s.providers.length === 0 && route !== "s14";
  const pageTitle =
    route === "s08" ? t("مراجعة التغييرات") :
    route === "s06" ? t("القواعد") :
    route === "s10" ? t("فروع العمل (Worktrees)") :
    route === "s14" ? t("الإعدادات") :
    s.activeSession ? displayTitle(s.activeSession) : t("محادثة جديدة");

  return (
    <div className="k-studio">
      <header className="k-topbar">
        <div className="k-topbar__start">
          <button
            type="button"
            className="k-iconbtn"
            onClick={() => setSidebarOpen((v) => !v)}
            title={t("الجلسات")}
            aria-label={t("الجلسات")}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" aria-hidden="true">
              <rect x="3" y="4" width="18" height="16" rx="2" stroke="currentColor" strokeWidth="1.7" />
              <path d="M9 4v16" stroke="currentColor" strokeWidth="1.7" />
            </svg>
          </button>

          <button type="button" className="k-brand k-brand--btn" onClick={() => setScreen("s01")}>
            <span className="k-brand__mark" aria-hidden="true">k</span>
          </button>

          <div className="k-project-pill">
            {s.projects.length > 0 ? (
              <select
                className="k-project-pill__select"
                aria-label={t("المشروع")}
                value={s.activeProject?.id ?? ""}
                onChange={(event) => {
                  const project = s.projects.find((item) => item.id === event.target.value);
                  if (project) void s.selectProject(project);
                }}
              >
                {s.projects.map((project) => (
                  <option key={project.id} value={project.id}>{project.name}</option>
                ))}
              </select>
            ) : null}
            <button
              type="button"
              className="k-project-pill__btn"
              onClick={() => void s.pickProject()}
              title={s.activeProject ? t("تغيير مجلد المشروع") : t("فتح مشروع")}
            >
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                <path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z" stroke="currentColor" strokeWidth="1.7" />
              </svg>
              {s.projects.length === 0 ? <span>{t("فتح مشروع")}</span> : null}
            </button>
          </div>

          <span className="k-topbar__sep" aria-hidden="true">/</span>
          <span className="k-topbar__crumb">{pageTitle}</span>

          {worktrees.length > 1 ? (
            <select
              className="k-project-pill__select k-wt-select"
              aria-label={t("شجرة العمل النشطة")}
              value={s.activeWorktree || s.activeProject?.path || ""}
              onChange={(event) => {
                const chosen = event.target.value;
                s.setActiveWorktree(chosen === s.activeProject?.path ? undefined : chosen);
              }}
            >
              {worktrees.map((wt) => (
                <option key={wt.path} value={wt.path}>
                  {wt.isMain ? t("المسار الرئيسي") : wt.branch || wt.path}
                </option>
              ))}
            </select>
          ) : null}
        </div>

        <div className="k-topbar__end">
          {needsApproval ? (
            <Badge variant="warning">{t("بانتظار الموافقة")}</Badge>
          ) : s.stream.status === "running" ? (
            <Badge variant="running"><span className="k-dot" aria-hidden="true" />{t("يعمل")}</Badge>
          ) : null}

          <button
            type="button"
            className={`k-pillbtn ${drawerOpen ? "is-active" : ""}`}
            onClick={() => setDrawerOpen((v) => !v)}
            aria-pressed={drawerOpen}
            title={t("الطرفية والمشكلات (Ctrl+`)")}
          >
            <span>{t("الطرفية")}</span>
            {s.diagnostics.length > 0 ? <Badge variant="warning">{s.diagnostics.length}</Badge> : null}
          </button>

          <button
            type="button"
            className="k-pillbtn"
            onClick={() => setPaletteOpen(true)}
            title={t("لوحة الأوامر (Ctrl+K)")}
          >
            <span dir="ltr">Ctrl+K</span>
          </button>

          {route === "s01" ? (
            <button
              type="button"
              className={`k-pillbtn ${inspectorOpen ? "is-active" : ""}`}
              onClick={() => setInspectorOpen((v) => !v)}
              aria-pressed={inspectorOpen}
              title={t("المفتش")}
            >
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                <rect x="3" y="4" width="18" height="16" rx="2" stroke="currentColor" strokeWidth="1.7" />
                <path d="M15 4v16" stroke="currentColor" strokeWidth="1.7" />
              </svg>
              <span>{t("المفتش")}</span>
            </button>
          ) : null}

          <button
            type="button"
            className="k-pillbtn"
            onClick={() => setLang(lang === "ar" ? "en" : "ar")}
            title={t("اللغة")}
          >
            <span>{lang === "ar" ? "EN" : "عربي"}</span>
          </button>

          <IconButton
            label={theme === "dark" ? t("فاتح") : t("داكن")}
            onClick={toggleTheme}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" aria-hidden="true">
              {theme === "dark" ? (
                <path d="M12 3v2m0 14v2M4.9 4.9l1.4 1.4m11.4 11.4 1.4 1.4M3 12h2m14 0h2M4.9 19.1l1.4-1.4m11.4-11.4 1.4-1.4M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8Z" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
              ) : (
                <path d="M20 14.5A8 8 0 0 1 9.5 4 8 8 0 1 0 20 14.5Z" stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round" />
              )}
            </svg>
          </IconButton>
        </div>
      </header>

      <div className="k-studio__notices">
        {noProviders ? (
          <div className="k-notice k-notice--warning k-notice--row" role="status">
            <span>{t("لم يتم تحميل أي مزود خدمة بعد. افتح الإعدادات وأضف مزودًا واحدًا على الأقل لبدء جلسة.")}</span>
            <Button size="sm" variant="secondary" onClick={() => setScreen("s14")}>{t("الإعدادات")}</Button>
          </div>
        ) : null}
        {s.error ? (
          <div className="k-notice k-notice--error k-notice--row" role="alert">
            <span>{s.error}</span>
            <IconButton label={t("إغلاق")} onClick={() => useStore.setState({ error: undefined })}>×</IconButton>
          </div>
        ) : null}
        {s.lagged > 0 ? (
          <div className="k-notice k-notice--info k-notice--row" role="status">
            <span>{t("تمت إعادة مزامنة الأحداث المتأخرة.")}</span>
            <IconButton label={t("إغلاق")} onClick={() => useStore.setState({ lagged: 0 })}>×</IconButton>
          </div>
        ) : null}
      </div>

      <div className={`k-shell-grid ${sidebarOpen ? "" : "no-sidebar"}`}>
        {sidebarOpen ? (
          <>
            <button className="k-sessions-scrim" aria-label={t("إغلاق الجلسات")} onClick={() => setSidebarOpen(false)} />
            <aside className="k-sidebar is-open" aria-label={t("المشاريع والجلسات")}>
              <div className="k-sidebar__nav">
                <button
                  type="button"
                  className="k-sideitem k-sideitem--primary"
                  onClick={() => { setScreen("s01"); void s.newSession(); }}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M12 5v14M5 12h14" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" /></svg>
                  <span>{t("+ جلسة جديدة")}</span>
                </button>
                <button
                  type="button"
                  className={`k-sideitem ${route === "s08" ? "is-active" : ""}`}
                  onClick={() => setScreen("s08")}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M8 3H4a1 1 0 0 0-1 1v4m13-5h4a1 1 0 0 1 1 1v4M3 16v4a1 1 0 0 0 1 1h4m13-5v4a1 1 0 0 1-1 1h-4M8 8l8 8m0-8-8 8" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" /></svg>
                  <span>{t("مراجعة التغييرات")}</span>
                </button>
                <button
                  type="button"
                  className={`k-sideitem ${route === "s06" ? "is-active" : ""}`}
                  onClick={() => setScreen("s06")}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M12 3 4 6v5c0 5 3.4 8.4 8 10 4.6-1.6 8-5 8-10V6l-8-3Zm-3 9 2 2 4-4" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" /></svg>
                  <span>{t("القواعد")}</span>
                </button>
                <button
                  type="button"
                  className={`k-sideitem ${route === "s10" ? "is-active" : ""}`}
                  onClick={() => setScreen("s10")}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M6 3v12M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6Zm12-12a9 9 0 0 1-9 9" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" /></svg>
                  <span>{t("فروع العمل (Worktrees)")}</span>
                </button>
                <button
                  type="button"
                  className="k-sideitem"
                  onClick={() => setResumeOpen(true)}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M4 7v5h5M4.8 11a7.5 7.5 0 1 0 .8-5.2L4 8M12 7v5l3 2" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" /></svg>
                  <span>{t("استئناف جلسة")}</span>
                </button>
              </div>

              <div className="k-session-search">
                <svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><circle cx="11" cy="11" r="7" stroke="currentColor" strokeWidth="1.6" /><path d="m16 16 4 4" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" /></svg>
                <input
                  value={query}
                  onChange={(event) => { setQuery(event.target.value); setHits([]); setSearched(false); }}
                  onKeyDown={(event) => { if (event.key === "Enter") void search(); }}
                  placeholder={t("ابحث في المحادثات")}
                  aria-label={t("بحث في المحادثات")}
                />
              </div>

              <div className="k-sidebar__sessions k-scroll">
                <div className="k-sidebar__caption">
                  <span>{hits.length > 0 || searched ? t("نتائج البحث") : t("المحادثات")}</span>
                  {s.loading ? <span>{t("جارٍ التحميل…")}</span> : null}
                </div>

                {hits.length === 0 && searched ? <p className="k-note">{t("لا توجد نتائج مطابقة.")}</p> : null}
                {hits.length > 0 ? (
                  <ul className="k-slist" role="list">
                    {hits.map((hit) => (
                      <li key={`${hit.messageId}-${hit.blockId}`}>
                        <button type="button" className="k-srow" onClick={() => {
                          const row = s.sessions.find((session) => session.id === hit.sessionId);
                          if (row) openSession(row);
                        }}>
                          <span className="k-srow__t">{hit.sessionTitle ?? hit.sessionId}</span>
                          <span className="k-srow__snippet">{hit.snippet}</span>
                        </button>
                      </li>
                    ))}
                  </ul>
                ) : null}

                {!searched && s.sessions.length === 0 ? (
                  <p className="k-note" style={{ padding: "8px 6px" }}>{t("أنشئ جلسة جديدة، وستجدها محفوظة هنا.")}</p>
                ) : null}
                {!searched && s.sessions.length > 0 ? (
                  <div className="k-sidebar__groups">
                    {sessionGroups.map((group) => (
                      <div key={group.key} className="k-sidebar__group">
                        <div className="k-sidebar__group-label">{group.label}</div>
                        <ul className="k-slist" role="list">
                          {group.rows.map((row) => {
                            const isActive = route === "s01" && s.activeSession?.id === row.id;
                            const isLive = isActive && s.stream.status === "running";
                            return (
                              <li key={row.id} className={`k-srow-item ${isActive ? "is-active" : ""}`}>
                                {editingId === row.id ? (
                                  <input
                                    className="k-rename-input"
                                    value={editingValue}
                                    autoFocus
                                    aria-label={t("إعادة تسمية الجلسة")}
                                    onChange={(event) => setEditingValue(event.target.value)}
                                    onBlur={() => commitRename(row.id)}
                                    onKeyDown={(event) => {
                                      if (event.key === "Enter") commitRename(row.id);
                                      if (event.key === "Escape") setEditingId(null);
                                    }}
                                  />
                                ) : (
                                  <a
                                    href={`#session-${row.id}`}
                                    className="k-srow k-srow--compact"
                                    aria-current={isActive ? "page" : undefined}
                                    onClick={(event) => { event.preventDefault(); openSession(row); }}
                                    onDoubleClick={(event) => { event.preventDefault(); startRename(row); }}
                                  >
                                    {isLive || row.status === "active" ? <span className="k-dot" aria-hidden="true" /> : null}
                                    <span className="k-srow__t">{displayTitle(row)}</span>
                                    <span className="k-srow__time">{formatShortTime(row.updatedAt, t("الآن"), lang)}</span>
                                  </a>
                                )}
                                <div className="k-srow-item__actions">
                                  <IconButton label={t("إعادة تسمية")} onClick={() => startRename(row)}>
                                    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                                      <path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4 12.5-12.5Z" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
                                    </svg>
                                  </IconButton>
                                  <IconButton label={t("تفرّع")} onClick={() => void forkSessionRow(row)}>
                                    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                                      <circle cx="6" cy="6" r="2.5" stroke="currentColor" strokeWidth="1.7" />
                                      <circle cx="18" cy="6" r="2.5" stroke="currentColor" strokeWidth="1.7" />
                                      <circle cx="12" cy="18" r="2.5" stroke="currentColor" strokeWidth="1.7" />
                                      <path d="M6 8.5v2a3 3 0 0 0 3 3h6a3 3 0 0 0 3-3v-2M12 13.5v2" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
                                    </svg>
                                  </IconButton>
                                  <IconButton label={t("حذف")} onClick={() => setDeleteTarget(row)}>×</IconButton>
                                </div>
                              </li>
                            );
                          })}
                        </ul>
                      </div>
                    ))}
                  </div>
                ) : null}
              </div>

              <div className="k-sidebar__footer">
                <button
                  type="button"
                  className={`k-sideitem ${route === "s14" ? "is-active" : ""}`}
                  onClick={() => setScreen("s14")}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8Zm0-5v3m0 12v3M3 12h3m12 0h3M5.6 5.6l2.1 2.1m8.6 8.6 2.1 2.1m0-12.8-2.1 2.1m-8.6 8.6-2.1 2.1" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" /></svg>
                  <span>{t("الإعدادات")}</span>
                </button>
              </div>
            </aside>
          </>
        ) : null}

        <div className="k-studio__body">
          <div className="k-studio__view">
            {route === "s01" ? (
              <ChatWorkspace
                inspectorOpen={inspectorOpen}
                inspectorTab={inspectorTab}
                onChangeInspector={(tab) => { setInspectorTab(tab); setInspectorOpen(true); }}
                onCloseInspector={() => setInspectorOpen(false)}
              />
            ) : null}
            {route === "s06" ? <Rules /> : null}
            {route === "s08" ? <DiffReview /> : null}
            {route === "s10" ? <WorktreesPanel /> : null}
            {route === "s14" ? <SettingsScreen /> : null}
          </div>
          <BottomDrawer open={drawerOpen} onClose={() => setDrawerOpen(false)} />
        </div>
      </div>

      {resumeOpen ? (
        <div className="k-scrim" onClick={(e) => { if (e.target === e.currentTarget) setResumeOpen(false); }}>
          <div ref={resumeRef} className="k-dialog k-dialog--modal" role="dialog" aria-modal="true">
            <div className="k-dialog__head">
              <h2>{t("استئناف جلسة")}</h2>
              <IconButton label={t("إغلاق")} onClick={() => setResumeOpen(false)}>×</IconButton>
            </div>
            <div className="k-dialog__body k-scroll">
              <ResumePicker />
            </div>
          </div>
        </div>
      ) : null}

      {deleteTarget ? <DeleteSessionDialog session={deleteTarget} onCancel={() => setDeleteTarget(undefined)} onConfirm={() => { void s.deleteSession(deleteTarget); setDeleteTarget(undefined); }} /> : null}

      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        onToggleSidebar={() => setSidebarOpen((v) => !v)}
        onToggleInspector={() => setInspectorOpen((v) => !v)}
        onToggleTheme={toggleTheme}
        onOpenResume={() => setResumeOpen(true)}
      />

      <ToastContainer />
    </div>
  );
}
