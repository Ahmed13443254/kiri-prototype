// S08 Diff review: what a turn changed on disk, with per-file restore.
//
// The engine records the pre-edit body by content hash before a file tool runs
// (recordCheckpoint). This screen lists those checkpoints and can put a file
// back the way it was before the turn -- a real restore through the host, not
// a re-rendered view of the diff.

import { useEffect, useRef, useState } from "react";
import { api, type CheckpointRow, type GitDiffScopeResult } from "../lib/engine";
import { Badge, Button, EmptyState, Mono } from "./primitives";
import { DiffView } from "./DiffView";
import { useFocusTrap } from "../lib/focus";
import { useStore } from "../lib/store";
import { useI18n } from "../lib/useI18n";

type PendingRestore =
  | { kind: "turn"; turnId: number; files: number }
  | { kind: "file"; checkpointId: string; path: string };

function RestoreDialog(props: { pending: PendingRestore; onCancel: () => void; onConfirm: () => void }) {
  const { t, tf } = useI18n();
  const dialog = useRef<HTMLDivElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  useFocusTrap(dialog, true, props.onCancel);

  useEffect(() => {
    cancelRef.current?.focus();
  }, []);

  return (
    <div className="k-scrim">
      <div ref={dialog} className="k-dialog" role="alertdialog" aria-modal="true" aria-labelledby="restore-title">
        <h2 id="restore-title">{t("تأكيد الاسترجاع")}</h2>
        <p>
          {props.pending.kind === "turn"
            ? tf("سيُعاد {n} ملف إلى ما قبل الدور {turn}. أي تعديلات لاحقة على هذه الملفات ستُفقد.", {
                n: props.pending.files,
                turn: props.pending.turnId,
              })
            : tf("سيُعاد الملف {path} إلى ما قبل التعديل. أي تعديلات لاحقة عليه ستُفقد.", {
                path: props.pending.path,
              })}
        </p>
        <div className="k-dialog__actions">
          <button ref={cancelRef} type="button" className="k-btn k-btn--secondary k-btn--md" onClick={props.onCancel}>
            {t("إلغاء")}
          </button>
          <Button variant="danger" onClick={props.onConfirm}>{t("تأكيد الاسترجاع")}</Button>
        </div>
      </div>
    </div>
  );
}

