// The browser dev build's stand-in for `flow_nodes::Waits`: paused nodes
// open a wait here and resume when it's answered from Preview, or at its
// deadline. (The desktop app keeps waits in Rust and survives restarts;
// this lives only as long as the page.)
import type { Answer, OpenWait, Wait } from "./types";

interface Open {
  wait: OpenWait;
  resolve: (answer: Answer | null) => void;
  timer?: ReturnType<typeof setTimeout>;
}

const open = new Map<string, Open>();
const listeners = new Set<() => void>();
const keyOf = (runId: string, key: string) => `${runId}\n${key}`;

export function changed() {
  listeners.forEach((l) => l());
}

export function onChange(l: () => void): () => void {
  listeners.add(l);
  return () => void listeners.delete(l);
}

/** Opens `wait` and resolves with its answer, or null at its deadline. */
export function waitFor(runId: string, workflowId: string, wait: Wait): Promise<Answer | null> {
  return new Promise((resolve) => {
    const k = keyOf(runId, wait.key);
    const close = (answer: Answer | null) => {
      const o = open.get(k);
      if (o?.timer) clearTimeout(o.timer);
      open.delete(k);
      resolve(answer);
      changed();
    };
    const entry: Open = {
      wait: {
        runId,
        workflowId,
        wait,
        ...(wait.kind === "webhook" ? { url: `http://127.0.0.1:8787/wait/${wait.correlation ?? ""}` } : {}),
      },
      resolve: close,
    };
    if (wait.deadline != null) entry.timer = setTimeout(() => close(null), Math.max(0, wait.deadline - Date.now()));
    open.set(k, entry);
    changed();
  });
}

export function list(): OpenWait[] {
  return [...open.values()].map((o) => o.wait).sort((a, b) => a.wait.since - b.wait.since);
}

export function answer(runId: string, key: string, choice: string, comment?: string) {
  const o = open.get(keyOf(runId, key));
  if (!o) throw new Error("nothing is waiting for that in this run (it may have been answered already)");
  if (o.wait.wait.kind === "approval" && !o.wait.wait.options.includes(choice)) {
    throw new Error(`“${choice}” isn't one of the options`);
  }
  o.resolve({ choice, comment: comment?.trim() || undefined, via: "preview", data: null });
}

/** Simulates a request arriving at `/wait/<correlation>` (dev console). */
export function deliver(correlation: string, body: unknown) {
  const o = [...open.values()].find((o) => o.wait.wait.correlation === correlation);
  if (!o) throw new Error("no run is waiting for this key");
  o.resolve({ via: "webhook", data: { method: "POST", path: `/wait/${correlation}`, headers: {}, query: {}, body: body as never } });
}

/** Drops a cancelled run's waits. */
export function dropRun(runId: string) {
  for (const o of [...open.values()]) if (o.wait.runId === runId) o.resolve(null);
}
