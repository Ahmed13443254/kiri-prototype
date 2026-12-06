// The GUI's live state. One SessionState per session stream; the store is the
// only place the renderer keeps data, and it is rebuilt from the index on open.

import { create } from "zustand";
import {
  api,
  onEngineEvent,
  onEngineExited,
  onEngineLagged,
  type DiagnosticItem,
  type EngineLogEntry,
  type ImageAttachment,
  type ProjectRow,
  type SessionRow,
  type MessageRow,
  type ProviderRow,
} from "./engine";
import type { EngineLine, ResultLine } from "./protocol";
import { emptyState, reduce, type SessionState, type Entry } from "./reducer";
import { applyLang, readStoredLang, storeLang, t, type Lang } from "./i18n";

const earlyEventBuffer = new Map<string, EngineLine[]>();

function applyLine(st: SessionState, line: EngineLine): SessionState {
  switch (line.type) {
    case "system":
      if ((line as any).subtype === "init") {
        return reduce(st, { type: "init", line: line as any });
      }
      return reduce(st, { type: "system", line: line as any });
    case "assistant":
      return reduce(st, { type: "assistant", line: line as any });
    case "user":
      return reduce(st, { type: "user", line: line as any });
    case "stream_event":
      return reduce(st, { type: "stream", line: line as any });
    case "result":
      return reduce(st, { type: "result", line: line as ResultLine });
    case "control_request":
      return reduce(st, { type: "control_request", line: line as any });
    default:
      return st;
  }
}

interface Store {
  screen: "s01" | "s06" | "s08" | "s10" | "s14";
  setScreen: (id: Store["screen"]) => void;
  lang: Lang;
  setLang: (lang: Lang) => void;
  projects: ProjectRow[];
  activeProject?: ProjectRow;
  activeWorktree?: string;
  setActiveWorktree: (path?: string) => void;
  sessions: SessionRow[];
  activeSession?: SessionRow;
  stream: SessionState;
  diagnostics: DiagnosticItem[];
  clearDiagnostics: () => void;
  engineLogs: EngineLogEntry[];
  clearEngineLogs: () => void;
  lagged: number;
  loading: boolean;
  error?: string;
  providers: ProviderRow[];
  activeProvider?: ProviderRow;

  bootstrap: () => Promise<void>;
  loadProviders: () => Promise<void>;
  openProject: (path: string, name?: string) => Promise<void>;
  pickProject: () => Promise<void>;
  selectProject: (p: ProjectRow) => Promise<void>;
  selectSession: (s: SessionRow) => Promise<void>;
  deleteSession: (s: SessionRow) => Promise<void>;
  newSession: () => Promise<SessionRow | undefined>;
  send: (text: string, images?: ImageAttachment[]) => Promise<void>;
  interrupt: (cancelQueued?: boolean) => Promise<void>;
  decide: (
    requestId: string,
    behavior: "allow" | "deny",
    extra?: Record<string, unknown>,
  ) => Promise<void>;
  answerQuestion: (requestId: string, answers: unknown, response?: string) => Promise<void>;
  setMode: (mode: string) => Promise<void>;
  setModel: (model: string, effort?: string) => Promise<void>;
  /** Switch the provider the next session spawns against. */
  setProvider: (providerId: string) => Promise<void>;
  handleLine: (sessionId: string, line: EngineLine) => void;
  loadSession: (s: SessionRow) => Promise<void>;
}

/**
 * The index stores one row per message and one per block. This turns a flat,
 * re-openable page of those rows back into the same Entry shapes the live pipe
 * produces, so a reopened session renders through one code path.
 */
/** The host reports transport failures in English; the shell copy is translated. */
function errText(e: unknown): string {
  const text = String(e);
  if (
    text.includes("__TAURI_INTERNALS__") ||
    text.includes("reading 'invoke'") ||
    text.includes("transformCallback")
  ) {
    return t("تعذّر الوصول إلى مضيف kiri. هذه الواجهة تعمل داخل تطبيق kiri فقط.");
  }
  return text;
}

