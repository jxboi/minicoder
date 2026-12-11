import { useEffect, useMemo } from "react";
import { Check, CircleAlert, ClipboardPen, ExternalLink, Flag, Inbox as InboxIcon, KeyRound, Mail, PartyPopper, PenLine, Tag, UserCheck, X } from "lucide-react";
import { relativeTime } from "../preview/History";
import { openRun } from "../store/preview";
import { useInbox } from "../store/inbox";
import { useApp } from "../store/app";
import { whenText } from "../store/triggers";
import { useAi } from "../store/ai";
import { useConnections } from "../store/connections";
import { decisionWord, useWaits, waitId, type DecisionReceipt } from "../store/waits";
import { useWorkflows } from "../store/workflows";
import { ReplyDraft } from "./ReplyDraft";
import { EmailCard, FROM_MINI_APP } from "./EmailCard";
import { AnswerFields } from "../preview/AnswerFields";
import { isNotionDestinationWait, NotionDestinationChoicesView, primaryWaitOption, waitOptionLabel } from "../preview/NotionDestinationChoices";
import type { ConnectionKind, FailureGroup, InboxLabel, JsonValue, OpenWait, OutboxEmail, PageItem, ReplyItem } from "../lib/types";
import { mailService } from "../lib/mail";

/** How often Inbox refreshes: often while it's open, now and then for the
 * sidebar's count. The runner is another process and pushes nothing. */
const OPEN_POLL_MS = 4_000;
const BADGE_POLL_MS = 15_000;

/** Keeps the Inbox list (and so the sidebar's count) fresh: on opening it,
 * while it's open, and when the window comes back. */
export function useInboxPoll() {
  const open = useApp((s) => s.inbox);
  useEffect(() => {
    const refresh = () => {
      void useInbox.getState().refresh();
      void useWaits.getState().refresh();
    };
    refresh();
    const t = setInterval(() => document.visibilityState === "visible" && refresh(), open ? OPEN_POLL_MS : BADGE_POLL_MS);
    const onVisible = () => document.visibilityState === "visible" && refresh();
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", refresh);
    return () => {
      clearInterval(t);
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", refresh);
    };
  }, [open]);
}

/** Inbox: what every routine is waiting on a person for. First, failures
 * only they can fix (one item per routine and connection, however many
 * runs hit it); then mail that may need a reply, and Notion pages a rule
 * flagged, to review; then label suggestions to approve or skip. Each still
 * belongs to its run, which is a click away. */
export function Inbox() {
  const { failures, replies, pages, emails, items, total: inboxTotal, next, loaded, error, retrying, loadingMore } = useInbox();
  const approvals = useApprovals();
  return (
    <InboxView
      failures={failures}
      replies={replies}
      pages={pages}
      emails={emails}
      items={items}
      approvals={approvals}
      inboxTotal={inboxTotal}
      next={next}
      loaded={loaded}
      error={error}
      retrying={retrying}
      loadingMore={loadingMore}
      onRetry={() => void useInbox.getState().retry()}
      onLoadMore={() => void useInbox.getState().loadMore()}
    />
  );
}

