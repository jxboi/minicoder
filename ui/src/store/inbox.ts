import { create } from "zustand";
import { api } from "../lib/ipc";
import { errorMessage } from "../lib/errors";
import type { FailureGroup, InboxLabel, LabelProposal, OutboxEmail, PageItem, ReplyItem } from "../lib/types";
import { useRoutines } from "./routines";
import { toast } from "./toast";

/** Inbox (docs/ROUTINE-INBOX-PLAN.md, Phase 1): every routine's pending
 * label suggestions in one place. The runner is another process and
 * pushes nothing, so the list is polled: often while Inbox is open, now
 * and then for the sidebar's count. */
interface InboxState {
  /** Failures that need a person (Phase 2): one per routine and connection. */
  failures: FailureGroup[];
  /** Conversations that may need a reply (Phase 3b of
   * docs/EMAIL-CONNECTOR-PLAN.md): one per routine and conversation. */
  replies: ReplyItem[];
  /** Notion pages a rule flagged (Phase 3 of docs/NOTION-CONNECTOR-PLAN.md):
   * one per routine and page. */
  pages: PageItem[];
  /** Email in the outbox (Phase 5 of docs/EMAIL-CONNECTOR-PLAN.md): replies
   * waiting for approval, failed or uncertain sends, and those on their
   * way. */
  emails: OutboxEmail[];
  items: InboxLabel[];
  /** Waiting across every page, failures included: the sidebar's count. */
  total: number;
  /** Where the next page starts, if there may be one. */
  next?: string;
  loaded: boolean;
  error: string | null;
  retrying: boolean;
  loadingMore: boolean;
  /** The suggestion being decided, by id. */
  deciding: Record<string, boolean | undefined>;
  /** The reply item whose draft is open (Phase 4), if any. */
  drafting: string | null;

  /** Reloads from the first page, keeping as many rows as are shown. */
  refresh: () => Promise<void>;
  retry: () => Promise<void>;
  loadMore: () => Promise<void>;
  /** Approves or skips one suggestion; see {@link decideLabel}. */
  decide: (item: InboxLabel, approve: boolean) => Promise<void>;
  /** Marks a possible reply reviewed, for the question shown. */
  review: (item: ReplyItem) => Promise<void>;
  /** Marks a flagged Notion page reviewed, for the raise shown. */
  reviewPage: (item: PageItem) => Promise<void>;
  /** Opens (or closes) **Draft reply** on an item. Closing keeps it. */
  openDraft: (id: string) => void;
  closeDraft: () => void;
  /** Puts an email that changed (approved, rejected, sent) into the list. */
  putEmail: (email: OutboxEmail) => void;
}

export const INBOX_PAGE = 25;

/** States a decision of this kind can leave a suggestion in. Anything else
 * means it was settled before this click (in Live, another window, or by
 * expiry) and the click changed nothing. */
const AFTER: Record<"approve" | "skip", string[]> = {
  approve: ["approved", "applying", "applied", "already", "closed", "gone", "failed"],
  skip: ["skipped"],
};

const SETTLED_WORD: Record<string, string> = {
  applied: "the label was added",
  already: "the issue already had the label",
  skipped: "it was skipped",
  expired: "it expired",
  superseded: "a newer digest replaced it",
  closed: "the issue was closed",
  gone: "the issue is gone",
};

/** Approves or skips a suggestion through the one decision service that
 * Live and Inbox share, and says what happened: the outcome, or that it
 * was already settled, so a stale row never acts twice. */
export async function decideLabel(p: Pick<LabelProposal, "id">, approve: boolean): Promise<LabelProposal | null> {
  try {
    const after = await api.decideLabel(p.id, approve);
    if (!AFTER[approve ? "approve" : "skip"].includes(after.state)) {
      toast(`Already decided: ${SETTLED_WORD[after.state] ?? after.state}. Nothing changed.`);
    } else if (after.outcome) {
      toast(after.outcome.replaceAll("`", ""));
    }
    return after;
  } catch (e) {
    toast(String(e), 7000);
    return null;
  }
}

let refreshSeq = 0;

