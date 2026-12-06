import { useEffect, useRef, useState } from "react";
import { api, onPtyExit, onPtyOutput } from "../lib/engine";
import { useStore } from "../lib/store";
import { useI18n } from "../lib/useI18n";
import { Badge, Button, IconButton, Mono } from "./primitives";

function stripAnsi(raw: string): string {
  return raw
    .replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, "")
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "")
    .replace(/\r\n/g, "\n")
    .replace(/\r/g, "");
}

export function BottomDrawer(props: { open: boolean; onClose: () => void }) {
  const { t, tf } = useI18n();
  const s = useStore();
  const project = s.activeProject;
  const activeCwd = s.activeWorktree || project?.path;

  const [tab, setTab] = useState<"terminal" | "problems" | "logs">("terminal");
  const [ptyId, setPtyId] = useState<string | null>(null);
  const [ptyOutput, setPtyOutput] = useState("");
  const [ptyCmd, setPtyCmd] = useState("");
  const [ptyErr, setPtyErr] = useState("");
  const [ptyDead, setPtyDead] = useState(false);

  const ptyIdRef = useRef<string | null>(null);
  const outRef = useRef<HTMLPreElement>(null);
  ptyIdRef.current = ptyId;

  useEffect(() => {
    let un1: (() => void) | undefined;
    let un2: (() => void) | undefined;
    void onPtyOutput((ev) => {
      if (ev.ptyId === ptyIdRef.current) {
        const clean = stripAnsi(ev.data);
        setPtyOutput((prev) => (prev + clean).slice(-24_000));
      }
    }).then((fn) => {
      un1 = fn;
    });
    void onPtyExit((ev) => {
      if (ev.ptyId === ptyIdRef.current) {
        setPtyDead(true);
      }
    }).then((fn) => {
      un2 = fn;
    });
    return () => {
      un1?.();
      un2?.();
    };
  }, []);

  useEffect(() => {
    if (outRef.current) {
      outRef.current.scrollTop = outRef.current.scrollHeight;
    }
  }, [ptyOutput]);

  useEffect(() => {
    return () => {
      if (ptyIdRef.current) {
        void api.ptyKill(ptyIdRef.current).catch(() => {});
      }
    };
  }, []);

  async function spawnTerminal() {
    if (!project) return;
    setPtyErr("");
    setPtyDead(false);
    if (ptyIdRef.current) {
      await api.ptyKill(ptyIdRef.current).catch(() => {});
    }
    try {
      const res = await api.ptySpawn(project.id, activeCwd, 24, 96);
      setPtyId(res.ptyId);
      setPtyOutput(`$ cd ${res.cwd}\n`);
    } catch (e) {
      setPtyErr(String(e));
    }
  }

  useEffect(() => {
    if (props.open && tab === "terminal" && project && !ptyId && !ptyDead && !ptyErr) {
      void spawnTerminal();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.open, tab, project?.id]);

  async function sendLine() {
    if (!ptyId) return;
    const line = ptyCmd;
    setPtyCmd("");
    await api.ptyWrite(ptyId, `${line}\r\n`).catch((e) => setPtyErr(String(e)));
  }

  async function sendCtrlC() {
    if (!ptyId) return;
    await api.ptyWrite(ptyId, "\x03").catch(() => {});
  }

  async function killTerminal() {
    if (!ptyId) return;
    const id = ptyId;
    setPtyId(null);
    setPtyDead(true);
    await api.ptyKill(id).catch(() => {});
  }

  function sendProblemToAgent(promptText: string) {
    s.setScreen("s01");
    void s.send(promptText);
  }

  if (!props.open) return null;

  return (
    <section className="k-drawer" aria-label={t("اللوحة السفلية")}>
      <header className="k-drawer__head">
        <div className="k-tabs" role="tablist">
          <button
            type="button"
            role="tab"
            aria-selected={tab === "terminal"}
            className={`k-tab ${tab === "terminal" ? "is-active" : ""}`}
            onClick={() => setTab("terminal")}
          >
            {t("الطرفية")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "problems"}
            className={`k-tab ${tab === "problems" ? "is-active" : ""}`}
            onClick={() => setTab("problems")}
          >
            <span>{t("المشكلات")}</span>
            {s.diagnostics.length > 0 ? (
              <Badge variant="warning">{s.diagnostics.length}</Badge>
            ) : null}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "logs"}
            className={`k-tab ${tab === "logs" ? "is-active" : ""}`}
            onClick={() => setTab("logs")}
          >
            <span>{t("سجلات المحرك")}</span>
            {s.engineLogs.length > 0 ? (
              <Badge variant="neutral">{s.engineLogs.length}</Badge>
            ) : null}
          </button>
        </div>
        <div className="k-drawer__actions">
          <span className="k-meta" dir="ltr">{"Ctrl+`"}</span>
          <IconButton label={t("إغلاق")} onClick={props.onClose}>×</IconButton>
        </div>
      </header>

      <div className="k-drawer__body">
        {tab === "terminal" ? (
          <div className="k-terminal" dir="ltr">
            <div className="k-terminal__bar">
              <Mono>{activeCwd || "~"}</Mono>
              <div className="k-terminal__btns">
                {ptyId ? (
                  <>
                    <Button size="sm" variant="ghost" onClick={() => void sendCtrlC()}>
                      Ctrl+C
                    </Button>
                    <Button size="sm" variant="ghost" onClick={() => setPtyOutput("")}>
                      {t("تفريغ")}
                    </Button>
                    <Button size="sm" variant="danger" onClick={() => void killTerminal()}>
                      {t("إنهاء الطرفية")}
                    </Button>
                  </>
                ) : (
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={!project}
                    onClick={() => void spawnTerminal()}
                  >
                    {t("تشغيل الطرفية")}
                  </Button>
                )}
              </div>
            </div>
            {ptyErr ? <div className="k-notice k-notice--error">{ptyErr}</div> : null}
            <pre ref={outRef} className="k-terminal__out">
              {ptyOutput || (project ? t("اضغط تشغيل الطرفية أو اكتب أمراً بالأسفل…") : t("اختر مجلدًا للبدء"))}
            </pre>
            <form
              className="k-terminal__inputrow"
              onSubmit={(e) => {
                e.preventDefault();
                void sendLine();
              }}
            >
              <span className="k-terminal__prompt">$</span>
              <input
                className="k-terminal__input"
                dir="ltr"
                value={ptyCmd}
                disabled={!ptyId}
                placeholder={ptyId ? "Type a shell command and press Enter…" : t("الطرفية متوقفة")}
                onChange={(e) => setPtyCmd(e.target.value)}
                onKeyDown={(e) => {
                  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c" && !window.getSelection()?.toString()) {
                    e.preventDefault();
                    void sendCtrlC();
                  }
                }}
              />
              <Button size="sm" variant="primary" type="submit" disabled={!ptyId}>
                {t("تنفيذ")}
              </Button>
            </form>
          </div>
        ) : null}

        {tab === "problems" ? (
          <div className="k-drawer__list">
            <div className="k-drawer__listhead">
              <span className="k-note">
                {tf("{n} مشكلة مكتشفة بعد آخر تعديل", { n: s.diagnostics.length })}
              </span>
              {s.diagnostics.length > 0 ? (
                <div className="k-terminal__btns">
                  <Button
                    size="sm"
                    variant="primary"
                    onClick={() => {
                      const summary = s.diagnostics
                        .slice(0, 15)
                        .map((d) => `- ${d.file}:${d.line}:${d.column} [${d.severity}] ${d.message}`)
                        .join("\n");
                      sendProblemToAgent(
                        `${t("أصلح الأخطاء التالية المكتشفة بواسطة الفحص التلقائي:")}\n${summary}`,
                      );
                    }}
                  >
                    {t("إرسال الكل للوكيل")}
                  </Button>
                  <Button size="sm" variant="ghost" onClick={s.clearDiagnostics}>
                    {t("تفريغ")}
                  </Button>
                </div>
              ) : null}
            </div>
            {s.diagnostics.length === 0 ? (
              <p className="k-note">{t("لا توجد مشكلات حالياً.")}</p>
            ) : (
              <ul className="k-filelist" role="list">
                {s.diagnostics.map((d, idx) => (
                  <li key={`${d.file}:${d.line}:${idx}`}>
                    <Badge variant={d.severity === "error" ? "danger" : "warning"}>
                      {d.severity}
                    </Badge>
                    <Mono>{d.file}:{d.line}:{d.column}</Mono>
                    {d.code ? <span className="k-meta">{d.code}</span> : null}
                    <span className="k-problem__msg">{d.message}</span>
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() =>
                        sendProblemToAgent(
                          `${t("أصلح هذه المشكلة:")}\n${d.file}:${d.line}:${d.column} (${d.severity}): ${d.message}`,
                        )
                      }
                    >
                      {t("إرسال للوكيل")}
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </div>
        ) : null}

        {tab === "logs" ? (
          <div className="k-drawer__list">
            <div className="k-drawer__listhead">
              <span className="k-note">{t("توقيتات API وحالة الكاش وMCP والتحذيرات")}</span>
              {s.engineLogs.length > 0 ? (
                <Button size="sm" variant="ghost" onClick={s.clearEngineLogs}>
                  {t("تفريغ")}
                </Button>
              ) : null}
            </div>
            {s.engineLogs.length === 0 ? (
              <p className="k-note">{t("لا سجلات محرك بعد.")}</p>
            ) : (
              <ul className="k-loglist" dir="ltr" role="list">
                {[...s.engineLogs].reverse().map((entry) => (
                  <li key={entry.id}>
                    <span className="k-meta">{entry.at}</span>
                    <Badge variant={entry.kind === "warn" ? "warning" : entry.kind === "cache" ? "success" : "info"}>
                      {entry.kind}
                    </Badge>
                    <span className="k-mono">{entry.text}</span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        ) : null}
      </div>
    </section>
  );
}