export function InboxView({
  failures,
  replies,
  pages,
  emails = [],
  items,
  approvals,
  inboxTotal,
  next,
  loaded,
  error,
  retrying,
  loadingMore,
  onRetry,
  onLoadMore,
}: {
  failures: FailureGroup[];
  replies: ReplyItem[];
  pages: PageItem[];
  /** Email in the outbox (Phase 5 of the email plan). A reply's email
   * shows on its item; one whose item has left the list shows alone. */
  emails?: OutboxEmail[];
  items: InboxLabel[];
  approvals: OpenWait[];
  inboxTotal: number;
  next?: string;
  loaded: boolean;
  error: string | null;
  retrying: boolean;
  loadingMore: boolean;
  onRetry: () => void;
  onLoadMore: () => void;
}) {
  const total = inboxTotal + approvals.length;
  const onItem = new Set(replies.map((r) => r.id));
  const alone = emails.filter((e) => !e.sourceId || !onItem.has(e.sourceId));
  const hasInboxItems = items.length > 0 || failures.length > 0 || replies.length > 0 || pages.length > 0 || alone.length > 0;
  const unavailable = error !== null && !hasInboxItems && approvals.length === 0;
  return (
    <div className="inbox flex min-h-0 min-w-0 flex-1 flex-col">
      <header data-tauri-drag-region className="inbox-head">
        <InboxIcon size={15} className="text-subtle" />
        <h1>Inbox</h1>
        {total > 0 && (
          <span className={failures.length > 0 ? "text-[var(--danger)]" : "text-muted"} data-inbox-total data-failing={failures.length > 0 || undefined}>
            {total} waiting on you
          </span>
        )}
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <InboxReceipts />
        {unavailable ? (
          <div className="inbox-empty" role="alert">
            <CircleAlert size={22} className="text-danger" />
            <p className="font-medium">Inbox is unavailable.</p>
            <p className="max-w-[420px] text-muted">{error}</p>
            <button type="button" className="btn mt-2" disabled={retrying} onClick={onRetry}>
              {retrying ? "Retrying…" : "Retry"}
            </button>
          </div>
        ) : !loaded && approvals.length === 0 ? (
          <p className="inbox-empty text-muted">Loading…</p>
        ) : approvals.length === 0 && !hasInboxItems ? (
          <div className="inbox-empty">
            <PartyPopper size={22} className="text-subtle" />
            <p className="font-medium">You're all caught up.</p>
            <p className="text-muted">
              Approvals your workflows wait for, mail that may need a reply, Notion pages your rules flag, labels your routines
              suggest, and failures only you
              can fix show up here.
            </p>
          </div>
        ) : (
          <ul className="inbox-list" aria-label="Waiting on you">
            {error && (
              <li className="flex items-center justify-between gap-3 rounded-lg border border-[var(--danger)]/40 bg-surface px-3 py-2 text-[12px]" role="alert">
                <span className="text-danger">Inbox couldn't refresh: {error}</span>
                <button type="button" className="btn h-7 shrink-0" disabled={retrying} onClick={onRetry}>
                  {retrying ? "Retrying…" : "Retry"}
                </button>
              </li>
            )}
            {approvals.map((w) => (w.wait.kind === "form" ? <AnswersRow key={waitId(w)} w={w} /> : <ApprovalRow key={waitId(w)} w={w} />))}
            {failures.map((group) => (
              <FailureRow key={group.id} group={group} />
            ))}
            {alone.map((email) => (
              <EmailRow key={email.id} email={email} />
            ))}
            {replies.map((item) => (
              <ReplyRow key={item.id} item={item} email={emails.find((e) => e.sourceId === item.id)} />
            ))}
            {pages.map((item) => (
              <PageRow key={item.id} item={item} />
            ))}
            {items.map((item) => (
              <InboxRow key={item.id} item={item} />
            ))}
            {next && (
              <li className="inbox-more">
                <button className="routine-secondary" disabled={loadingMore} onClick={onLoadMore}>
                  {loadingMore
                    ? "Loading…"
                    : `Show more (${inboxTotal - failures.length - replies.length - pages.length - items.length} more)`}
                </button>
              </li>
            )}
          </ul>
        )}
      </div>
    </div>
  );
}

/** Steps paused on a person (an approval, or answers to fill in), in any
 * workflow, oldest first. */
export function useApprovals(): OpenWait[] {
  const list = useWaits((s) => s.list);
  return useMemo(() => list.filter((w) => w.wait.kind === "approval" || w.wait.kind === "form"), [list]);
}

function InboxReceipts() {
  const receipts = useWaits((s) => s.receipts);
  return (
    <DecisionReceiptsView
      receipts={receipts}
      onViewRun={(runId) => void openRun(runId)}
      onDismiss={(id) => useWaits.getState().dismissReceipt(id)}
    />
  );
}

/** A paused **Approve** step: answer it here, or open its run to see what
 * led up to it. */
function ApprovalRow({ w }: { w: OpenWait }) {
  const busy = useWaits((s) => !!s.busy[waitId(w)]);
  const workflow = useWorkflows((s) => s.list.find((x) => x.id === w.workflowId)?.name);
  return (
    <ApprovalRowView
      w={w}
      workflow={workflow}
      busy={busy}
      onOpenRun={() => void openRun(w.runId)}
      onAnswer={(choice) => void answerInInbox(w, choice, workflow)}
    />
  );
}

/** Answers a wait from Inbox and keeps a receipt with a link to its run (#263). */
async function answerInInbox(w: OpenWait, choice: string, workflow?: string) {
  if (await useWaits.getState().answer(w, choice)) {
    useWaits.getState().addReceipt({ runId: w.runId, workflow, decision: decisionWord(choice, w.wait.options) });
  }
}