function messagesToEntries(messages: MessageRow[], fallbackModel = ""): Entry[] {
  const out: Entry[] = [];
  const toolAt = new Map<string, number>();

  for (const m of messages) {
    if (m.role === "user") {
      const text = m.blocks
        .filter((b) => b.kind === "text")
        .map((b) => b.text ?? "")
        .join("");
      for (const b of m.blocks) {
        if (b.kind !== "tool_result") continue;
        const id = String(b.toolUseId ?? "");
        const at = toolAt.get(id);
        if (at == null) {
          out.push({
            kind: "tool",
            id: `t-${m.id}-${b.idx}`,
            toolUseId: id,
            name: "(result)",
            input: null,
            result: b.text ?? b.json,
            isError: b.isError,
            status: b.isError ? "error" : "done",
            at: m.createdAt,
          });
          continue;
        }
        const card = out[at];
        if (card.kind === "tool") {
          out[at] = {
            ...card,
            result: b.text ?? b.json,
            isError: b.isError,
            status: b.isError ? "error" : "done",
          };
        }
      }
      if (text) out.push({ kind: "user", id: m.id, text, at: m.createdAt });
      continue;
    }

    if (m.role !== "assistant") continue;

    const blocks: any[] = [];
    for (const b of m.blocks) {
      if (b.kind === "text") {
        blocks.push({ type: "text", text: b.text ?? "" });
      } else if (b.kind === "thinking") {
        blocks.push({ type: "thinking", thinking: b.text ?? "" });
      } else if (b.kind === "tool_use") {
        const j = (b.json ?? {}) as { id?: string; name?: string; input?: unknown };
        const id = String(j.id ?? b.toolUseId ?? "");
        const name = String(j.name ?? "");
        blocks.push({ type: "tool_use", id, name, input: j.input ?? {} });
        toolAt.set(id, out.length);
        out.push({
          kind: "tool",
          id: `t-${m.id}-${b.idx}`,
          toolUseId: id,
          name,
          input: j.input ?? {},
          status: "running",
          at: m.createdAt,
        });
      }
    }
    out.push({
      kind: "assistant",
      id: m.id,
      messageId: m.messageId ?? m.id,
      model: fallbackModel,
      blocks,
      at: m.createdAt,
    });
  }
  return out;
}

const idle = (): SessionState => ({ ...emptyState(""), status: "idle" });

/** Apply the persisted language before the first paint, not after it. */
const initialLang = readStoredLang();
applyLang(initialLang);

/**
 * Re-entrancy latch for `send`. Module scope rather than store state because it
 * must flip synchronously — a `set()` followed by an `await` would still let a
 * second caller through in the same tick.
 */
let sending = false;

