import { useEffect, useState } from "react";
import { api, type GitDiffScopeResult, type WorktreeRow } from "../lib/engine";
import { useStore } from "../lib/store";
import { useI18n } from "../lib/useI18n";
import { useToast } from "../lib/toast";
import { Badge, Button, EmptyState, Mono } from "./primitives";

export function WorktreesPanel() {
  const { t, tf } = useI18n();
  const s = useStore();
  const project = s.activeProject;
  const pushToast = useToast((st) => st.push);

  const [isGitRepo, setIsGitRepo] = useState(true);
  const [rows, setRows] = useState<WorktreeRow[]>([]);
  const [branch, setBranch] = useState("");
  const [baseRef, setBaseRef] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const [diffTarget, setDiffTarget] = useState<string>();
  const [diffScope, setDiffScope] = useState<"working" | "committed" | "branch">("working");
  const [diffData, setDiffData] = useState<GitDiffScopeResult>();

  async function refresh() {
    if (!project) return;
    try {
      const res = await api.listWorktrees(project.id);
      setIsGitRepo(res.isGitRepo);
      setRows(res.worktrees);
      setError("");
    } catch (e) {
      setError(String(e));
    }
  }

  useEffect(() => {
    void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [project?.id]);

  async function create(e: React.FormEvent) {
    e.preventDefault();
    if (!project || !branch.trim()) return;
    setBusy(true);
    setError("");
    try {
      const res = await api.createWorktree(project.id, branch.trim(), baseRef.trim() || undefined);
      setBranch("");
      setBaseRef("");
      pushToast(tf("تم إنشاء شجرة العمل {branch}", { branch: res.branch }), "success");
      await refresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function launchInWorktree(wt: WorktreeRow) {
    s.setActiveWorktree(wt.isMain ? undefined : wt.path);
    s.setScreen("s01");
    await s.newSession();
  }

  async function loadDiff(path: string, scope: "working" | "committed" | "branch") {
    if (!project) return;
    setDiffTarget(path);
    setDiffScope(scope);
    try {
      const res = await api.gitDiffScope(project.id, scope, path);
      setDiffData(res);
    } catch (e) {
      setError(String(e));
    }
  }

  async function remove(wt: WorktreeRow, force = false) {
    if (!project) return;
    setBusy(true);
    setError("");
    try {
      await api.removeWorktree(project.id, wt.path, force);
      if (s.activeWorktree === wt.path) {
        s.setActiveWorktree(undefined);
      }
      if (diffTarget === wt.path) {
        setDiffTarget(undefined);
        setDiffData(undefined);
      }
      pushToast(t("تمت إزالة شجرة العمل"), "success");
      await refresh();
    } catch (e) {
      const msg = String(e);
      if (!force && msg.toLowerCase().includes("dirty")) {
        setError(`${msg} (${t("استخدم الإزالة القسرية إذا كنت متأكداً")})`);
      } else {
        setError(msg);
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="k-main k-main--page">
      <section className="k-page">
        <header className="k-page__head">
          <h1>{t("فروع العمل المتوازية (Worktrees)")}</h1>
          <p className="k-note">
            {t("أنشئ نسخ عمل Git معزولة لتشغيل عدة جلسات وكيل بالتوازي ومراجعة فروقات كل فرع قبل حذفه.")}
          </p>
        </header>

        {error ? <div className="k-notice k-notice--error" role="alert">{error}</div> : null}

        {!project ? (
          <EmptyState
            title={t("لا يوجد مشروع مفتوح")}
            body={t("افتح مجلد مشروع Git لإدارة أشجار العمل المتوازية.")}
          />
        ) : !isGitRepo ? (
          <EmptyState title={t("المجلد ليس مستودع Git.")} body={t("أنشئ مستودع Git أولاً لتفعيل أشجار العمل المتوازية.")} />
        ) : (
          <>
            <form className="k-worktree-form" onSubmit={(e) => void create(e)}>
              <label className="k-field">
                <span className="k-label">{t("اسم الفرع الجديد")}</span>
                <input
                  className="k-input"
                  dir="ltr"
                  value={branch}
                  onChange={(e) => setBranch(e.target.value)}
                  placeholder="feat/parallel-task"
                  required
                />
              </label>
              <label className="k-field">
                <span className="k-label">{t("المرجع الأساسي (اختياري)")}</span>
                <input
                  className="k-input"
                  dir="ltr"
                  value={baseRef}
                  onChange={(e) => setBaseRef(e.target.value)}
                  placeholder="HEAD"
                />
              </label>
              <Button variant="primary" type="submit" busy={busy} disabled={busy || !branch.trim()}>
                {t("إنشاء شجرة عمل")}
              </Button>
            </form>

            <ul className="k-filelist" role="list" style={{ marginTop: 14 }}>
              {rows.map((wt) => {
                const isSelected = (s.activeWorktree || project.path) === wt.path;
                return (
                  <li key={wt.path} className="k-worktree-row">
                    <div className="k-worktree-row__info">
                      <div className="k-worktree-row__title">
                        <Badge variant={wt.isMain ? "info" : "success"}>
                          {wt.isMain ? t("المسار الرئيسي") : wt.branch || "(detached)"}
                        </Badge>
                        {isSelected ? <Badge variant="warning">{t("نشط")}</Badge> : null}
                        <span className="k-meta k-mono">{wt.head.slice(0, 8)}</span>
                      </div>
                      <Mono>{wt.path}</Mono>
                    </div>
                    <div className="k-worktree-row__actions">
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => void launchInWorktree(wt)}
                      >
                        {t("جلسة جديدة هنا")}
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => void loadDiff(wt.path, "working")}
                      >
                        {t("معاينة الفروقات")}
                      </Button>
                      {!wt.isMain ? (
                        <Button
                          size="sm"
                          variant="danger"
                          disabled={busy}
                          onClick={() => void remove(wt, false)}
                        >
                          {t("إزالة")}
                        </Button>
                      ) : null}
                    </div>
                  </li>
                );
              })}
            </ul>

            {diffTarget ? (
              <section className="k-turngroup" style={{ marginTop: 16 }}>
                <header className="k-turngroup__head">
                  <Mono>{diffTarget}</Mono>
                  <div className="k-tabs" role="tablist">
                    {(
                      [
                        ["working", t("تغييرات العمل")],
                        ["committed", t("آخر التزام")],
                        ["branch", t("تغييرات الفرع")],
                      ] as const
                    ).map(([id, label]) => (
                      <button
                        key={id}
                        type="button"
                        role="tab"
                        aria-selected={diffScope === id}
                        className={`k-tab ${diffScope === id ? "is-active" : ""}`}
                        onClick={() => void loadDiff(diffTarget, id)}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </header>
                {diffData && diffData.diff.trim() ? (
                  <pre className="k-code k-mono" dir="ltr" style={{ maxHeight: 360, overflow: "auto", padding: 12 }}>
                    {diffData.diff}
                  </pre>
                ) : (
                  <p className="k-note">{t("لا تغييرات في هذا النطاق.")}</p>
                )}
              </section>
            ) : null}
          </>
        )}
      </section>
    </main>
  );
}
