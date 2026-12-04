import { useEffect } from "react";
import { Check, ExternalLink, Inbox as InboxIcon, PartyPopper, Tag } from "lucide-react";
import { relativeTime } from "../preview/History";
import { openRun } from "../store/preview";
import { useInbox } from "../store/inbox";
import { useApp } from "../store/app";
import { whenText } from "../store/triggers";
import type { InboxLabel } from "../lib/types";

/** How often Inbox refreshes: often while it's open, now and then for the
 * sidebar's count. The runner is another process and pushes nothing. */
const OPEN_POLL_MS = 4_000;
const BADGE_POLL_MS = 15_000;

/** Keeps the Inbox list (and so the sidebar's count) fresh: on opening it,
 * while it's open, and when the window comes back. */
export function useInboxPoll() {
  const open = useApp((s) => s.inbox);
  useEffect(() => {
    const refresh = () => void useInbox.getState().refresh();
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

/** Inbox: the label suggestions every routine is waiting on, to approve or
 * skip from one screen. Each decision still belongs to the run that
 * proposed it, which is a click away. */
export function Inbox() {
  const { items, total, next, loaded, loadingMore } = useInbox();
  return (
    <div className="inbox flex min-w-0 flex-1 flex-col">
      <header data-tauri-drag-region className="inbox-head">
        <InboxIcon size={15} className="text-subtle" />
        <h1>Inbox</h1>
        {total > 0 && (
          <span className="text-muted">
            {total} suggestion{total === 1 ? "" : "s"} to decide
          </span>
        )}
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {!loaded ? (
          <p className="inbox-empty text-muted">Loading…</p>
        ) : items.length === 0 ? (
          <div className="inbox-empty">
            <PartyPopper size={22} className="text-subtle" />
            <p className="font-medium">You're all caught up.</p>
            <p className="text-muted">Labels your routines suggest show up here until you approve or skip them.</p>
          </div>
        ) : (
          <ul className="inbox-list" aria-label="Suggestions to decide">
            {items.map((item) => (
              <InboxRow key={item.id} item={item} />
            ))}
            {next && (
              <li className="inbox-more">
                <button className="routine-secondary" disabled={loadingMore} onClick={() => void useInbox.getState().loadMore()}>
                  {loadingMore ? "Loading…" : `Show more (${total - items.length} more)`}
                </button>
              </li>
            )}
          </ul>
        )}
      </div>
    </div>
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
