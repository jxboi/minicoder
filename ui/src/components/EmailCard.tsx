import { useState } from "react";
import { AlertTriangle, Check, CircleCheck, Clock, ExternalLink, Pencil, RotateCw, Search, Send, X } from "lucide-react";
import { api } from "../lib/ipc";
import type { OutboxEmail } from "../lib/types";
import { relativeTime } from "../preview/History";
import { useInbox } from "../store/inbox";
import { toast } from "../store/toast";

/** Outlook's Sent Items on the web, for checking by hand. */
export const SENT_ITEMS = "https://outlook.office.com/mail/sentitems";

const HEADLINE: Record<string, string> = {
  proposed: "Waiting for your approval",
  queued: "Approved: sending",
  sending: "Sending…",
  accepted: "Sent",
  failed: "Not sent",
  uncertain: "May not have been sent",
  rejected: "Rejected: not sent",
  superseded: "Not sent: the draft changed",
  expired: "Not sent: the approval expired",
};

/** Where a mini app's **Email the patron** emails come from
 * (docs/MINI-APPS-PLAN.md, Phase 3b). */
export const FROM_MINI_APP = "mini_app_record";

/** How long until `at`, in words. */
function untilText(at: number): string {
  const mins = Math.round((at - Date.now()) / 60_000);
  if (mins <= 1) return "in a minute";
  if (mins < 60) return `in ${mins} minutes`;
  const hours = Math.round(mins / 60);
  if (hours <= 36) return hours === 1 ? "in an hour" : `in ${hours} hours`;
  return `in ${Math.round(hours / 24)} days`;
}

/** One email in the outbox (docs/EMAIL-CONNECTOR-PLAN.md, Phase 5), with
 * everything that's sent together: the account it's sent from, the exact
 * recipient, the subject and the text, and the approval's expiry. What a
 * person can do depends on its state: approve or reject a proposal, check
 * Sent Items for an uncertain one, or send a failed or uncertain one again
 * (asking first). "Sent" means Outlook accepted it, not that it arrived.
 * A mini app email waiting for approval can be edited here, which needs a
 * new approval, or skipped. */