/** Decisions just made here: what was recorded, and **View run** for the
 * exact run. Recording a decision isn't the run's outcome (#263). */
export function DecisionReceiptsView({
  receipts,
  onViewRun,
  onDismiss,
}: {
  receipts: DecisionReceipt[];
  onViewRun: (runId: string) => void;
  onDismiss: (id: string) => void;
}) {
  if (!receipts.length) return null;
  return (
    <div className="flex flex-col gap-1.5 px-4 pt-3" role="status" aria-label="Decisions you just made">
      {receipts.map((r) => (
        <div key={r.id} className="flex items-center gap-2 rounded-lg border border-line bg-surface px-3 py-2 text-[12px]" data-decision-receipt>
          <Check size={13} className="shrink-0 text-[var(--ok)]" />
          <span className="min-w-0 flex-1">
            <span className="font-medium">{r.decision}</span>
            {r.workflow && <span className="text-muted"> · {r.workflow}</span>}
            <span className="text-muted"> — your decision was recorded. The run's own outcome shows in the run.</span>
          </span>
          <button type="button" className="inbox-run" onClick={() => onViewRun(r.runId)} data-view-run={r.runId}>
            <ExternalLink size={11} /> View run
          </button>
          <button type="button" className="grid size-6 place-items-center rounded text-subtle hover:bg-hover" title="Dismiss" aria-label="Dismiss" onClick={() => onDismiss(r.id)}>
            <X size={12} />
          </button>
        </div>
      ))}
    </div>
  );
}

export function ApprovalRowView({
  w,
  workflow,
  busy,
  onOpenRun,
  onAnswer,
}: {
  w: OpenWait;
  workflow?: string;
  busy: boolean;
  onOpenRun: () => void;
  onAnswer: (choice: string) => void;
}) {
  const destination = isNotionDestinationWait(w);
  const primary = primaryWaitOption(w.wait.options);
  const open = (
    <button className="inbox-run" onClick={onOpenRun} title="Open the run in Preview">
      <ExternalLink size={11} /> Open run
    </button>
  );
  return (
    <li className="inbox-row label-proposal" data-kind="approval">
      <div className="inbox-row-meta">
        <span className="font-medium text-text">{workflow ?? "Workflow"}</span>
        <span>·</span>
        <span>{destination ? "Choose destination" : "Waiting for your approval"}</span>
        <span className="flex-1" />
        <span title={new Date(w.wait.since).toLocaleString()}>paused {relativeTime(w.wait.since)}</span>
      </div>
      <div className="label-proposal-ask">
        <UserCheck size={13} className="mt-0.5 shrink-0 text-subtle" />
        <span className="min-w-0 whitespace-pre-wrap break-words">{w.wait.message}</span>
      </div>
      {destination ? (
        <NotionDestinationChoicesView w={w} busy={busy} onAnswer={onAnswer}>{open}</NotionDestinationChoicesView>
      ) : (
        <div className="label-proposal-actions flex-wrap">
          {open}
          {w.wait.deadline && (
            <span className="text-subtle" title={new Date(w.wait.deadline).toLocaleString()}>
              until {whenText(w.wait.deadline)}
            </span>
          )}
          <span className="flex-1" />
          {/* Choices keep their configured order; an Approve choice goes last,
              at the right edge, wherever it was listed (#272). */}
          {(primary ? [...w.wait.options.filter((o) => o !== primary), primary] : w.wait.options)
            .map((o) => {
              const isPrimary = o === primary;
              return (
                <button
                  key={o}
                  className={isPrimary ? "label-approve" : primary ? "routine-quiet" : "label-choice"}
                  disabled={busy}
                  onClick={() => onAnswer(o)}
                  data-choice={o}
                  data-primary={isPrimary || undefined}
                >
                  {isPrimary && <Check size={12} />} {busy && isPrimary ? "Working…" : waitOptionLabel(w, o)}
                </button>
              );
            })}
        </div>
      )}
    </li>
  );
}

