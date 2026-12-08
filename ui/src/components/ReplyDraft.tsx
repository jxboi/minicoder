import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Copy, CornerDownRight, ExternalLink, Send, Trash2, X } from "lucide-react";
import { errorMessage } from "../lib/errors";
import { api } from "../lib/ipc";
import type { DraftView, ReplyItem } from "../lib/types";
import { relativeTime } from "../preview/History";
import { useInbox } from "../store/inbox";
import { toast } from "../store/toast";
import { mailService } from "../lib/mail";
import { EmailCard } from "./EmailCard";

/** How long typing pauses before the draft saves. It also saves on blur,
 * on closing, and when the window hides. */
const SAVE_AFTER_MS = 400;

type Saving = "saved" | "saving" | "unsaved" | "failed";

/** Copies text, falling back to a selection where the clipboard API isn't
 * allowed. */
async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return;
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    if (!ok) throw new Error("The clipboard isn't available here.");
  }
}

/** States of a reply's email that end without sending: the draft is
 * proposed again from scratch. */
const UNSENT = ["rejected", "superseded", "expired"];

/** **Draft reply** (docs/EMAIL-CONNECTOR-PLAN.md, Phase 4): the question
 * the draft answers with its quoted passage, the proposed recipient (that
 * message's sender) and the person's own text, together. The text saves
 * locally as it's typed and comes back after a restart. When a newer
 * question has marked the conversation since the draft was started, it
 * shows beside the draft, above **Copy reply**.
 *
 * **Send…** (Phase 5, Outlook only) proposes the saved draft: the values
 * that would be sent show together below it, and nothing is sent until
 * **Approve and send**. Editing the text after that withdraws the
 * proposal, so the new text needs its own approval. */
