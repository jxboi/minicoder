import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  AppWindow, ArrowUp, ArrowUpRight, CalendarDays, Check, ListChecks, LoaderCircle, MessageSquare,
  Pencil, Plus, Sparkles, Square, Trash2, Workflow, X,
} from "lucide-react";
import type { ChatCard, ChatTarget } from "../lib/chat";
import { api } from "../lib/ipc";
import { useAi } from "../store/ai";
import { useApp } from "../store/app";
import { openCard, useChat } from "../store/chat";
import "./chat.css";

const types = {
  workflow: { label: "Workflow", icon: Workflow, color: "var(--cat-ai)" },
  app: { label: "Form", icon: AppWindow, color: "var(--cat-data)" },
  event: { label: "Event", icon: CalendarDays, color: "var(--cat-trigger)" },
  list: { label: "List", icon: ListChecks, color: "var(--cat-logic, var(--accent))" },
};
const examples = [
  ["workflow", "Automate a task", "Summarize the top Hacker News stories by topic every morning."],
  ["app", "Build a form", "Build a feedback form with a name, a rating from 1 to 5 and a comment."],
  ["event", "Plan an event", "Organize a coding workshop next Saturday from 2 to 4 pm for 50 people. Create a registration form and email each guest a confirmation."],
] as const;

export function ChatNavigation() {
  const active = useApp((s) => s.chat);
  const { list, id, job, select, load } = useChat();
  useEffect(() => { void load(); }, [load]);
  return <>
    <button className="sidebar-inbox chat-nav" data-active={active || undefined} onClick={() => useApp.getState().showChat()}>
      <MessageSquare size={15} /> Chat
    </button>
    <button className="sidebar-inbox" disabled={!!job} onClick={() => select()}>
      <Plus size={15} className="text-muted"/> New chat
    </button>
    {!!list.length && <nav className="chat-history" aria-label="Recent chats">
      {list.map((chat) => <button key={chat.id} title={chat.title} disabled={!!job}
        aria-current={active && id === chat.id ? "page" : undefined}
        onClick={() => select(chat.id)}>{chat.title}</button>)}
    </nav>}
    <div className="mx-3 my-2 border-b border-line" />
  </>;
}

export function EditInChat({ kind, item, disabled }: {
  kind: ChatTarget["kind"]; item: { id: string; name: string }; disabled?: boolean;
}) {
  const busy = useChat((s) => !!s.job);
  return <button className="btn shrink-0 whitespace-nowrap" disabled={disabled || busy}
    title={disabled ? "Save or discard changes first" : "Edit in Chat"}
    onClick={() => useChat.getState().select(undefined, { kind, id: item.id, name: item.name })}>
    <MessageSquare size={12} /> Edit in Chat
  </button>;
}

function Result({ item, pending }: { item: ChatCard; pending: boolean }) {
  const { label, icon: Icon, color } = types[item.kind];
  return <div className="chat-result">
    <Icon size={19} style={{ color }} />
    <div className="min-w-0 flex-1">
      <div className="text-xs text-muted">{label} · {pending ? "Proposed" : item.created ? "Created" : "Updated"}
        {!pending && item.created && item.kind !== "event" && item.kind !== "list" && (item.kind === "app" ? " · Unpublished" : " · Triggers off")}
      </div>
      <div className="my-0.5 font-semibold">{item.name}</div>
      <div className="text-[13px] text-muted">{item.detail}</div>
    </div>
    {!pending && <button className="btn" aria-label={`Open ${item.name}`} onClick={() => void openCard(item)}>Open <ArrowUpRight size={13} /></button>}
  </div>;
}

