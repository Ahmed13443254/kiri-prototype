import { useEffect, useMemo, useRef, useState } from "react";
import { Badge, Button, IconButton, Mono } from "./primitives";
import { ModelSelect } from "./ModelSelect";
import { useI18n } from "../lib/useI18n";
import { useStore } from "../lib/store";
import { api, type ImageAttachment, type WorkspaceIndexResult } from "../lib/engine";
import { useToast } from "../lib/toast";

interface SlashItem {
  cmd: string;
  desc: string;
  run: () => void;
}

export function PromptComposer(props: {
  busy: boolean;
  model: string;
  effort: string;
  mode: string;
  providerId?: string;
  contextUsed?: number;
  contextWindow?: number;
  costMicros: number;
  onSend: (text: string, images?: ImageAttachment[]) => void;
  onStop: () => void;
  onMode: (mode: string) => void;
  onModel: (model: string, effort: string) => void;
  onOpenContext?: () => void;
}) {
  const { t, tf } = useI18n();
  const s = useStore();
  const pushToast = useToast((st) => st.push);

  const [text, setText] = useState("");
  const [attachments, setAttachments] = useState<string[]>([]);
  const [pastedImages, setPastedImages] = useState<
    { name: string; dataUrl: string; sha256?: string; mimeType?: string }[]
  >([]);
  const [queued, setQueued] = useState<{ text: string; images?: ImageAttachment[] }[]>([]);
  const [dragOver, setDragOver] = useState(false);
  const [error, setError] = useState("");
  const [modelChangedMidTurn, setModelChangedMidTurn] = useState(false);
  const [menuIdx, setMenuIdx] = useState(0);
  const [wsIndex, setWsIndex] = useState<WorkspaceIndexResult | null>(null);
  const ta = useRef<HTMLTextAreaElement>(null);
  const inFlight = useRef(false);

  useEffect(() => {
    if (ta.current) {
      ta.current.style.height = "auto";
      ta.current.style.height = `${Math.min(180, ta.current.scrollHeight)}px`;
    }
  }, [text]);

  useEffect(() => {
    if (!props.busy) {
      inFlight.current = false;
      setModelChangedMidTurn(false);
      if (queued.length > 0) {
        const [next, ...rest] = queued;
        setQueued(rest);
        props.onSend(next.text, next.images);
      }
    }
  }, [props.busy, queued, props]);

  const slashQuery = text.startsWith("/") && !text.includes(" ") && !text.includes("\n") ? text.slice(1).toLowerCase() : null;
  const atMatch = text.match(/(?:^|\s)@([^\s]*)$/);
  const atQuery = slashQuery === null && atMatch ? atMatch[1].toLowerCase() : null;

  const slashItems = useMemo<SlashItem[]>(() => {
    if (slashQuery === null) return [];
    const list: SlashItem[] = [
      {
        cmd: "/compact",
        desc: t("ضغط السياق"),
        run: () => {
          setText("");
          if (!s.activeSession) return;
          void api.compactSession(s.activeSession.id).then(() => pushToast(t("تم ضغط السياق"), "success"));
        },
      },
      {
        cmd: "/plan",
        desc: t("التبديل إلى وضع الخطة"),
        run: () => {
          setText("");
          props.onMode("plan");
          pushToast(t("وضع الخطة"), "info");
        },
      },
      {
        cmd: "/clear",
        desc: t("+ جلسة جديدة"),
        run: () => {
          setText("");
          void s.newSession();
        },
      },
    ];
    const initSkills: any[] = ((s.stream.init as any)?.skills ?? []) as any[];
    for (const sk of initSkills) {
      if (!sk?.name) continue;
      list.push({
        cmd: `/${sk.name}`,
        desc: String(sk.description || t("المهارات")),
        run: () => setText(`Use Skill "${sk.name}": `),
      });
    }
    return list.filter((it) => it.cmd.slice(1).toLowerCase().includes(slashQuery));
  }, [slashQuery, s, props, t, pushToast]);

  useEffect(() => {
    if (atQuery === null || !s.activeProject) {
      setWsIndex(null);
      return;
    }
    let alive = true;
    const timer = setTimeout(() => {
      void api
        .searchWorkspaceSymbols(s.activeProject!.id, atQuery, s.activeWorktree)
        .then((res) => {
          if (alive) setWsIndex(res);
        })
        .catch(() => {
          if (alive) setWsIndex(null);
        });
    }, 90);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [atQuery, s.activeProject, s.activeWorktree]);

  const mentionItems = useMemo(() => {
    if (atQuery === null) return [];
    const items: { label: string; value: string; kind: string }[] = [
      { label: "@git", value: t("راجع التغييرات الأخيرة في git status و git diff "), kind: "git" },
      { label: "@tests", value: t("شغّل الاختبارات وتحقق من النتائج "), kind: "task" },
    ];
    const seen = new Set<string>();
    if (wsIndex) {
      for (const fp of wsIndex.files.slice(0, 6)) {
        if (!seen.has(fp)) {
          seen.add(fp);
          items.push({ label: `@${fp}`, value: fp, kind: "file" });
        }
      }
      for (const sym of wsIndex.symbols.slice(0, 6)) {
        items.push({
          label: `@${sym.name} (${sym.kind} · ${sym.file}:${sym.line})`,
          value: `\`${sym.name}\` (${sym.file}:${sym.line}) `,
          kind: "symbol",
        });
      }
      for (const doc of wsIndex.docs.slice(0, 4)) {
        items.push({
          label: `@docs:${doc.name}`,
          value: `<doc name="${doc.name}">\n${doc.preview}\n</doc>\n`,
          kind: "docs",
        });
      }
    }
    for (const entry of s.stream.entries) {
      if (entry.kind === "tool" && entry.input && typeof entry.input === "object") {
        const fp = (entry.input as any).file_path;
        if (typeof fp === "string" && !seen.has(fp)) {
          seen.add(fp);
          items.push({ label: `@${fp}`, value: fp, kind: "file" });
        }
      }
    }
    return items
      .filter((i) => !atQuery || i.label.toLowerCase().includes(atQuery))
      .slice(0, 12);
  }, [atQuery, s.stream.entries, wsIndex, t]);

  useEffect(() => {
    setMenuIdx(0);
  }, [slashQuery, atQuery]);

  async function resolveImageAttachments(
    imgs: { name: string; dataUrl: string; sha256?: string; mimeType?: string }[],
  ): Promise<{ resolved: ImageAttachment[]; fallbackText: { name: string; sha256?: string }[] }> {
    const resolved: ImageAttachment[] = [];
    const fallbackText: { name: string; sha256?: string }[] = [];
    for (const img of imgs) {
      if (img.sha256 && img.mimeType) {
        resolved.push({ sha256: img.sha256, mimeType: img.mimeType });
        fallbackText.push({ name: img.name, sha256: img.sha256 });
        continue;
      }
      try {
        const stored = await api.storeImageBlob(img.dataUrl, img.mimeType);
        resolved.push({ sha256: stored.sha256, mimeType: stored.mimeType });
        fallbackText.push({ name: img.name, sha256: stored.sha256 });
      } catch {
        fallbackText.push({ name: img.name });
      }
    }
    return { resolved, fallbackText };
  }

  async function submit() {
    if (!text.trim() && attachments.length === 0 && pastedImages.length === 0) return;
    if (!props.busy && inFlight.current) return;
    if (!props.busy) inFlight.current = true;
    const snapText = text;
    const snapFiles = attachments;
    const snapImgs = pastedImages;
    const { resolved, fallbackText } = await resolveImageAttachments(snapImgs);
    const outgoing = [
      snapText.trim(),
      snapFiles.map((path) => tf("ملف مرفق: {path}", { path })).join("\n"),
      fallbackText
        .filter((img) => !img.sha256)
        .map((img) => `[Image: ${img.name}]`)
        .join("\n"),
    ]
      .filter(Boolean)
      .join("\n\n");
    const hasPayload = Boolean(outgoing || resolved.length > 0);
    if (!hasPayload) {
      inFlight.current = false;
      return;
    }
    if (props.busy) {
      setQueued((q) => [...q, { text: outgoing, images: resolved.length > 0 ? resolved : undefined }]);
      setText("");
      setAttachments([]);
      setPastedImages([]);
      pushToast(t("تمت إضافة الطلب إلى الطابور"), "info");
      return;
    }
    setText("");
    setAttachments([]);
    setPastedImages([]);
    setError("");
    props.onSend(outgoing, resolved.length > 0 ? resolved : undefined);
  }

  function changeModel(model: string, effort: string) {
    if (props.busy) setModelChangedMidTurn(true);
    props.onModel(model, effort);
  }

  async function pickAttachments() {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const chosen = await open({ directory: false, multiple: true, title: t("أرفق ملفات بالطلب") });
      const paths = Array.isArray(chosen) ? chosen : chosen ? [chosen] : [];
      setAttachments((current) => [...new Set([...current, ...paths])]);
      setError("");
    } catch (cause) {
      setError(String(cause));
    }
  }

  function handleFiles(files: FileList | null) {
    if (!files || files.length === 0) return;
    for (const file of Array.from(files)) {
      if (file.type.startsWith("image/")) {
        const reader = new FileReader();
        const mimeType = file.type || "image/png";
        const fileName = file.name || "image.png";
        reader.onload = () => {
          if (typeof reader.result === "string") {
            const dataUrl = reader.result as string;
            setPastedImages((prev) => [...prev, { name: fileName, dataUrl, mimeType }]);
            void api
              .storeImageBlob(dataUrl, mimeType)
              .then((res) => {
                setPastedImages((prev) =>
                  prev.map((item) =>
                    item.dataUrl === dataUrl
                      ? { ...item, sha256: res.sha256, mimeType: res.mimeType }
                      : item,
                  ),
                );
              })
              .catch(() => {
                /* offline/browser preview fallback handled on submit */
              });
          }
        };
        reader.readAsDataURL(file);
      } else {
        const path = (file as any).path || file.name;
        if (path) setAttachments((curr) => [...new Set([...curr, path])]);
      }
    }
  }

  function applyMention(item: { label: string; value: string; kind: string }) {
    if (item.kind === "file") {
      setAttachments((curr) => [...new Set([...curr, item.value])]);
      setText((prev) => prev.replace(/@[^\s]*$/, ""));
    } else {
      setText((prev) => prev.replace(/@[^\s]*$/, item.value));
    }
    ta.current?.focus();
  }

  const contextKnown = props.contextUsed != null && props.contextWindow != null && props.contextWindow > 0;
  const pct = contextKnown ? contextPct(props.contextUsed!, props.contextWindow!) : 0;
  const hasDraft = Boolean(text.trim() || attachments.length || pastedImages.length);
  const menuActive = slashItems.length > 0 || mentionItems.length > 0;

  return (
    <div className="k-composer">
      <div className="k-composer__inner">
        {queued.length > 0 ? (
          <div className="k-attachments" aria-label={t("الطابور")}>
            {queued.map((q, idx) => (
              <span className="k-attachment" key={idx}>
                <Badge variant="info">{t("في الطابور")}</Badge>
                <Mono>
                  {(q.text || `[${q.images?.length ?? 0} img]`).slice(0, 48)}
                  {(q.text || "").length > 48 ? "…" : ""}
                </Mono>
                <IconButton label={t("حذف")} onClick={() => setQueued((curr) => curr.filter((_, i) => i !== idx))}>×</IconButton>
              </span>
            ))}
          </div>
        ) : null}

        {(attachments.length > 0 || pastedImages.length > 0) ? (
          <div className="k-attachments" aria-label={t("الملفات المرفقة")}>
            {attachments.map((path) => (
              <span className="k-attachment" key={path}>
                <Mono>{path}</Mono>
                <IconButton label={tf("إزالة {path}", { path })} onClick={() => setAttachments((current) => current.filter((item) => item !== path))}>×</IconButton>
              </span>
            ))}
            {pastedImages.map((img, i) => (
              <span className="k-attachment k-attachment--img" key={`${img.name}-${i}`}>
                <img src={img.dataUrl} alt={img.name} className="k-thumb" />
                <Mono>{img.name}</Mono>
                <IconButton label={t("حذف")} onClick={() => setPastedImages((curr) => curr.filter((_, idx) => idx !== i))}>×</IconButton>
              </span>
            ))}
          </div>
        ) : null}

        {error ? <div className="k-notice k-notice--error" role="alert">{error}</div> : null}

        {menuActive ? (
          <div className="k-slash-menu" role="listbox">
            {slashItems.map((it, idx) => (
              <button
                key={it.cmd}
                type="button"
                role="option"
                aria-selected={idx === menuIdx}
                className={`k-slash-menu__item ${idx === menuIdx ? "is-selected" : ""}`}
                onMouseEnter={() => setMenuIdx(idx)}
                onClick={() => it.run()}
              >
                <Mono>{it.cmd}</Mono>
                <span>{it.desc}</span>
              </button>
            ))}
            {mentionItems.map((it, idx) => (
              <button
                key={it.label}
                type="button"
                role="option"
                aria-selected={idx === menuIdx}
                className={`k-slash-menu__item ${idx === menuIdx ? "is-selected" : ""}`}
                onMouseEnter={() => setMenuIdx(idx)}
                onClick={() => applyMention(it)}
              >
                <Mono>{it.label}</Mono>
                <span>{it.kind}</span>
              </button>
            ))}
          </div>
        ) : null}

        <div
          className={`k-composer__box ${dragOver ? "is-dragover" : ""}`}
          onDragOver={(e) => { e.preventDefault(); setDragOver(true); }}
          onDragLeave={() => setDragOver(false)}
          onDrop={(e) => {
            e.preventDefault();
            setDragOver(false);
            handleFiles(e.dataTransfer.files);
          }}
        >
          <label className="k-sr-only" htmlFor="composer-input">{t("نص الرسالة")}</label>
          <textarea
            id="composer-input"
            ref={ta}
            className="k-composer__input"
            dir="auto"
            rows={2}
            placeholder={props.busy ? t("اكتب التوجيه التالي لإضافته للطابور…") : t("اكتب طلبك هنا… (/ للأوامر، @ للملفات)")}
            value={text}
            onChange={(event) => setText(event.target.value)}
            onPaste={(e) => {
              const items = e.clipboardData?.files;
              if (items && items.length > 0) handleFiles(items);
            }}
            onKeyDown={(event) => {
              if (menuActive) {
                const len = slashItems.length || mentionItems.length;
                if (event.key === "ArrowDown") {
                  event.preventDefault();
                  setMenuIdx((i) => (i + 1) % len);
                  return;
                }
                if (event.key === "ArrowUp") {
                  event.preventDefault();
                  setMenuIdx((i) => (i - 1 + len) % len);
                  return;
                }
                if (event.key === "Enter" || event.key === "Tab") {
                  event.preventDefault();
                  if (slashItems[menuIdx]) slashItems[menuIdx].run();
                  else if (mentionItems[menuIdx]) applyMention(mentionItems[menuIdx]);
                  return;
                }
                if (event.key === "Escape") {
                  setText((prev) => prev.replace(/[/ @][^\s]*$/, ""));
                  return;
                }
              }
              if (event.key === "Enter" && !event.shiftKey) {
                event.preventDefault();
                submit();
              }
            }}
          />
          <div className="k-composer__bar">
            <div className="k-composer__controls">
              <ModelSelect value={props.model} changed={modelChangedMidTurn} providerId={props.providerId} onChange={(model) => changeModel(model, props.effort)} />
              <label className="k-setting-select" title={t("مستوى الجهد")}>
                <span className="k-sr-only">{t("الجهد")}</span>
                <select className={modelChangedMidTurn ? "is-changed" : ""} value={props.effort} onChange={(event) => changeModel(props.model, event.target.value)} aria-label={t("مستوى الجهد")}>
                  <option value="low">{t("منخفض")}</option><option value="medium">{t("متوسط")}</option><option value="high">{t("عالٍ")}</option><option value="xhigh">{t("أعلى")}</option><option value="max">{t("أقصى")}</option>
                </select>
              </label>
              <label className="k-setting-select" title={t("نمط الصلاحيات")}>
                <span className="k-sr-only">{t("الصلاحيات")}</span>
                <select value={props.mode} onChange={(event) => props.onMode(event.target.value)} aria-label={t("نمط الصلاحيات")}>
                  <option value="default">{t("افتراضي")}</option><option value="acceptEdits">{t("قبول التعديلات")}</option><option value="plan">{t("خطة")}</option><option value="dontAsk">{t("بلا سؤال")}</option><option value="auto">{t("تلقائي")}</option><option value="bypassPermissions">{t("تجاوز")}</option>
                </select>
              </label>
            </div>
            <div className="k-composer__actions">
              <button type="button" className="k-context k-context--btn" onClick={props.onOpenContext} title={t("السياق والذاكرة")}>
                {contextKnown ? <><span className="k-meter" role="meter" aria-valuemin={0} aria-valuemax={props.contextWindow} aria-valuenow={props.contextUsed} aria-label={t("استخدام السياق")}><span className={pct >= 80 ? "k-meter__fill k-meter__fill--near" : "k-meter__fill"} style={{ inlineSize: `${pct}%` }} /></span><Mono>{pct}%</Mono></> : <Mono>{fmtCost(props.costMicros)}</Mono>}
              </button>
              <IconButton label={t("إرفاق ملفات")} onClick={() => void pickAttachments()}>
                <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M10.5 4.5 5.8 9.2a1.5 1.5 0 0 0 2.1 2.1l5-5a3 3 0 0 0-4.2-4.2l-5 5a4.5 4.5 0 0 0 6.4 6.4l4.2-4.2" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" /></svg>
              </IconButton>
              {props.busy && !hasDraft ? (
                <Button variant="danger" size="sm" onClick={props.onStop}>{t("إيقاف الرد")}</Button>
              ) : (
                <button type="button" className="k-sendbtn" onClick={submit} disabled={!hasDraft} aria-label={props.busy ? t("في الطابور") : t("إرسال")} title={props.busy ? t("في الطابور") : t("إرسال")}>
                  <svg width="16" height="16" viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M12 19V5m0 0-6 6m6-6 6 6" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" /></svg>
                </button>
              )}
            </div>
          </div>
        </div>

        <div className="k-composer__footer">
          <span><Mono>Enter</Mono> {t("للإرسال")} · <Mono>Shift + Enter</Mono> {t("لسطر جديد")} · <Mono>Ctrl+K</Mono> {t("لوحة الأوامر")}</span>
          {modelChangedMidTurn ? <span className="k-midturn">{t("يبدأ النموذج الجديد من الرد التالي")}</span> : null}
          <span className="k-composer__cost"><Mono>{fmtCost(props.costMicros)}</Mono></span>
          <span className="k-sr-only" role="status" aria-live="polite">{props.busy ? t("الرد قيد الإنشاء") : ""}</span>
        </div>
      </div>
    </div>
  );
}

function contextPct(used: number, window: number): number {
  if (!window) return 0;
  return Math.min(100, Math.round((used / window) * 100));
}

function fmtCost(micros: number): string {
  const usd = micros / 1_000_000;
  return usd < 1 ? `$${usd.toFixed(4)}` : `$${usd.toFixed(2)}`;
}
