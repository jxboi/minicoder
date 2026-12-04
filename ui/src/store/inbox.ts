import { create } from "zustand";
import { api } from "../lib/ipc";
import type { AlertTarget, FailureGroup, InboxLabel, LabelProposal } from "../lib/types";
import { useApp } from "./app";
import { openRun } from "./preview";
import { useRoutines } from "./routines";
import { toast } from "./toast";

/** Inbox (docs/ROUTINE-INBOX-PLAN.md, Phase 1): every routine's pending
 * label suggestions in one place. The runner is another process and
 * pushes nothing, so the list is polled: often while Inbox is open, now
 * and then for the sidebar's count. */
interface InboxState {
  /** Failures that need a person (Phase 2): one per routine and connection. */
  failures: FailureGroup[];
  items: InboxLabel[];
  /** Waiting across every page, failures included: the sidebar's count. */
  total: number;
  /** Where the next page starts, if there may be one. */
  next?: string;
  loaded: boolean;
  loadingMore: boolean;
  /** The item a notification click opened, shown highlighted. */
  highlight: string | null;
  /** The suggestion being decided, by id. */
  deciding: Record<string, boolean | undefined>;

  /** Reloads from the first page, keeping as many rows as are shown. */
  refresh: () => Promise<void>;
  loadMore: () => Promise<void>;
  /** Approves or skips one suggestion; see {@link decideLabel}. */
  decide: (item: InboxLabel, approve: boolean) => Promise<void>;
  /** Goes where a notification click points: its Inbox row while it
   * waits, else the run it came from. */
  open: (target: AlertTarget) => Promise<void>;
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

export const useInbox = create<InboxState>()((set, get) => ({
  failures: [],
  items: [],
  total: 0,
  loaded: false,
  loadingMore: false,
  highlight: null,
  deciding: {},

  refresh: async () => {
    try {
      const page = await api.inbox(undefined, Math.max(INBOX_PAGE, get().items.length));
      set({ failures: page.failures, items: page.items, total: page.total, next: page.next, loaded: true });
    } catch {
      // The server going away: the next poll tries again.
    }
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

  open: async (target) => {
    if (target.to === "run") {
      set({ highlight: null });
      await openRun(target.runId);
      return;
    }
    set({ highlight: target.id });
    setTimeout(() => useInbox.getState().highlight === target.id && useInbox.setState({ highlight: null }), 8000);
    useApp.getState().setInbox(true);
    await get().refresh();
    const there = get().failures.some((f) => f.id === target.id) || get().items.some((i) => i.id === target.id);
    if (!there) toast("That item was settled already.");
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
}));