export function Chat() {
  const { list, id, draft, job, error, target, send, resolve, remove, rename } = useChat();
  const chat = list.find((c) => c.id === id);
  const [action, setAction] = useState<"rename" | "delete" | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const bottom = useRef<HTMLDivElement>(null);
  const lastReply = useRef<HTMLDivElement>(null);
  const previousJob = useRef(job);
  // Only reveal a completed request. Opening history and renaming are instant.
  useLayoutEffect(() => {
    const previous = previousJob.current;
    previousJob.current = job;
    if (!job && !error && previous && previous.id === id && previous.request === chat?.messages.at(-1)?.request) {
      const reply = lastReply.current;
      reply?.classList.add("chat-reveal");
      return () => reply?.classList.remove("chat-reveal");
    }
  }, [job, error, id, chat]);
  const empty = !chat && !job;
  const pending = chat?.pending;
  useEffect(() => { setAction(null); input.current?.focus(); }, [id]);
  useEffect(() => {
    bottom.current?.scrollIntoView({ block: "end" });
    if (!job && !pending) input.current?.focus();
  }, [chat, job, pending, error]);
  return <section className="chat-page">
    <header data-tauri-drag-region className="flex h-12 shrink-0 items-center gap-2 border-b border-line px-5">
      <MessageSquare size={15} className="text-accent" />
      {action === "rename" && chat ?
        <form className="flex min-w-0 items-center gap-1" onSubmit={(e) => {
          e.preventDefault();
          const title = String(new FormData(e.currentTarget).get("title")).trim();
          if (title) { void rename(title); setAction(null); }
        }}>
          <input className="rounded border border-line bg-bg px-2 py-1" autoFocus name="title" aria-label="Chat title" defaultValue={chat.title} />
          <button className="btn" aria-label="Save title"><Check size={14} /></button>
          <button type="button" className="btn" onClick={() => setAction(null)}>Cancel</button>
        </form> : <span className="truncate font-medium">{chat?.title ?? "Chat"}</span>}
      {chat && !action && <>
        <button className="chat-icon" aria-label="Rename chat" title="Rename chat" disabled={!!job} onClick={() => setAction("rename")}><Pencil size={14} /></button>
        <button className="chat-icon" aria-label="Delete chat" title="Delete chat" disabled={!!job} onClick={() => setAction("delete")}><Trash2 size={14} /></button>
      </>}
      {action === "delete" && <div className="flex items-center gap-2">
        Delete chat and keep all items?
        <button className="btn" onClick={() => void remove()}>Delete</button>
        <button className="btn" onClick={() => setAction(null)}>Cancel</button>
      </div>}
    </header>
    <div className={empty ? "chat-body empty" : "chat-body"}>
      {empty ? <div className="chat-intro">
        <div className="chat-mark"><Sparkles size={24} /></div>
        <h1>{target ? "What would you like to change?" : "What would you like to build?"}</h1>
        <p>{target ? "Describe your edits and I’ll update the saved item." : "Describe a workflow, form or event. I’ll build it and connect the pieces."}</p>
      </div> : <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="chat-column chat-thread" role="log" aria-label="Conversation">
          {chat?.messages.map((m, i) => {
            const reviewing = !!pending && i === chat.messages.length - 1;
            return <article key={m.request}>
              <div className="chat-prompt">{m.prompt}</div>
              <div ref={i === chat.messages.length - 1 ? lastReply : null}>
                <div className="mb-2 flex items-center gap-2 text-[13px] font-semibold"><Sparkles className="text-accent" size={15} /> MiniCoder</div>
                <p className="whitespace-pre-wrap">{reviewing ? "Here’s what I’ll change." : m.reply}</p>
                {m.items.map((item, index) => <Result key={index} item={item} pending={reviewing} />)}
                {reviewing && !job && <div className="mt-4">
                  {pending.map((reason, j) => <p className="mb-2 text-[13px] text-[var(--warn)]" key={j}>{reason}</p>)}
                  <button className="btn-primary mr-2" onClick={() => void resolve(true, true)}>Apply changes</button>
                  <button className="btn" onClick={() => void resolve(false, false)}>Discard</button>
                </div>}
              </div>
            </article>;
          })}
          {job && <>
            {job.prompt && <div className="chat-prompt">{job.prompt}</div>}
            <div role="status" className="flex items-center gap-2 text-muted"><LoaderCircle size={16} className="animate-spin" />
              {job.saving ? "Saving changes…" : "Planning and checking your changes…"}
              {!job.saving && <button className="btn" onClick={() => void api.copilotCancel(job.request)}><Square size={10} /> Stop</button>}
            </div>
          </>}
          <div ref={bottom} />
        </div>
      </div>}
      <div className="chat-column shrink-0 pb-6">
        {error && <div role="alert" className="mb-3 flex items-center gap-2 text-[13px] text-[var(--danger)]">
          {error} <button className="btn shrink-0" onClick={() => useAi.getState().openSettings("ai")}>AI settings</button>
        </div>}
        {!pending && <form className="chat-composer" onSubmit={(e) => { e.preventDefault(); void send(); }}>
          {target && <button type="button" className="btn mb-2" onClick={() => useChat.setState({ target: undefined })}>
            {types[target.kind].label} · {target.name} <X size={12} />
          </button>}
          <textarea ref={input} aria-label="Message Chat" disabled={!!job}
            placeholder={empty && !target ? "Describe what you need…" : "Ask for a change…"} value={draft}
            onChange={(e) => useChat.setState({ draft: e.target.value })}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault(); void send();
              }
            }} />
          <div className="flex items-center justify-between">
            <span className="text-xs text-muted">Enter to send · Shift + Enter for a new line</span>
            <button aria-label="Send message" className="chat-send" disabled={!draft.trim() || !!job}><ArrowUp size={18} /></button>
          </div>
        </form>}
        {empty && !target && <div className="chat-examples">
          {examples.map(([kind, title, prompt]) => {
            const { icon: Icon, color } = types[kind];
            return <button key={kind} onClick={() => { useChat.setState({ draft: prompt }); input.current?.focus(); }}>
              <Icon size={16} style={{ color }} /> {title}
            </button>;
          })}
        </div>}
      </div>
    </div>
  </section>;
}