export const useInbox = create<InboxState>()((set, get) => ({
  failures: [],
  replies: [],
  pages: [],
  emails: [],
  items: [],
  total: 0,
  loaded: false,
  error: null,
  retrying: false,
  loadingMore: false,
  deciding: {},
  drafting: null,

  refresh: async () => {
    const seq = ++refreshSeq;
    try {
      const page = await api.inbox(undefined, Math.max(INBOX_PAGE, get().items.length));
      if (seq !== refreshSeq) return;
      set({
        failures: page.failures,
        replies: page.replies,
        pages: page.pages,
        emails: page.emails,
        items: page.items,
        total: page.total,
        next: page.next,
        loaded: true,
        error: null,
        retrying: false,
      });
    } catch (e) {
      if (seq !== refreshSeq) return;
      // Preserve loaded/items so background polling recovers smoothly (#183).
      set({
        error: errorMessage(e, "Couldn't load Inbox."),
        retrying: false,
      });
    }
  },

  retry: async () => {
    if (get().retrying) return;
    set({ retrying: true });
    await get().refresh();
  },

  loadMore: async () => {
    const { next, loadingMore } = get();
    if (!next || loadingMore) return;
    set({ loadingMore: true });
    try {
      const page = await api.inbox(next, INBOX_PAGE);
      set((s) => {
        const seen = new Set(s.items.map((i) => i.id));
        return {
          items: [...s.items, ...page.items.filter((i) => !seen.has(i.id))],
          total: page.total,
          next: page.next,
        };
      });
    } catch (e) {
      toast(String(e), 7000);
    } finally {
      set({ loadingMore: false });
    }
  },

  decide: async (item, approve) => {
    if (get().deciding[item.id]) return;
    set((s) => ({ deciding: { ...s.deciding, [item.id]: true } }));
    const after = await decideLabel(item, approve);
    if (after && after.state !== "pending") {
      // Settled (or settling): it leaves the list now, not at the next poll.
      set((s) => ({ items: s.items.filter((i) => i.id !== item.id), total: Math.max(0, s.total - 1) }));
    }
    set((s) => ({ deciding: { ...s.deciding, [item.id]: undefined } }));
    await get().refresh();
    // Live shows the same suggestion: bring it up to date.
    if (useRoutines.getState().labels[item.workflowId]) void useRoutines.getState().load(item.workflowId, true);
  },

  review: async (item) => {
    if (get().deciding[item.id]) return;
    set((s) => ({ deciding: { ...s.deciding, [item.id]: true } }));
    try {
      const done = await api.reviewReply(item.id, item.messageId);
      if (done.outcome === "newer") {
        toast("A newer question arrived in this conversation. Read it, then mark it reviewed.", 7000);
        set((s) => ({ replies: s.replies.map((r) => (r.id === item.id ? done.item : r)) }));
      } else {
        if (done.outcome === "already") toast("Already reviewed. Nothing changed.");
        set((s) => ({ replies: s.replies.filter((r) => r.id !== item.id), total: Math.max(0, s.total - 1) }));
      }
    } catch (e) {
      toast(String(e), 7000);
    }
    set((s) => ({ deciding: { ...s.deciding, [item.id]: undefined } }));
    await get().refresh();
  },

  reviewPage: async (item) => {
    if (get().deciding[item.id]) return;
    set((s) => ({ deciding: { ...s.deciding, [item.id]: true } }));
    try {
      const done = await api.reviewPage(item.id, item.raisedAt);
      if (done.outcome === "newer") {
        toast("This page changed again since you looked. Check it, then mark it reviewed.", 7000);
        set((s) => ({ pages: s.pages.map((p) => (p.id === item.id ? done.item : p)) }));
      } else {
        if (done.outcome === "already") toast("Already reviewed. Nothing changed.");
        set((s) => ({ pages: s.pages.filter((p) => p.id !== item.id), total: Math.max(0, s.total - 1) }));
      }
    } catch (e) {
      toast(String(e), 7000);
    }
    set((s) => ({ deciding: { ...s.deciding, [item.id]: undefined } }));
    await get().refresh();
  },

  openDraft: (id) => set((s) => ({ drafting: s.drafting === id ? null : id })),
  closeDraft: () => set({ drafting: null }),
  putEmail: (email) =>
    set((s) => {
      const listed = ["proposed", "queued", "sending", "failed", "uncertain"].includes(email.state);
      const rest = s.emails.filter((e) => e.id !== email.id);
      // Keep the replies' badges in step without waiting for a poll.
      const replies = s.replies.map((r) => (r.id === email.sourceId ? { ...r, emailState: email.state } : r));
      return { emails: listed ? [email, ...rest] : rest, replies };
    }),
}));
