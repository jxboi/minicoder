// `pnpm dev:ui` has no Rust engine. This stand-in walks the graph in
// topological order with small delays so the live run UI can be developed
// and screenshotted in a plain browser. Templates support plain
// `{{ path.to.value }}` lookups only; real runs use the Rust engine.
import type { JsonValue, RunEvent, Workflow } from "./types";

type Ports = Record<string, JsonValue>;
const cancelled = new Set<string>();
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function lookup(scope: JsonValue, path: string): JsonValue {
  let v: JsonValue | undefined = scope;
  for (const part of path.split(".")) {
    v = v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, JsonValue>)[part] : undefined;
  }
  if (v === undefined) throw new Error(`template: \`${path}\` is undefined`);
  return v;
}

function evalTemplate(t: string, scope: JsonValue): JsonValue {
  const single = /^\s*\{\{\s*([\w.]+)\s*\}\}\s*$/.exec(t);
  if (single) return lookup(scope, single[1]);
  const text = t.replace(/\{\{\s*([\w.]+)\s*\}\}/g, (_, p) => {
    const v = lookup(scope, p);
    return typeof v === "string" ? v : JSON.stringify(v);
  });
  try {
    return /^\s*[[{]/.test(text) ? JSON.parse(text) : text;
  } catch {
    return text;
  }
}

async function execute(kind: string, config: Record<string, JsonValue>, input: JsonValue, scope: Ports): Promise<Ports> {
  const s = { ...scope, input };
  switch (kind) {
    case "trigger.manual": {
      const out: Ports = {};
      for (const f of (config.fields as { name: string; value?: string }[]) ?? []) if (f.name) out[f.name] = f.value ?? "";
      return { out };
    }
    case "data.http": {
      const res = await fetch(String(evalTemplate(String(config.url), s)), { method: String(config.method ?? "GET") });
      const text = await res.text();
      let body: JsonValue = text;
      try {
        body = JSON.parse(text);
      } catch {
        /* not JSON */
      }
      if (!res.ok && config.failOnError !== false) throw new Error(`HTTP ${res.status}`);
      return { out: { status: res.status, ok: res.ok, body } };
    }
    case "data.transform":
      return { out: evalTemplate(String(config.template), s) };
    case "logic.delay":
      await sleep(Number(config.seconds ?? 1) * 1000);
      return { out: input };
    case "output.display":
      return { display: { title: config.title ?? "Result", format: "auto", value: input } };
    default:
      return { out: input };
  }
}

export async function simulateRun(wf: Workflow, _input: JsonValue, emit: (e: RunEvent) => void): Promise<string> {
  const runId = crypto.randomUUID();
  const t0 = performance.now();
  queueMicrotask(async () => {
    emit({ type: "runStarted", runId, workflowId: wf.id, nodes: wf.nodes.map((n) => n.id) });
    const done = new Map<string, Ports>();
    const failed = new Set<string>();
    const remaining = new Set(wf.nodes.map((n) => n.id));
    let error: string | undefined;
    while (remaining.size && !cancelled.has(runId)) {
      const ready = wf.nodes.filter(
        (n) => remaining.has(n.id) && wf.edges.every((e) => e.target !== n.id || !remaining.has(e.source)),
      );
      if (!ready.length) break;
      await Promise.all(
        ready.map(async (n) => {
          remaining.delete(n.id);
          const incoming = wf.edges.filter((e) => e.target === n.id);
          if (incoming.some((e) => failed.has(e.source))) {
            failed.add(n.id);
            emit({ type: "nodeFinished", node: n.id, status: "skipped", durationMs: 0, reason: "an earlier step failed" });
            return;
          }
          const inputs: Ports = {};
          for (const e of incoming) {
            const v = done.get(e.source)?.[e.sourcePort];
            if (v !== undefined) inputs[e.targetPort] = v;
          }
          const start = performance.now();
          emit({ type: "nodeStarted", node: n.id, inputs });
          const scope: Ports = { nodes: Object.fromEntries([...done].map(([id, output]) => [id, { output }])) };
          try {
            await sleep(350 + Math.random() * 300);
            const outputs = await execute(n.kind, n.config as Record<string, JsonValue>, inputs.in ?? null, scope);
            done.set(n.id, outputs);
            emit({ type: "nodeOutput", node: n.id, outputs });
            emit({ type: "nodeFinished", node: n.id, status: "done", durationMs: Math.round(performance.now() - start) });
          } catch (e) {
            failed.add(n.id);
            error ??= `${n.label ?? n.kind}: ${(e as Error).message}`;
            emit({ type: "nodeError", node: n.id, message: (e as Error).message, attempt: 1, willRetry: false });
            emit({ type: "nodeFinished", node: n.id, status: "failed", durationMs: Math.round(performance.now() - start) });
          }
        }),
      );
    }
    const status = cancelled.has(runId) ? "cancelled" : error ? "failed" : "succeeded";
    emit({ type: "runFinished", runId, status, durationMs: Math.round(performance.now() - t0), error });
  });
  return runId;
}

export async function cancelSimulatedRun(runId: string): Promise<boolean> {
  cancelled.add(runId);
  return true;
}