export const useStore = create<Store>((set, get) => {
  async function sendInner(text: string, images?: ImageAttachment[]): Promise<void> {
    let s = get().activeSession;
    if (!s) {
      s = await get().newSession();
      if (!s) return;
    }
    const current = get().stream;
    if (current.sessionId !== s.id) {
      set({ stream: { ...emptyState(s.id), model: s.model }, error: undefined });
    }
    const displayText =
      images && images.length > 0 && !text.trim()
        ? `[${images.length} image${images.length > 1 ? "s" : ""}]`
        : text;
    set({
      stream: {
        ...get().stream,
        status: "running",
        entries: [
          ...get().stream.entries,
          {
            kind: "user",
            id: `u-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
            text: displayText,
            at: new Date().toISOString(),
          },
        ],
      },
      error: undefined,
    });
    try {
      await api.sendPrompt(s.id, text, images);
    } catch (e) {
      const project = get().activeProject;
      if (project && String(e).includes("no live engine")) {
        try {
          const p = await api.spawnSession({
            projectId: project.id,
            cwd: project.path,
            model: s.model || undefined,
            effort: s.effort ?? undefined,
            permissionMode: s.permissionMode || "default",
            resume: s.id,
            providerId: get().activeProvider?.id,
          });
          await api.sendPrompt(p.sessionId, text, images);
          return;
        } catch (resumeError) {
          set({ stream: { ...get().stream, status: "error" }, error: String(resumeError) });
          return;
        }
      }
      set({ stream: { ...get().stream, status: "error" }, error: errText(e) });
    }
  }

  return {
  screen: "s01",
  setScreen: (id) => set({ screen: id }),
  lang: initialLang,
  setLang: (lang) => {
    storeLang(lang);
    applyLang(lang);
    set({ lang });
  },
  projects: [],
  activeWorktree: undefined,
  setActiveWorktree: (path) => set({ activeWorktree: path }),
  sessions: [],
  stream: idle(),
  diagnostics: [],
  clearDiagnostics: () => set({ diagnostics: [] }),
  engineLogs: [],
  clearEngineLogs: () => set({ engineLogs: [] }),
  lagged: 0,
  loading: false,
  providers: [],

  async bootstrap() {
    set({ loading: true });
    try {
      const projects = await api.listProjects();
      const first = projects[0];
      set({ projects, activeProject: first, loading: false, error: undefined });
      if (first) await get().selectProject(first);
    } catch (e) {
      set({ loading: false, error: errText(e) });
    }
  },

  /** Providers are global, not per project, so they load once at startup. */
  async loadProviders() {
    try {
      const [providers, active] = await Promise.all([
        api.listProviders(),
        api.getActiveProvider().catch(() => null),
      ]);
      set({ providers, activeProvider: active ?? providers[0] });
    } catch {
      // A host without the provider commands must still boot.
      set({ providers: [] });
    }
  },

  async openProject(path, name) {
    set({ loading: true });
    try {
      const p = await api.openProject(path, name);
      const projects = await api.listProjects();
      const match = projects.find((x) => x.id === p.id) ?? p;
      set({ projects, activeProject: match, loading: false, error: undefined });
      await get().selectProject(match);
    } catch (e) {
      set({ loading: false, error: errText(e) });
    }
  },

  /** The native folder picker. Runs in the Rust host, never in the renderer. */
  async pickProject() {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const chosen = await open({
        directory: true,
        multiple: false,
        title: t("افتح مجلد مشروع"),
      });
      if (typeof chosen !== "string") return;
      await get().openProject(chosen);
    } catch (e) {
      set({ error: errText(e) });
    }
  },

  async selectProject(p) {
    set({ activeProject: p, activeWorktree: undefined, loading: true, error: undefined });
    try {
      let sessions = await api.listSessions(p.id);
      // One-time migration of legacy localStorage session titles into SQLite.
      try {
        const raw = localStorage.getItem("kiri.sessionTitles");
        if (raw) {
          const map = JSON.parse(raw) as Record<string, string>;
          const ids = new Set(sessions.map((x) => x.id));
          let migrated = false;
          for (const [sid, title] of Object.entries(map)) {
            if (ids.has(sid) && typeof title === "string" && title.trim()) {
              await api.renameSession(p.id, sid, title.trim()).catch(() => {});
              delete map[sid];
              migrated = true;
            }
          }
          if (Object.keys(map).length === 0) {
            localStorage.removeItem("kiri.sessionTitles");
          } else if (migrated) {
            localStorage.setItem("kiri.sessionTitles", JSON.stringify(map));
          }
          if (migrated) {
            sessions = await api.listSessions(p.id);
          }
        }
      } catch {
        /* ignore malformed legacy localStorage */
      }
      set({ sessions, loading: false });
      const first = sessions.find((s) => s.status === "active") ?? sessions[0];
      if (first) {
        await get().selectSession(first);
      } else {
        set({ activeSession: undefined, stream: idle() });
      }
    } catch (e) {
      set({ loading: false, error: errText(e) });
    }
  },

  async selectSession(s) {
    set({ activeSession: s });
    await get().loadSession(s);
  },

  async loadSession(s) {
    const project = get().activeProject;
    if (!project) return;

    set({ loading: true, error: undefined });

    // The transcript is the source of truth: load it from disk, not from memory.
    // A failure here must surface: silently rendering an empty transcript hides
    // a broken index behind a screen that looks like a fresh session.
    let stored: Entry[] = [];
    let loadError: string | undefined;
    try {
      const messages = await api.readMessages(project.id, s.id);
      stored = messagesToEntries(messages, s.model);
    } catch (e) {
      loadError = errText(e);
    }

    const prev = get().stream;
    const same = prev.sessionId === s.id;
    const base = same ? prev : emptyState(s.id);

    set({
      stream: {
        ...base,
        sessionId: s.id,
        cwd: project.path,
        model: s.model || base.model,
        effort: s.effort ?? base.effort,
        permissionMode: s.permissionMode || base.permissionMode,
        status: (s.status as SessionState["status"]) ?? base.status,
        entries: stored.length > 0 ? stored : base.entries,
      },
      loading: false,
      error: loadError,
    });
  },

  async deleteSession(s) {
    const project = get().activeProject;
    if (!project) return;
    try {
      await api.deleteSession(project.id, s.id);
      const sessions = get().sessions.filter((row) => row.id !== s.id);
      if (get().activeSession?.id !== s.id) {
        set({ sessions, error: undefined });
        return;
      }
      const next = sessions[0];
      set({ sessions, activeSession: next, stream: idle(), error: undefined });
      if (next) await get().loadSession(next);
    } catch (e) {
      set({ error: errText(e) });
    }
  },

  async newSession(): Promise<SessionRow | undefined> {
    const project = get().activeProject;
    if (!project) {
      set({ error: t("افتح مشروعاً أولاً.") });
      return undefined;
    }
    const mode = get().stream.permissionMode || "default";
    const provider = get().activeProvider;
    const model = get().stream.model || provider?.default_model || "";
    const effort = get().stream.effort;
    try {
      const p = await api.spawnSession({
        projectId: project.id,
        cwd: get().activeWorktree || project.path,
        model: model || undefined,
        effort: effort || undefined,
        permissionMode: mode,
        providerId: provider?.id,
      });
      const session: SessionRow = {
        id: p.sessionId,
        title: t("جلسة جديدة"),
        model,
        effort: effort || null,
        permissionMode: mode,
        status: "active",
        transcriptPath: "",
        missingTranscript: false,
        pid: p.pid,
        costMicros: 0,
        createdAt: new Date().toISOString(),
        updatedAt: new Date().toISOString(),
        turnCount: 0,
      };
      set((st) => {
        let nextStream: SessionState = {
          ...emptyState(session.id),
          model: session.model,
          effort: session.effort ?? "",
          permissionMode: mode,
        };
        const early = earlyEventBuffer.get(session.id);
        if (early && early.length > 0) {
          earlyEventBuffer.delete(session.id);
          for (const ev of early) {
            nextStream = applyLine(nextStream, ev);
          }
        }
        return {
          sessions: [session, ...st.sessions.filter((x) => x.id !== session.id)],
          activeSession: session,
          stream: nextStream,
          error: undefined,
        };
      });
      return session;
    } catch (e) {
      set({ error: errText(e) });
      return undefined;
    }
  },

  async send(text, images) {
    if (!text.trim() && (!images || images.length === 0)) return;
    // Two guards, not one. `PromptComposer` blocks on `busy`, but the store is
    // also reached from the retry button and from resume, and a double-submit
    // there would push the same prompt twice into a live engine.
    if (sending) return;
    if (get().stream.status === "running") return;
    sending = true;
    try {
      await sendInner(text, images);
    } finally {
      sending = false;
    }
  },

  async interrupt(cancelQueued) {
    const s = get().activeSession;
    if (!s) return;
    try {
      await api.interrupt(s.id, cancelQueued ?? false);
      set({ stream: { ...get().stream, status: "interrupted" } });
    } catch (e) {
      set({ error: errText(e) });
    }
  },

  async decide(requestId, behavior, extra) {
    const s = get().activeSession;
    if (!s) {
      set({ error: t("لا جلسة نشطة لاستلام القرار.") });
      return;
    }
    set({ error: undefined });
    // Optimistic: the row is resolved on the engine side and in the index.
    set((st) => ({
      stream: {
        ...st.stream,
        prompts: st.stream.prompts.map((p) =>
          p.requestId === requestId
            ? { ...p, status: behavior === "allow" ? "allowed" : "denied" }
            : p,
        ),
      },
    }));
    try {
      await api.answerPermission({ sessionId: s.id, requestId, behavior, ...extra });
    } catch (e) {
      // The engine is still waiting; the prompt must not disappear.
      set((st) => ({
        error: errText(e),
        stream: {
          ...st.stream,
          prompts: st.stream.prompts.map((p) =>
            p.requestId === requestId ? { ...p, status: "pending" } : p,
          ),
        },
      }));
    }
  },

  async answerQuestion(requestId, answers, response) {
    const s = get().activeSession;
    if (!s) {
      set({ error: t("لا جلسة نشطة لاستلام الإجابة.") });
      return;
    }
    set((st) => ({
      stream: {
        ...st.stream,
        questions: st.stream.questions.map((q) =>
          q.requestId === requestId ? { ...q, status: "answered" } : q,
        ),
      },
    }));
    try {
      await api.answerPermission({
        sessionId: s.id,
        requestId,
        behavior: "allow",
        answers,
        response,
      });
    } catch (e) {
      set((st) => ({
        error: errText(e),
        stream: {
          ...st.stream,
          questions: st.stream.questions.map((q) =>
            q.requestId === requestId ? { ...q, status: "pending" } : q,
          ),
        },
      }));
    }
  },

  async setMode(mode) {
    const s = get().activeSession;
    set((st) => ({ stream: { ...st.stream, permissionMode: mode } }));
    if (!s) return;
    try {
      await api.setPermissionMode(s.id, mode);
    } catch (e) {
      set({ error: errText(e) });
    }
  },

  async setModel(model, effort) {
    const s = get().activeSession;
    const nextEffort = effort ?? get().stream.effort;
    set((st) => ({
      stream: { ...st.stream, model, effort: nextEffort },
      activeSession: st.activeSession ? { ...st.activeSession, model, effort: nextEffort } : undefined,
      sessions: st.sessions.map((row) => row.id === s?.id ? { ...row, model, effort: nextEffort } : row),
      error: undefined,
    }));
    if (!s) return;
    try {
      await api.setModel(s.id, model, nextEffort);
    } catch (e) {
      set((st) => ({
        stream: st.activeSession?.id === s.id ? { ...st.stream, model: s.model, effort: s.effort ?? "" } : st.stream,
        activeSession: st.activeSession?.id === s.id ? s : st.activeSession,
        sessions: st.sessions.map((row) => row.id === s.id ? s : row),
        error: errText(e),
      }));
    }
  },

  /**
   * Switch the provider used for the next spawn. Existing sessions keep the
   * provider they were started with — the engine child already holds its base
   * URL and key, so changing the store here must not pretend otherwise.
   */
  async setProvider(providerId) {
    const provider = get().providers.find((p) => p.id === providerId);
    if (!provider) return;
    set({ activeProvider: provider, error: undefined });
    try {
      await api.setActiveProvider(providerId);
      set((st) => ({
        stream: st.activeSession ? st.stream : { ...st.stream, model: provider.default_model },
      }));
    } catch (e) {
      set({ error: errText(e) });
    }
  },

  handleLine(sessionId, line) {
    // Capture diagnostics & structured engine telemetry for the BottomDrawer tabs.
    const anyLine = line as any;
    const nowIso = new Date().toLocaleTimeString([], { hour12: false });
    if (anyLine?.type === "diagnostics") {
      const file = String(anyLine.file ?? "");
      const checker = String(anyLine.checker ?? "checker");
      const incoming = Array.isArray(anyLine.items) ? (anyLine.items as DiagnosticItem[]) : [];
      set((st) => {
        const kept = file
          ? st.diagnostics.filter((d) => d.file !== file)
          : [];
        const logEntry: EngineLogEntry = {
          id: `log-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          at: nowIso,
          kind: "diag",
          text: `${checker}: ${incoming.length} problem(s)${file ? ` (${file})` : ""}`,
        };
        return {
          diagnostics: [...incoming, ...kept].slice(0, 100),
          engineLogs: [...st.engineLogs, logEntry].slice(-200),
        };
      });
    } else if (anyLine?.type === "system") {
      const sub = String(anyLine.subtype ?? "");
      let logEntry: EngineLogEntry | null = null;
      if (sub === "init") {
        const mcps = Array.isArray(anyLine.mcp_servers) ? anyLine.mcp_servers : [];
        const mcpDesc = mcps
          .map((m: any) => `${m?.name ?? "?"}:${m?.status ?? "?"}`)
          .join(", ");
        logEntry = {
          id: `log-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          at: nowIso,
          kind: "mcp",
          text: `init model=${anyLine.model ?? ""} mode=${anyLine.permissionMode ?? ""}${mcpDesc ? ` | mcp=[${mcpDesc}]` : ""}`,
        };
      } else if (sub === "informational" && anyLine.message) {
        logEntry = {
          id: `log-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          at: nowIso,
          kind: anyLine.level === "warning" ? "warn" : "info",
          text: String(anyLine.message),
        };
      } else if (sub === "compact_boundary") {
        logEntry = {
          id: `log-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          at: nowIso,
          kind: "cache",
          text: `compact ${anyLine.pre_tokens ?? "?"} -> ${anyLine.post_tokens ?? "?"} tokens`,
        };
      }
      if (logEntry) {
        set((st) => ({ engineLogs: [...st.engineLogs, logEntry!].slice(-200) }));
      }
    } else if (anyLine?.type === "result") {
      const u = anyLine.usage ?? {};
      const cacheRead = Number(u.cache_read_input_tokens ?? 0);
      const cacheCreate = Number(u.cache_creation_input_tokens ?? 0);
      const logEntry: EngineLogEntry = {
        id: `log-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        at: nowIso,
        kind: cacheRead > 0 ? "cache" : "api",
        text: `turn ${anyLine.subtype ?? "done"} ${anyLine.duration_ms ?? 0}ms | in=${u.input_tokens ?? 0} out=${u.output_tokens ?? 0} cache_read=${cacheRead} cache_write=${cacheCreate}`,
      };
      set((st) => ({ engineLogs: [...st.engineLogs, logEntry].slice(-200) }));
    }

    // Read the stream inside the `set` updater, never once up front: several
    // lines can arrive before React re-renders, and a snapshot taken at entry
    // would make each of them overwrite the previous one's work.
    set((snap) => {
      const st = snap.stream;
      if (st.sessionId !== sessionId) {
        const buf = earlyEventBuffer.get(sessionId) ?? [];
        if (buf.length < 100) {
          buf.push(line);
          earlyEventBuffer.set(sessionId, buf);
        }
        return {};
      }
      return { stream: applyLine(st, line) };
    });

    // A finished turn changes the index rows (cost, status, turn count), so the
    // session list is refreshed — outside the reducer, which stays pure.
    if (line.type === "result") {
      const project = get().activeProject;
      if (project) {
        void api.listSessions(project.id).then((sessions) => {
          set((state) => ({
            sessions,
            activeSession: sessions.find((row) => row.id === state.activeSession?.id) ?? state.activeSession,
          }));
        }).catch(() => {});
      }
    }
  },
  };
});

export async function wireEngine(): Promise<() => void> {
  const un1 = await onEngineEvent(({ sessionId, line }) => {
    useStore.getState().handleLine(sessionId, line);
  });
  const un2 = await onEngineLagged((n) => {
    useStore.setState({ lagged: n });
    const active = useStore.getState().activeSession;
    if (active) {
      void useStore.getState().selectSession(active);
    }
  });
  const un3 = await onEngineExited((sessionId) => {
    useStore.setState((st) => {
      if (st.stream.sessionId !== sessionId) return {};
      return {
        stream: applyLine(st.stream, { type: "system", subtype: "engine_exited" } as EngineLine),
      };
    });
  });
  return () => {
    un1();
    un2();
    un3();
  };
}