export function DiffReview() {
  const { t, tf } = useI18n();
  const project = useStore((s) => s.activeProject);
  const activeWorktree = useStore((s) => s.activeWorktree);
  const session = useStore((s) => s.activeSession);
  const [rows, setRows] = useState<CheckpointRow[]>([]);
  const [scopeTab, setScopeTab] = useState<"checkpoints" | "working" | "committed" | "branch">("checkpoints");
  const [gitDiff, setGitDiff] = useState<GitDiffScopeResult>();
  const [error, setError] = useState<string>();
  const [report, setReport] = useState<string>();
  const [busy, setBusy] = useState<number | null>(null);
  const [busyFile, setBusyFile] = useState<string>();
  const [pending, setPending] = useState<PendingRestore>();

  async function restoreFile(checkpointId: string) {
    if (!project || !session) return;
    setBusyFile(checkpointId);
    try {
      const r = await api.restoreCheckpointFile(project.id, session.id, checkpointId);
      setReport(r.deleted ? tf("حُذف {path}", { path: r.path }) : tf("أُعيد {path}", { path: r.path }));
      setError(undefined);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyFile(undefined);
    }
  }

  useEffect(() => {
    let alive = true;
    async function load() {
      if (!project || !session) {
        setRows([]);
        return;
      }
      try {
        const next = await api.listCheckpoints(project.id, session.id);
        if (alive) {
          setRows(next);
          setError(undefined);
        }
      } catch (e) {
        if (alive) setError(String(e));
      }
    }
    void load();
    return () => {
      alive = false;
    };
  }, [project?.id, session?.id]);

  async function restore(turnId: number) {
    if (!project || !session) return;
    setBusy(turnId);
    try {
      const r = await api.restoreCheckpoint(project.id, session.id, turnId);
      setReport(
        tf("أُعيد {n} ملف", { n: r.written.length }) +
          (r.deleted.length
            ? tf(" · حُذف {n} ملف أُنشئ بعد الدور", { n: r.deleted.length })
            : ""),
      );
      setError(undefined);
    } catch (e) {
      setError(String(e));
      setReport(undefined);
    } finally {
      setBusy(null);
    }
  }

  useEffect(() => {
    let alive = true;
    async function loadScope() {
      if (!project || scopeTab === "checkpoints") {
        setGitDiff(undefined);
        return;
      }
      try {
        const res = await api.gitDiffScope(project.id, scopeTab, activeWorktree);
        if (!alive) return;
        setGitDiff(res);
      } catch (e) {
        if (!alive) return;
        setError(String(e));
      }
    }
    void loadScope();
    return () => {
      alive = false;
    };
  }, [project?.id, scopeTab, activeWorktree]);

  const turns = [...new Set(rows.map((r) => r.turnId ?? 0))].sort((a, b) => b - a);

  return (
    <main className="k-main k-main--page">
      <section className="k-page">
        <header className="k-page__head">
          <h1>{t("الفروقات والاستعادة")}</h1>
          <p className="k-note">
            {t("نقطة استرجاع لكل دور عدّل ملفًا. المحتوى مخزّن بالبصمة (")}
            <Mono>SHA-256</Mono>
            {t(")، فالملف المتطابق لا يُنسخ مرتين.")}
          </p>
          <div className="k-tabs" role="tablist" style={{ marginTop: 10 }}>
            {(
              [
                ["checkpoints", t("نقاط الاسترجاع")],
                ["working", t("تغييرات العمل")],
                ["committed", t("آخر التزام")],
                ["branch", t("تغييرات الفرع")],
              ] as const
            ).map(([id, label]) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={scopeTab === id}
                className={`k-tab ${scopeTab === id ? "is-active" : ""}`}
                onClick={() => setScopeTab(id)}
              >
                {label}
              </button>
            ))}
          </div>
        </header>

        {error ? <div className="k-notice k-notice--error" role="alert">{error}</div> : null}
        {report ? <div className="k-notice k-notice--info" role="status">{report}</div> : null}

        {scopeTab !== "checkpoints" ? (
          !project ? (
            <EmptyState
              title={t("لا جلسة مفتوحة")}
              body={t("اختر جلسة من الشاشة الأولى، ثم عُد هنا لمراجعة ما عدّله المحرك على القرص.")}
            />
          ) : !gitDiff ? (
            <p className="k-note">{t("جارٍ التحميل…")}</p>
          ) : !gitDiff.isGitRepo ? (
            <EmptyState title={t("المجلد ليس مستودع Git.")} body={t("لا تغييرات في هذا النطاق.")} />
          ) : gitDiff.files.length === 0 && !gitDiff.diff.trim() ? (
            <EmptyState title={t("لا تعديلات بعد")} body={t("لا تغييرات في هذا النطاق.")} />
          ) : (
            <div className="k-turns">
              <section className="k-turngroup">
                <header className="k-turngroup__head">
                  <Badge variant="info">{tf("{n} ملف", { n: gitDiff.files.length })}</Badge>
                </header>
                <ul className="k-filelist" role="list">
                  {gitDiff.files.map((f) => (
                    <li key={f.path}>
                      <Mono>{f.path}</Mono>
                      <Badge variant="success">+{f.additions}</Badge>
                      <Badge variant="neutral">-{f.deletions}</Badge>
                    </li>
                  ))}
                </ul>
                {gitDiff.diff.trim() ? (
                  <pre className="k-code k-mono" dir="ltr" style={{ maxHeight: 420, overflow: "auto", padding: 12 }}>
                    {gitDiff.diff}
                  </pre>
                ) : null}
              </section>
            </div>
          )
        ) : !session ? (
          <EmptyState
            title={t("لا جلسة مفتوحة")}
            body={t("اختر جلسة من الشاشة الأولى، ثم عُد هنا لمراجعة ما عدّله المحرك على القرص.")}
          />
        ) : rows.length === 0 ? (
          <EmptyState
            title={t("لا تعديلات بعد")}
            body={t("كل كتابة أو تعديل يقوم به المحرك يسجّل نسخة ما قبل التعديل هنا.")}
          />
        ) : (
          <div className="k-turns">
            {turns.map((turn) => (
              <section key={turn} className="k-turngroup">
                <header className="k-turngroup__head">
                  <h2>{tf("الدور {n}", { n: turn || "—" })}</h2>
                  <Badge variant="info">
                    {tf("{n} ملف", { n: rows.filter((r) => (r.turnId ?? 0) === turn).length })}
                  </Badge>
                  <Button
                    variant="secondary"
                    size="sm"
                    busy={busy === turn}
                    disabled={busy === turn || turn === 0}
                    onClick={() =>
                      setPending({
                        kind: "turn",
                        turnId: turn,
                        files: rows.filter((r) => (r.turnId ?? 0) === turn).length,
                      })
                    }
                  >
                    {t("استرجاع ما قبل الدور")}
                  </Button>
                </header>
                <ul className="k-filelist" role="list">
                  {rows
                    .filter((r) => (r.turnId ?? 0) === turn)
                    .map((r) => (
                      <li key={r.id}>
                        <Mono>{r.path}</Mono>
                        <Badge variant={r.existedPre ? "neutral" : "success"}>
                          {r.existedPre ? t("معدّل") : t("أُنشئ")}
                        </Badge>
                        <span className="k-meta k-mono">{r.blobSha?.slice(0, 12) ?? "—"}</span>
                        {project && session ? (
                          <>
                            <CheckpointDiff projectId={project.id} sessionId={session.id} checkpointId={r.id} />
                            <Button
                              variant="ghost"
                              size="sm"
                              busy={busyFile === r.id}
                              disabled={busyFile != null}
                              onClick={() => setPending({ kind: "file", checkpointId: r.id, path: r.path })}
                            >
                              {t("استرجاع الملف")}
                            </Button>
                          </>
                        ) : null}
                      </li>
                    ))}
                </ul>
              </section>
            ))}
          </div>
        )}
      </section>

      {pending ? (
        <RestoreDialog
          pending={pending}
          onCancel={() => setPending(undefined)}
          onConfirm={() => {
            const target = pending;
            setPending(undefined);
            if (target.kind === "turn") void restore(target.turnId);
            else void restoreFile(target.checkpointId);
          }}
        />
      ) : null}
    </main>
  );
}

function CheckpointDiff(props: { projectId: string; sessionId: string; checkpointId: string }) {
  const { t, tf } = useI18n();
  const [diff, setDiff] = useState<{ path?: string; oldText?: string | null; newText?: string | null }>();
  const [error, setError] = useState<string>();

  async function load() {
    try {
      setDiff(await api.checkpointDiff(props.projectId, props.sessionId, props.checkpointId));
      setError(undefined);
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <details
      className="k-thinking"
      onToggle={(event) => {
        if (event.currentTarget.open && !diff) void load();
      }}
    >
      <summary>{t("عرض الفرق")}</summary>
      {error ? <p className="k-note">{error}</p> : null}
      {diff ? (
        <div dir="rtl">
          <DiffView
            oldText={diff.oldText ?? ""}
            newText={diff.newText ?? ""}
            label={tf("فرق {path}", { path: diff.path ?? "" })}
          />
        </div>
      ) : null}
    </details>
  );
}