export function EmailCard({ email, onChange }: { email: OutboxEmail; onChange?: (e: OutboxEmail) => void }) {
  const [busy, setBusy] = useState<string | null>(null);
  const [editing, setEditing] = useState<{ subject: string; body: string } | null>(null);
  const state = email.state;
  const record = email.source === FROM_MINI_APP;
  const noun = record ? "email" : "reply";

  const act = async (what: string, call: () => Promise<OutboxEmail>) => {
    if (busy) return;
    setBusy(what);
    try {
      const after = await call();
      useInbox.getState().putEmail(after);
      onChange?.(after);
      if (after.state === "accepted" && what !== "check") toast(`Sent: Outlook accepted the ${noun}.`);
      else if (after.state === "rejected") toast(record ? "Skipped. Nothing was sent." : "Rejected. Nothing was sent.");
      else if (what === "edit") toast("Saved. Check it and approve it again.");
      else if (after.outcome && after.state !== "proposed") toast(after.outcome, 7000);
    } catch (e) {
      toast(String(e), 8000);
      void useInbox.getState().refresh();
    } finally {
      setBusy(null);
    }
  };

  const approve = () => act("approve", () => api.approveEmail(email.id, email.approval ?? ""));
  const reject = () => act("reject", () => api.rejectEmail(email.id));
  const check = () => act("check", () => api.checkSentItems(email.id));
  const save = () => {
    if (!editing) return;
    void act("edit", () => api.editEmail(email.id, editing.subject, editing.body)).then(() => setEditing(null));
  };
  const again = () => {
    const ask =
      state === "uncertain"
        ? `Outlook may already have sent this ${noun}. Check Sent Items first: sending it again could send it twice.\n\nSend it again anyway?`
        : `Send this ${noun} to ${email.recipients.map((r) => r.address).join(", ")} again?`;
    if (!window.confirm(ask)) return;
    void act("again", () => api.sendEmailAgain(email.id, email.attempts));
  };

  const to = email.recipients;
  const held = state === "queued" && email.notBefore != null && email.notBefore > Date.now();
  const headline = held ? `Waiting to send ${untilText(email.notBefore!)}` : (HEADLINE[state] ?? state);
  const settledAt = email.settledAt ?? email.updatedAt;
  return (
    <section className="email-card" data-state={state} aria-label={`${record ? "Email" : "Reply"} ${HEADLINE[state] ?? state}`}>
      <div className="email-card-head">
        {state === "accepted" ? (
          <CircleCheck size={13} className="text-[var(--ok)]" />
        ) : state === "failed" || state === "uncertain" ? (
          <AlertTriangle size={13} className="text-danger" />
        ) : state === "proposed" ? (
          <Send size={13} className="text-subtle" />
        ) : (
          <Clock size={13} className="text-subtle" />
        )}
        <span className="font-medium text-text">{headline}</span>
        <span className="flex-1" />
        {state === "proposed" && email.expiresAt != null && (
          <span className="text-subtle" title={new Date(email.expiresAt).toLocaleString()}>
            approval expires {untilText(email.expiresAt)}
          </span>
        )}
        {state === "accepted" && <span className="text-subtle">{relativeTime(settledAt)}</span>}
      </div>

      <dl className="reply-draft-fields">
        <dt>From</dt>
        <dd>{email.account}</dd>
        <dt>To</dt>
        <dd>
          {to.map((r, i) => (
            <span key={r.address}>
              {i > 0 && ", "}
              {r.name ? (
                <>
                  <span className="font-medium">{r.name}</span> <span className="text-muted">&lt;{r.address}&gt;</span>
                </>
              ) : (
                <span className="font-medium">{r.address}</span>
              )}
            </span>
          ))}
        </dd>
        <dt>Subject</dt>
        <dd>
          {editing ? (
            <input
              className="field"
              aria-label="Subject"
              value={editing.subject}
              onChange={(e) => setEditing({ ...editing, subject: e.target.value })}
            />
          ) : (
            email.subject
          )}
        </dd>
      </dl>
      {editing ? (
        <textarea
          className="field email-card-body resize-y"
          aria-label="Message"
          rows={7}
          value={editing.body}
          onChange={(e) => setEditing({ ...editing, body: e.target.value })}
        />
      ) : (
        <pre className="email-card-body">{email.body}</pre>
      )}

      {email.outcome && state !== "proposed" && <p className="email-card-outcome">{email.outcome}</p>}
      {state === "accepted" && email.providerRequest && (
        <p className="text-[11px] text-subtle">
          Outlook's answer: {email.providerStatus ?? "found"}
          {email.providerRequest ? ` · request ${email.providerRequest}` : ""}
        </p>
      )}

      {state === "proposed" && editing && (
        <div className="label-proposal-actions">
          <span className="text-subtle">Saving needs a new approval: what you approved before won't be sent.</span>
          <span className="flex-1" />
          <button className="routine-secondary" disabled={!!busy} onClick={() => setEditing(null)}>
            Cancel
          </button>
          <button className="label-approve" disabled={!!busy} onClick={save}>
            <Check size={12} /> {busy === "edit" ? "Saving…" : "Save"}
          </button>
        </div>
      )}
      {state === "proposed" && !editing && (
        <div className="label-proposal-actions">
          <span className="text-subtle">
            {record
              ? `Sent exactly as shown, from ${email.account}, only to the record's own address. Edit it and you approve again.`
              : `Sent exactly as shown, from ${email.account}. Edit the draft and you approve again.`}
          </span>
          <span className="flex-1" />
          {record && (
            <button className="routine-secondary" disabled={!!busy} onClick={() => setEditing({ subject: email.subject, body: email.body })}>
              <Pencil size={12} /> Edit
            </button>
          )}
          <button className="routine-secondary" disabled={!!busy} onClick={() => void reject()}>
            <X size={12} /> {record ? (busy === "reject" ? "Skipping…" : "Skip") : busy === "reject" ? "Rejecting…" : "Reject"}
          </button>
          <button className="label-approve" disabled={!!busy} onClick={() => void approve()}>
            <Check size={12} /> {busy === "approve" ? "Sending…" : "Approve and send"}
          </button>
        </div>
      )}
      {(state === "failed" || state === "uncertain") && (
        <div className="label-proposal-actions">
          {state === "uncertain" && (
            <a href={SENT_ITEMS} target="_blank" rel="noreferrer" className="inbox-run">
              <ExternalLink size={11} /> Open Sent Items
            </a>
          )}
          <span className="flex-1" />
          <button className="routine-secondary" disabled={!!busy} onClick={again}>
            <RotateCw size={12} /> {busy === "again" ? "Sending…" : "Send again…"}
          </button>
          {state === "uncertain" && (
            <button className="label-approve" disabled={!!busy} onClick={() => void check()}>
              <Search size={12} /> {busy === "check" ? "Checking…" : "Check Sent Items"}
            </button>
          )}
        </div>
      )}
    </section>
  );
}
