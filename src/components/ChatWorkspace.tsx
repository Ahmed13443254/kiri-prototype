import { useEffect, useState } from "react";
import { useStore } from "../lib/store";
import { api } from "../lib/engine";
import { IconButton } from "./primitives";
import { PromptComposer } from "./PromptComposer";
import { Transcript } from "./Transcript";
import { PermissionDialog } from "./PermissionDialog";
import { QuestionCard } from "./QuestionCard";
import { AgentsTasks } from "./AgentsTasks";
import { Consoles } from "./Consoles";
import { ContextMemory } from "./ContextMemory";
import { sessionTitle } from "../lib/labels";
import { useI18n } from "../lib/useI18n";
import type { Question } from "./QuestionCard";

export function ChatWorkspace(props: {
  inspectorOpen: boolean;
  inspectorTab: "context" | "tasks" | "extensions";
  onChangeInspector: (tab: "context" | "tasks" | "extensions") => void;
  onCloseInspector: () => void;
}) {
  const { t } = useI18n();
  const s = useStore();
  const [context, setContext] = useState<{ total: number; window: number } | null>(null);

  const pendingPrompt = s.stream.prompts.find((p) => p.status === "pending");
  const pendingQuestion = s.stream.questions.find((q) => q.status === "pending");
  const lastUserEntry = [...s.stream.entries].reverse().find((entry) => entry.kind === "user");
  const lastUserText = lastUserEntry?.kind === "user" ? lastUserEntry.text : "";
  const sessionId = s.activeSession?.id;

  useEffect(() => {
    if (!sessionId) { setContext(null); return; }
    let alive = true;
    api.contextUsage(sessionId).then((value) => {
      if (!alive) return;
      const any = value as any;
      const total = Number(any?.total_tokens);
      const window = Number(any?.context_window);
      setContext(Number.isFinite(total) && Number.isFinite(window) && window > 0 ? { total, window } : null);
    }).catch(() => { if (alive) setContext(null); });
    return () => { alive = false; };
  }, [sessionId, s.stream.costMicros, s.stream.status]);

  return (
    <>
      <div className={`k-panes-chat ${props.inspectorOpen ? "has-inspector" : ""}`}>
        <main className="k-main">
          <Transcript
            entries={s.stream.entries}
            live={s.stream.live}
            liveThinking={s.stream.liveThinking}
            busy={s.stream.status === "running"}
            projectId={s.activeProject?.id}
            sessionId={s.activeSession?.id}
            title={s.activeSession ? sessionTitle(s.activeSession.title) : t("محادثة جديدة")}
            canRetry={Boolean(lastUserText)}
            onRetry={() => { if (lastUserText) void s.send(lastUserText); }}
            onOpenInspector={() => props.onChangeInspector("tasks")}
            onQuickPrompt={(prompt) => void s.send(prompt)}
          />
          <PromptComposer
            busy={s.stream.status === "running"}
            model={s.stream.model || s.activeProvider?.default_model || ""}
            effort={s.stream.effort || "high"}
            mode={s.stream.permissionMode || "default"}
            providerId={s.activeProvider?.id}
            contextUsed={context?.total}
            contextWindow={context?.window}
            costMicros={s.stream.costMicros}
            onSend={(text, images) => void s.send(text, images)}
            onStop={() => void s.interrupt()}
            onMode={(mode) => void s.setMode(mode)}
            onModel={(model, effort) => void s.setModel(model, effort)}
            onOpenContext={() => props.onChangeInspector("context")}
          />
        </main>

        {props.inspectorOpen ? (
          <aside className="k-inspector" aria-label={t("المفتش")}>
            <div className="k-inspector__head">
              <div className="k-tabs" role="tablist">
                <button
                  type="button"
                  role="tab"
                  aria-selected={props.inspectorTab === "context"}
                  className={`k-tab ${props.inspectorTab === "context" ? "is-active" : ""}`}
                  onClick={() => props.onChangeInspector("context")}
                >
                  {t("السياق والذاكرة")}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={props.inspectorTab === "tasks"}
                  className={`k-tab ${props.inspectorTab === "tasks" ? "is-active" : ""}`}
                  onClick={() => props.onChangeInspector("tasks")}
                >
                  {t("المهام والوكلاء")}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={props.inspectorTab === "extensions"}
                  className={`k-tab ${props.inspectorTab === "extensions" ? "is-active" : ""}`}
                  onClick={() => props.onChangeInspector("extensions")}
                >
                  {t("التوسعات")}
                </button>
              </div>
              <IconButton label={t("إغلاق")} onClick={props.onCloseInspector}>×</IconButton>
            </div>
            <div className="k-inspector__body k-scroll">
              {props.inspectorTab === "context" ? <ContextMemory /> : null}
              {props.inspectorTab === "tasks" ? <AgentsTasks /> : null}
              {props.inspectorTab === "extensions" ? <Consoles /> : null}
            </div>
          </aside>
        ) : null}
      </div>

      {pendingPrompt ? <PermissionDialog prompt={pendingPrompt} queueLength={s.stream.prompts.filter((p) => p.status === "pending").length} onDecide={(behavior, extra) => void s.decide(pendingPrompt.requestId, behavior, extra)} /> : null}
      {pendingQuestion ? <QuestionCard requestId={pendingQuestion.requestId} questions={pendingQuestion.questions as Question[]} onAnswer={(answers, response) => void s.answerQuestion(pendingQuestion.requestId, answers, response)} /> : null}
    </>
  );
}