/** A paused **Wait for answers** step: fill in its fields here. */
function AnswersRow({ w }: { w: OpenWait }) {
  const workflow = useWorkflows((s) => s.list.find((x) => x.id === w.workflowId)?.name);
  return (
    <li className="inbox-row label-proposal" data-kind="form">
      <div className="inbox-row-meta">
        <span className="font-medium text-text">{workflow ?? "Workflow"}</span>
        <span>·</span>
        <span>{w.wait.miniApp ? `Ask with ${w.wait.miniApp.name}` : "Waiting for your answers"}</span>
        <span className="flex-1" />
        <span title={new Date(w.wait.since).toLocaleString()}>paused {relativeTime(w.wait.since)}</span>
      </div>
      <div className="label-proposal-ask">
        <ClipboardPen size={13} className="mt-0.5 shrink-0 text-subtle" />
        <span className="min-w-0 whitespace-pre-wrap">{w.wait.message}</span>
      </div>
      <div className="max-w-[420px] pl-[21px]">
        <AnswerFields w={w} idPrefix="inbox" />
      </div>
      <div className="label-proposal-actions">
        <button className="inbox-run" onClick={() => void openRun(w.runId)} title="Open the run in Preview">
          <ExternalLink size={11} /> Open run
        </button>
        {w.wait.deadline && (
          <span className="text-subtle" title={new Date(w.wait.deadline).toLocaleString()}>
            until {whenText(w.wait.deadline)}
          </span>
        )}
      </div>
    </li>
  );
}

function InboxRow({ item }: { item: InboxLabel }) {
  const deciding = useInbox((s) => !!s.deciding[item.id]);
  const { decide } = useInbox.getState();
  return (
    <li className="inbox-row label-proposal" data-state={item.state}>
      <div className="inbox-row-meta">
        <span className="font-medium text-text">{item.routine}</span>
        <span>·</span>
        <span>{item.repository}</span>
        <span className="flex-1" />
        <span title={new Date(item.createdAt).toLocaleString()}>suggested {relativeTime(item.createdAt)}</span>
      </div>
      <div className="label-proposal-ask">
        <Tag size={13} className="mt-0.5 shrink-0 text-subtle" />
        <span className="min-w-0">
          Add <code className="label-chip">{item.label}</code> to{" "}
          <a href={item.url} target="_blank" rel="noreferrer" title={item.url}>
            #{item.number} {item.title}
          </a>
          ? <span className="text-muted">{item.reason}</span>
        </span>
      </div>
      <div className="label-proposal-actions">
        <button className="inbox-run" onClick={() => void openRun(item.runId)} title="Open the run that suggested it">
          <ExternalLink size={11} /> Open run
        </button>
        <span className="text-subtle" title={new Date(item.expiresAt).toLocaleString()}>
          until {whenText(item.expiresAt)}
        </span>
        <span className="flex-1" />
        <button className="routine-quiet" disabled={deciding} onClick={() => void decide(item, false)}>
          Skip
        </button>
        <button className="label-approve" disabled={deciding} onClick={() => void decide(item, true)}>
          <Check size={12} /> {deciding ? "Working…" : "Approve"}
        </button>
      </div>
    </li>
  );
}

/** A conversation a routine marked as possibly needing a reply: who asks,
 * what, and the passage that shows it, linked to the message in Outlook
 * (or the thread in Gmail).
 * **Reviewed** records the question shown; a later one reopens it.
 * **Draft reply** opens the item's local draft below it. */