export function ReplyDraft({ item }: { item: ReplyItem }) {
  const [loadError, setLoadError] = useState<string | null>(null);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const [proposing, setProposing] = useState(false);
  const load = useRef<{
    itemId: string;
    messageId: string;
    attempt: number;
    request: Promise<DraftView>;
  } | null>(null);
  const [view, setView] = useState<DraftView | null>(null);
  const [text, setText] = useState("");
  const [saving, setSaving] = useState<Saving>("saved");
  // What the store holds, and the save in flight: saves go one at a time,
  // each with the latest text, so none is lost or lands out of order.
  const saved = useRef("");
  const latest = useRef("");
  const answers = useRef<string | null>(null);
  const chain = useRef<Promise<boolean>>(Promise.resolve(true));
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const flush = useCallback((messageId?: string) => {
    clearTimeout(timer.current);
    chain.current = chain.current.then(async () => {
      const body = latest.current;
      const target = messageId ?? answers.current;
      if (!target) return false;
      if (body === saved.current && !messageId) return true;
      setSaving("saving");
      try {
        const next = await api.saveReplyDraft(item.id, target, body);
        saved.current = body;
        answers.current = next.draft?.messageId ?? target;
        setView(next);
        setSaving(latest.current === body ? "saved" : "unsaved");
        return true;
      } catch (e) {
        setSaving("failed");
        toast(`The draft didn't save: ${errorMessage(e)}`, 7000);
        return false;
      }
    });
    return chain.current;
  }, [item.id]);

  // Load the draft, and again whenever the item shows a different question
  // (a poll found a newer one) so the flag appears beside the draft.
  useEffect(() => {
    let live = true;
    const pending = load.current;
    const request = pending?.itemId === item.id && pending.messageId === item.messageId && pending.attempt === loadAttempt
      ? pending.request
      : api.replyDraft(item.id);
    load.current = { itemId: item.id, messageId: item.messageId, attempt: loadAttempt, request };
    void request.then(
      (v) => {
        if (!live) return;
        setLoadError(null);
        setView(v);
        if (answers.current === null) {
          const body = v.draft?.body ?? "";
          saved.current = body;
          latest.current = body;
          answers.current = v.draft?.messageId ?? v.item.messageId;
          setText(body);
        }
      },
      (e) => {
        if (live) setLoadError(errorMessage(e));
      },
    );
    return () => {
      live = false;
    };
  }, [item.id, item.messageId, loadAttempt]);

  // Closing, or the window hiding, saves what's typed.
  useEffect(() => {
    const onHide = () => document.visibilityState === "hidden" && void flush();
    document.addEventListener("visibilitychange", onHide);
    window.addEventListener("pagehide", onHide);
    return () => {
      document.removeEventListener("visibilitychange", onHide);
      window.removeEventListener("pagehide", onHide);
      void flush().then(() => useInbox.getState().refresh());
    };
  }, [flush]);

  const edit = (body: string) => {
    setText(body);
    latest.current = body;
    setSaving("unsaved");
    clearTimeout(timer.current);
    timer.current = setTimeout(() => void flush(), SAVE_AFTER_MS);
  };

  const copy = async () => {
    await flush();
    try {
      await copyText(latest.current);
      toast(`Reply copied. Paste it into ${mailService(item.link)} to send it from there.`, 6000);
    } catch (e) {
      toast(String(e), 7000);
    }
  };

  const propose = async () => {
    setProposing(true);
    try {
      if (!(await flush()) || latest.current !== saved.current) return;
      const email = await api.proposeReply(item.id);
      useInbox.getState().putEmail(email);
      setView((v) => (v ? { ...v, email } : v));
      if (email.state === "accepted") toast("This reply was already sent. Nothing more was sent.", 6000);
    } catch (e) {
      toast(`Couldn't prepare the reply for approval: ${errorMessage(e)}`, 8000);
    } finally {
      setProposing(false);
    }
  };

  const discard = async () => {
    if (!window.confirm("Discard this draft? Its text can't be recovered.")) return;
    clearTimeout(timer.current);
    await chain.current;
    try {
      const next = await api.discardReplyDraft(item.id);
      saved.current = "";
      latest.current = "";
      answers.current = next.item.messageId;
      setText("");
      setView(next);
      setSaving("saved");
    } catch (e) {
      toast(String(e), 7000);
    }
  };

  const close = () => useInbox.getState().closeDraft();
  const retry = () => {
    setLoadError(null);
    setLoadAttempt((attempt) => attempt + 1);
  };
  const loadFailure = loadError && (
    <div className="flex flex-wrap items-center gap-2 text-muted">
      <span role="alert">Couldn't load the draft: {loadError}</span>
      <button className="btn" onClick={retry}>Retry</button>
    </div>
  );
  if (!view) {
    return (
      <section className="reply-draft flex items-center justify-between gap-2 text-muted" aria-label="Draft reply">
        {loadFailure || <span role="status">Loading the draft…</span>}
        <button className="inbox-run" onClick={close} aria-label="Close the draft">Close</button>
      </section>
    );
  }
  const draft = view.draft;
  // What the draft answers: its own record, or the item's question before
  // the first save.
  const source = draft ?? {
    question: view.item.question,
    quote: view.item.quote,
    subject: view.item.subject,
    toName: view.item.fromName,
    toAddress: view.item.fromAddress,
  };
  const subject = source.subject || "(no subject)";
  const newer = view.newer ? view.item : null;
  const outlook = mailService(item.link) === "Outlook";
  // The email for the message this draft answers now, if any.
  const email = view.email && (!draft || view.email.replyTo === draft.messageId) ? view.email : undefined;
  const live = email && !UNSENT.includes(email.state) ? email : undefined;
  const sent = live?.state === "accepted";

  return (
    <section className="reply-draft" aria-label="Draft reply">
      <div className="reply-draft-head">
        <span className="font-medium text-text">Draft reply</span>
        <span className="text-subtle">· saved on this computer only</span>
        <span className="flex-1" />
        <span className="reply-draft-state" data-state={saving}>
          {saving === "saving"
            ? "Saving…"
            : saving === "unsaved"
              ? "Editing…"
              : saving === "failed"
                ? "Not saved"
                : draft
                  ? `Saved ${relativeTime(draft.updatedAt)}`
                  : "Nothing saved yet"}
        </span>
        <button
          className="inbox-run"
          onClick={close}
          disabled={proposing}
          title="Close. The draft is kept."
          aria-label="Close the draft"
        >
          <X size={12} />
        </button>
      </div>

      {loadFailure}
      <dl className="reply-draft-fields">
        <dt>Answers</dt>
        <dd>
          {source.question}
          <q className="inbox-reply-quote">{source.quote}</q>
        </dd>
        <dt>To</dt>
        <dd>
          <span className="font-medium">{source.toName || source.toAddress}</span>{" "}
          {source.toName && <span className="text-muted">&lt;{source.toAddress}&gt;</span>}
        </dd>
        <dt>Subject</dt>
        <dd>{/^re:/i.test(subject) ? subject : `Re: ${subject}`}</dd>
      </dl>

      <textarea
        className="reply-draft-text"
        value={text}
        readOnly={proposing}
        placeholder={`Write your reply to ${source.toName || source.toAddress}…`}
        onChange={(e) => edit(e.target.value)}
        onBlur={() => void flush()}
        rows={7}
        aria-label="Reply text"
        spellCheck
      />

      {newer && (
        <div className="reply-draft-newer" role="alert">
          <AlertTriangle size={13} className="mt-0.5 shrink-0" />
          <div className="min-w-0 flex-1">
            <div>
              <span className="font-medium">A newer message arrived since you started this draft.</span>{" "}
              <span className="text-muted">
                {newer.fromName || newer.fromAddress}
                {(() => {
                  const t = Date.parse(newer.received);
                  return Number.isNaN(t) ? "" : `, ${relativeTime(t)}`;
                })()}
              </span>
            </div>
            <div className="mt-1">{newer.question}</div>
            <q className="inbox-reply-quote">{newer.quote}</q>
            <div className="reply-draft-newer-actions">
              {newer.link && (
                <a href={newer.link} target="_blank" rel="noreferrer" className="inbox-run">
                  <ExternalLink size={11} /> Read it in {mailService(newer.link)}
                </a>
              )}
              <button
                className="routine-secondary"
                onClick={() => void flush(newer.messageId)}
                disabled={proposing}
                title="Keep your text and reply to the newer message, and its sender, instead"
              >
                <CornerDownRight size={12} /> Answer the newer message
              </button>
            </div>
          </div>
        </div>
      )}

      {email && UNSENT.includes(email.state) && email.outcome && (
        <p className="email-card-outcome" data-state={email.state}>
          {email.outcome}
        </p>
      )}
      {live && (
        <EmailCard
          email={live}
          onChange={(after) => setView((v) => (v ? { ...v, email: after } : v))}
        />
      )}

      <div className="label-proposal-actions">
        <button className="routine-quiet" disabled={proposing || (!draft && !text)} onClick={() => void discard()}>
          <Trash2 size={11} /> Discard
        </button>
        <span className="flex-1" />
        {!sent && (
          <span className="text-subtle">
            {outlook ? "Nothing is sent until you approve it." : "Read-only: MiniCoder doesn't send Gmail."}
          </span>
        )}
        <button className={outlook ? "routine-secondary" : "label-approve"} disabled={!text.trim()} onClick={() => void copy()}>
          <Copy size={12} /> {newer ? "Copy anyway" : "Copy reply"}
        </button>
        {outlook && !live && (
          <button
            className="label-approve"
            disabled={!text.trim() || proposing}
            onClick={() => void propose()}
            title="Shows exactly what would be sent, for you to approve. Nothing is sent yet."
          >
            <Send size={12} /> {proposing ? "Preparing approval…" : newer ? "Send anyway…" : "Send…"}
          </button>
        )}
        {sent && <span className="text-subtle">Sent {relativeTime(live.settledAt ?? live.updatedAt)}</span>}
      </div>
    </section>
  );
}
