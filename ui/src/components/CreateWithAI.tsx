import { ArrowUp, Sparkles, Square, X } from "lucide-react";
import { useRef, useState } from "react";
import type { ChatTurn, CreateScope } from "../lib/chat";
import { errorMessage } from "../lib/errors";
import { api } from "../lib/ipc";
import { useAi } from "../store/ai";
import { useChat } from "../store/chat";
import { useEvents } from "../store/events";
import { useMiniApps } from "../store/miniApps";
import { ModalDialog } from "./ModalDialog";
import "./chat.css";

const examples = {
  app: "A feedback form with a name, a rating from 1 to 5 and a comment",
  event: "A coding workshop next Saturday from 2 to 4 pm for 50 people",
};

export function CreateWithAI({ scope, inline, disabled }: {
  scope: CreateScope; inline?: boolean; disabled?: boolean;
}) {
  const label = scope === "app" ? "mini app" : "event";
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const [turns, setTurns] = useState<ChatTurn[]>([]);
  const [error, setError] = useState("");
  const [job, setJob] = useState<{ request: string; saving: boolean }>();
  const [id, setId] = useState(() => crypto.randomUUID());
  const input = useRef<HTMLTextAreaElement>(null);
  const chatBusy = useChat((s) => !!s.job);
  const settingsOpen = useAi((s) => s.open);
  const question = turns.at(-1)?.reply;

  function reset() {
    setOpen(false);
    setId(crypto.randomUUID());
    setTurns([]);
    setDraft("");
    setError("");
  }

  async function send() {
    const prompt = draft.trim();
    if (!prompt || disabled || job) return;
    const request = crypto.randomUUID();
    setJob({ request, saving: false });
    setError("");
    try {
      const chat = await api.chat({ action: "send", scope, id, request, prompt,
        zone: Intl.DateTimeFormat().resolvedOptions().timeZone });
      if (!chat.pending) {
        setTurns(chat.messages);
        setDraft("");
        requestAnimationFrame(() => input.current?.focus());
        return;
      }
      setJob({ request, saving: true });
      const resolve = (accept: boolean) => api.chat({ action: "resolve", id, request, accept, confirmed: false });
      const saved = await resolve(true).catch(async (problem) => {
        // Release a stale proposal so the same thread can retry. If the save
        // succeeded but its response was lost, resolve returns the saved turn.
        const result = await resolve(false);
        if (result.messages.at(-1)?.items[0]?.id) return result;
        throw problem;
      });
      const item = saved.messages.at(-1)?.items[0];
      if (!item?.id || !item.created || item.kind !== scope) throw new Error("Check the result in Chat.");
      // A user can leave the inline composer while the request is in flight.
      const active = !!input.current;
      reset();
      if (scope === "app") {
        await useMiniApps.getState().refresh(false);
        if (active && await useMiniApps.getState().open(item.id)) useMiniApps.getState().setTab("fields");
      } else {
        await useEvents.getState().refresh();
        if (active) useEvents.getState().open(item.id);
      }
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setJob(undefined);
      void useChat.getState().load();
    }
  }

  function continueInChat() {
    const prompt = [...turns.map((turn) => turn.prompt), draft.trim()].filter(Boolean).join("\n");
    useChat.getState().select();
    useChat.setState({ draft: prompt });
  }

  const title = "Create " + (scope === "app" ? "a mini app" : "an event") + " with AI";
  const composer = <div className="flex flex-col gap-3 text-left text-[13px]">
    <div className="flex items-center gap-2 font-medium">
      <Sparkles size={16} className="text-accent" /> {title}
      {!inline && <button className="chat-icon ml-auto" aria-label="Close" disabled={!!job} onClick={reset}><X size={14} /></button>}
    </div>
    {question && <div className="flex flex-col gap-2">
      <p className="max-h-24 overflow-auto whitespace-pre-wrap break-words text-muted">{turns.at(-1)?.prompt}</p>
      <p role="status" className="whitespace-pre-wrap">{question}</p>
    </div>}
    {error && <div role="alert" className="flex items-center gap-2 text-[var(--danger)]">
      {error}
      <button className="btn shrink-0" onClick={() => useAi.getState().openSettings("ai")}>AI settings</button>
    </div>}
    <form className="chat-composer" onSubmit={(e) => { e.preventDefault(); void send(); }}>
      <textarea ref={input} data-modal-initial aria-label={"Describe " + label} value={draft}
        placeholder={question ? "Reply with more details…" : examples[scope]} disabled={!!job}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            void send();
          }
        }} />
      <div className="flex items-center justify-between gap-2">
        {job ? <>
          <span role="status">{job.saving ? "Saving" : "Creating"} your {label}…</span>
          {!job.saving && <button type="button" className="btn" onClick={() => void api.copilotCancel(job.request)}><Square size={10} /> Stop</button>}
        </> : <>
          <span className="text-xs text-muted">Enter to send · Shift + Enter for a new line</span>
          <button className="chat-send" aria-label={"Create " + label} disabled={!draft.trim() || disabled}><ArrowUp size={18} /></button>
        </>}
      </div>
    </form>
    <div className="flex items-center justify-between gap-2 text-xs text-muted">
      {question ? <button className="btn" disabled={!!job} onClick={reset}>Start over</button> : <span>Need connected items?</span>}
      <button className="btn" disabled={!!job || chatBusy} onClick={continueInChat}>Continue in Chat</button>
    </div>
  </div>;

  if (inline) return <div className="my-4 w-full max-w-[560px]">{composer}</div>;
  return <>
    <button className="btn mb-2 w-full justify-center" disabled={disabled}
      title={disabled ? "Save or discard changes first" : title} onClick={() => setOpen(true)}>
      <Sparkles size={13} /> Create with AI
    </button>
    {open && !settingsOpen && <ModalDialog label={title} width={580} onClose={() => { if (!job) reset(); }}>
      <div className="overflow-y-auto p-5">{composer}</div>
    </ModalDialog>}
  </>;
}