function ReplyRow({ item, email }: { item: ReplyItem; email?: OutboxEmail }) {
  const deciding = useInbox((s) => !!s.deciding[item.id]);
  const drafting = useInbox((s) => s.drafting === item.id);
  const { review, openDraft } = useInbox.getState();
  const received = Date.parse(item.received);
  const from = item.fromName || item.fromAddress;
  return (
    <li className="inbox-row label-proposal inbox-reply">
      <div className="inbox-row-meta">
        <span className="font-medium text-text">{item.routine}</span>
        <span>·</span>
        <span title={item.fromAddress}>{from}</span>
        {item.reopened > 0 && <span className="inbox-reply-new">New question</span>}
        {item.draftSavedAt != null && !drafting && !item.emailState && <span className="inbox-reply-drafted">Draft saved</span>}
        {item.emailState && <EmailBadge state={item.emailState} />}
        <span className="flex-1" />
        {!Number.isNaN(received) && (
          <span title={new Date(received).toLocaleString()}>received {relativeTime(received)}</span>
        )}
      </div>
      <div className="label-proposal-ask">
        <Mail size={13} className="mt-0.5 shrink-0 text-subtle" />
        <span className="min-w-0">
          <span className="text-muted">Possible reply needed:</span> {item.question}{" "}
          {item.link ? (
            <a href={item.link} target="_blank" rel="noreferrer" title={`Open in ${mailService(item.link)}`}>
              {item.subject || "(no subject)"}
            </a>
          ) : (
            <span>{item.subject || "(no subject)"}</span>
          )}
          <q className="inbox-reply-quote">{item.quote}</q>
        </span>
      </div>
      <div className="label-proposal-actions">
        <button className="inbox-run" onClick={() => void openRun(item.runId)} title="Open the run that marked it">
          <ExternalLink size={11} /> Open run
        </button>
        <span className="flex-1" />
        <button
          className="routine-secondary"
          aria-expanded={drafting}
          onClick={() => openDraft(item.id)}
          title="Write a reply here, saved on this computer. Nothing is sent."
        >
          <PenLine size={12} /> {item.draftSavedAt != null ? "Edit draft" : "Draft reply"}
        </button>
        <button
          className="label-approve"
          disabled={deciding}
          onClick={() => void review(item)}
          title="You've handled this question. A later one in the conversation brings it back."
        >
          <Check size={12} /> {deciding ? "Working…" : "Reviewed"}
        </button>
      </div>
      {drafting ? <ReplyDraft item={item} /> : email && <EmailCard email={email} />}
    </li>
  );
}

const BADGE: Record<string, string> = {
  proposed: "Waiting for approval",
  queued: "Sending",
  sending: "Sending",
  accepted: "Reply sent",
  failed: "Reply not sent",
  uncertain: "Check Sent Items",
};

/** Where a reply item's email stands, on its row. */
function EmailBadge({ state }: { state: string }) {
  const word = BADGE[state];
  if (!word) return null;
  return (
    <span className="inbox-email-badge" data-state={state}>
      {word}
    </span>
  );
}

/** An email whose review item isn't listed (reviewed, or its routine
 * unpublished) but that still needs the person: a proposal, a failed or
 * uncertain send. */
function EmailRow({ email }: { email: OutboxEmail }) {
  const to = email.recipients.map((r) => r.name || r.address).join(", ");
  return (
    <li className="inbox-row label-proposal inbox-reply">
      <div className="inbox-row-meta">
        <span className="font-medium text-text">
          {email.source === FROM_MINI_APP ? `Email to ${to}` : `Reply to ${to}`}
        </span>
        <span>·</span>
        <span>Outlook {email.account}</span>
        <span className="flex-1" />
        <span title={new Date(email.updatedAt).toLocaleString()}>{relativeTime(email.updatedAt)}</span>
      </div>
      <EmailCard email={email} />
      {email.runId && (
        <div className="label-proposal-actions">
          <button className="inbox-run" onClick={() => void openRun(email.runId!)} title="Open the run that marked the question">
            <ExternalLink size={11} /> Open run
          </button>
        </div>
      )}
    </li>
  );
}

/** A property value, as a flag shows it. */
function valueText(v: JsonValue): string {
  if (v == null || v === "") return "(empty)";
  if (Array.isArray(v)) return v.map((x) => (typeof x === "string" ? x : JSON.stringify(x))).join(", ") || "(empty)";
  if (typeof v === "boolean") return v ? "Yes" : "No";
  return typeof v === "string" ? v : JSON.stringify(v);
}

/** A Notion page a routine's **Flag when…** rules raised: the page, linked
 * to Notion, and each rule that raised it with the old and new values.
 * **Reviewed** records the page's last edit; a later change that matches a
 * rule again brings it back. */
function PageRow({ item }: { item: PageItem }) {
  const deciding = useInbox((s) => !!s.deciding[item.id]);
  const { reviewPage } = useInbox.getState();
  const raised = Date.parse(item.raisedAt);
  const title = item.title.trim() || "(untitled)";
  return (
    <li className="inbox-row label-proposal inbox-page" data-page={item.pageId}>
      <div className="inbox-row-meta">
        <span className="font-medium text-text">{item.routine}</span>
        <span>·</span>
        <span>{item.database}</span>
        {item.reopened > 0 && <span className="inbox-reply-new">Changed again</span>}
        <span className="flex-1" />
        {!Number.isNaN(raised) && <span title={new Date(raised).toLocaleString()}>flagged {relativeTime(raised)}</span>}
      </div>
      <div className="label-proposal-ask">
        <Flag size={13} className="mt-0.5 shrink-0 text-subtle" />
        <span className="min-w-0">
          <span className="text-muted">Needs a look:</span>{" "}
          {item.url ? (
            <a href={item.url} target="_blank" rel="noreferrer" title="Open in Notion">
              {title}
            </a>
          ) : (
            <span>{title}</span>
          )}
          <ul className="inbox-page-raises">
            {item.raised.map((r, i) => (
              <li key={i}>
                <span className="inbox-page-rule">{r.text.charAt(0).toUpperCase() + r.text.slice(1)}</span>
                {r.rule !== "new" &&
                  (r.old == null ? (
                    <>
                      {": "}
                      <b>{valueText(r.new)}</b>
                    </>
                  ) : (
                    <>
                      {": "}
                      <s className="text-muted">{valueText(r.old)}</s> → <b>{valueText(r.new)}</b>
                    </>
                  ))}
              </li>
            ))}
          </ul>
        </span>
      </div>
      <div className="label-proposal-actions">
        <button className="inbox-run" onClick={() => void openRun(item.runId)} title="Open the run that flagged it">
          <ExternalLink size={11} /> Open run
        </button>
        <span className="flex-1" />
        <button
          className="label-approve"
          disabled={deciding}
          onClick={() => void reviewPage(item)}
          title="You've looked at this page. A later change that matches a rule again brings it back."
        >
          <Check size={12} /> {deciding ? "Working…" : "Reviewed"}
        </button>
      </div>
    </li>
  );
}

/** What a failure's reason asks of the person, in a sentence. */
function failureText(group: FailureGroup, kind?: ConnectionKind) {
  const name = group.connection ?? "a deleted connection";
  switch (group.reason) {
    case "reauthorize":
      if (kind === "notion")
        return {
          ask: `Check “${name}” in Notion.`,
          why: "Notion refused its token, or the database is no longer shared with the integration.",
        };
      if (kind === "microsoft") return { ask: `Reconnect “${name}”.`, why: "Microsoft refused the sign-in." };
      if (kind === "google") return { ask: `Reconnect “${name}”.`, why: "Google refused the sign-in." };
      return { ask: `Set a new token for “${name}”.`, why: "GitHub refused it, or it has no value saved." };
    default:
      return { ask: `Check “${name}”.`, why: group.reason };
  }
}

/** One routine failing on one connection: when it started, how often, and
 * the way to fix it. It closes by itself once a run uses the connection
 * successfully. */
function FailureRow({ group }: { group: FailureGroup }) {
  const kind = useConnections((s) => s.list.find((c) => c.id === group.connectionId)?.kind);
  useEffect(() => {
    if (!useConnections.getState().loaded) void useConnections.getState().load();
  }, []);
  const { ask, why } = failureText(group, kind);
  const times = group.occurrences === 1 ? "1 failed run" : `${group.occurrences} failed runs`;
  return (
    <li className="inbox-row label-proposal inbox-failure">
      <div className="inbox-row-meta">
        <span className="font-medium text-text">{group.routine}</span>
        <span>·</span>
        <span className="inbox-failure-count">{times}</span>
        <span className="flex-1" />
        <span title={`${new Date(group.firstAt).toLocaleString()} – ${new Date(group.latestAt).toLocaleString()}`}>
          {group.occurrences === 1
            ? `failed ${relativeTime(group.latestAt)}`
            : `since ${relativeTime(group.firstAt)}, latest ${relativeTime(group.latestAt)}`}
        </span>
      </div>
      <div className="label-proposal-ask">
        <KeyRound size={13} className="mt-0.5 shrink-0 text-danger" />
        <span className="min-w-0">
          {ask} <span className="text-muted">{why} It clears once a run gets through.</span>
        </span>
      </div>
      <div className="label-proposal-actions">
        <button className="inbox-run" onClick={() => void openRun(group.latestRun)} title="Open the latest failed run">
          <ExternalLink size={11} /> Open latest run
        </button>
        <span className="flex-1" />
        <button className="label-approve" onClick={() => useAi.getState().openSettings("connections")}>
          <KeyRound size={12} /> Fix in Settings
        </button>
      </div>
    </li>
  );
}
