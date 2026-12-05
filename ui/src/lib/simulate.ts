// `pnpm dev:ui` has no Rust engine. This stand-in walks the graph in
// topological order with small delays so the live run UI can be developed
// and screenshotted in a plain browser. Templates support path lookups and
// If conditions support basic comparisons. Real runs use the Rust engine.
// AI nodes stream made-up replies (no keys, no network), and agents call
// the nodes on their tools port.
import { MODEL_KINDS, nodeModel, nodeProvider, useAi } from "../store/ai";
import { PROVIDER_LABELS } from "./ipc";
import type { JsonValue, RunEvent, RunOptions, Workflow } from "./types";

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

function evaluateCondition(condition: string, scope: Ports): boolean {
  const comparison = /^\s*\{\{\s*([\w.]+)\s*(==|!=|<=|>=|<|>)\s*("(?:[^"\\]|\\.)*"|'[^']*'|-?\d+(?:\.\d+)?|true|false|null|none)\s*\}\}\s*$/i.exec(condition);
  if (comparison) {
    const [, path, operator, literal] = comparison;
    const left = lookup(scope, path);
    const lower = literal.toLowerCase();
    const right: JsonValue = literal.startsWith("'")
      ? literal.slice(1, -1)
      : JSON.parse(literal.startsWith('"') ? literal : lower === "none" ? "null" : lower);
    switch (operator) {
      case "==": return left === right;
      case "!=": return left !== right;
    }
    if (typeof left !== "number" || typeof right !== "number") {
      throw new Error("The browser preview only supports ordering comparisons between numbers");
    }
    switch (operator) {
      case "<": return left < right;
      case "<=": return left <= right;
      case ">": return left > right;
      case ">=": return left >= right;
    }
  }
  if (/\{[{%]/.test(condition.replace(/\{\{\s*[\w.]+\s*\}\}/g, ""))) {
    throw new Error("This condition needs the desktop workflow engine");
  }
  const value = evalTemplate(condition, scope);
  if (typeof value === "string") return !/^(false|no|off|0|none|null)?$/i.test(value.trim());
  if (value && typeof value === "object") return Object.keys(value).length > 0;
  return Boolean(value);
}

/** What an AI node can do while it runs: stream text, log, call tools. */
interface AiIo {
  token: (text: string) => void;
  log: (line: string) => void;
  tools: { name: string; call: (input: JsonValue) => Promise<JsonValue> }[];
  cancelled: () => boolean;
  usage: (model: string, inputTokens: number, outputTokens: number) => void;
}

const asText = (v: JsonValue) => (typeof v === "string" ? v : v == null ? "" : JSON.stringify(v, null, 2));

/** Streams `text` a word or two at a time, like a model would. */
async function stream(text: string, io: AiIo) {
  const parts = text.match(/\S+\s*|\s+/g) ?? [];
  for (let i = 0; i < parts.length && !io.cancelled(); ) {
    const n = 1 + Math.floor(Math.random() * 2);
    io.token(parts.slice(i, i + n).join(""));
    i += n;
    await sleep(22 + Math.random() * 38);
  }
}

function sentences(text: string, max: number): string {
  const all = text.replace(/\s+/g, " ").match(/[^.!?]+[.!?]+/g) ?? [text];
  return all.slice(0, max).join(" ").trim();
}

/** A plausible value for `schema`, pulled from the text with heuristics. */
function sampleFor(schema: Record<string, JsonValue>, text: string, key = ""): JsonValue {
  const clauses = text
    .split(/[.!?;,]|\band\b|\bbut\b/i)
    .map((c) => c.trim().replace(/^(hi|hello|hey|i'm|i am|my|i'd like)\b\s*/i, ""))
    .filter((c) => c.split(/\s+/).length >= 2 && !/^(hi|hello)/i.test(c));
  switch (schema.type) {
    case "object": {
      const props = (schema.properties ?? {}) as Record<string, Record<string, JsonValue>>;
      return Object.fromEntries(Object.entries(props).map(([k, p]) => [k, sampleFor(p, text, k)]));
    }
    case "array":
      return clauses.slice(1, 4).map((c) => c.toLowerCase());
    case "number":
    case "integer":
      return Number(/\d+(\.\d+)?/.exec(text)?.[0] ?? 0);
    case "boolean":
      return /\b(yes|true|urgent|asap)\b/i.test(text);
    default: {
      if (/name/i.test(key)) {
        const names = /\b([A-Z][a-z]+(?:\s+[A-Z][a-z]+)+)\b/.exec(text.replace(/^(Hi|Hello|Hey)\b,?/, ""));
        if (names) return names[1];
      }
      if (/order|id|number|ref/i.test(key)) return /#?\w*\d[\w-]*/.exec(text)?.[0] ?? "";
      if (/email/i.test(key)) return /\S+@\S+\.\w+/.exec(text)?.[0] ?? "";
      if (/date|when|deadline|due/i.test(key)) return /\b(mon|tues|wednes|thurs|fri|satur|sun)day\b/i.exec(text)?.[0] ?? "";
      return clauses[0] ?? text.slice(0, 60);
    }
  }
}

async function simulateAi(kind: string, config: Record<string, JsonValue>, input: JsonValue, s: Ports, io: AiIo): Promise<Ports> {
  const ai = useAi.getState();
  const provider = nodeProvider(config, ai.settings);
  if (!ai.providers.find((p) => p.provider === provider)?.hasKey) {
    throw new Error(`No API key for ${PROVIDER_LABELS[provider]}. Add one in Settings → AI providers.`);
  }
  await sleep(260 + Math.random() * 240); // time to first token
  const source = asText(input);
  const words = source.replace(/[^\p{L}\p{N}\s'-]/gu, " ").split(/\s+/).filter((w) => w.length > 2);
  switch (kind) {
    case "ai.prompt": {
      const prompt = asText(evalTemplate(String(config.prompt ?? "{{ input }}"), s));
      const topic = sentences(prompt, 1).slice(0, 90) || "your request";
      const reply =
        `Here's a quick take on “${topic}”.\n\n` +
        `The short version: start from what the input actually says, keep the parts that matter, and say the rest plainly. ` +
        `${words.length ? `The key terms here are ${words.slice(0, 3).join(", ")}, so the answer leans on those. ` : ""}` +
        `If you want more depth, raise Max tokens or ask a narrower question in the prompt.\n\n` +
        `(Simulated reply: the browser preview has no model. Run the desktop app for real output.)`;
      await stream(reply, io);
      return { out: reply };
    }
    case "ai.summarize": {
      const n = config.length === "short" ? 1 : config.length === "long" ? 4 : 2;
      const reply = sentences(source, n) || "Nothing to summarize.";
      await stream(reply, io);
      return { out: reply };
    }
    case "ai.extract": {
      let schema: Record<string, JsonValue>;
      try {
        schema = JSON.parse(String(config.schema ?? "{}"));
      } catch (e) {
        throw new Error(`the output schema isn't valid JSON (${(e as Error).message})`);
      }
      const data = sampleFor(schema, source);
      await stream(JSON.stringify(data, null, 2), io);
      return { out: data };
    }
    case "ai.classify": {
      const labels = ((config.labels as string[]) ?? []).filter((l) => l.trim());
      if (labels.length < 2) throw new Error("add at least two labels");
      const neg = /(bad|terrible|awful|broken|hate|slow|refund|angry|worst|never)/i.test(source);
      const pos = /(great|love|thanks|excellent|fast|happy|amazing|best|perfect)/i.test(source);
      const urgent = labels.find((l) => /^urgent$/i.test(l));
      const normal = labels.find((l) => /^normal$/i.test(l));
      const urgentReport = /^\s*urgent[!:\s]|\b(outage|data loss|lost (?:all |our |my )?(?:data|files|projects)|disappeared|(?:can(?:not|'t)|unable to) (?:log|sign) in|service (?:is )?down)\b/i.test(source);
      const label = urgent && normal ? (urgentReport ? urgent : normal) :
        labels.find((l) => (neg && /neg/i.test(l)) || (pos && /pos/i.test(l))) ??
        labels.find((l) => /neutral/i.test(l)) ??
        labels[source.length % labels.length];
      await stream(`{"label": "${label}"}`, io);
      return { out: label };
    }
    case "ai.agent": {
      let transcript = "";
      const say = async (t: string) => {
        transcript += t;
        await stream(t, io);
      };
      if (!io.tools.length) {
        await say(`Working on it: ${sentences(source, 1) || "the task"}\n\nDone — no tools were connected, so this answer comes from the model alone.`);
        return { out: transcript.trim() };
      }
      const results: string[] = [];
      let step = 1;
      for (const tool of io.tools.slice(0, 3)) {
        if (io.cancelled()) break;
        await say(`${step === 1 ? "Let me" : "Next, I'll"} use ${tool.name} for this.\n`);
        io.log(`step ${step} → ${tool.name}(${source.slice(0, 80)})`);
        try {
          const result = await tool.call(input);
          const text = asText(result).replace(/\s+/g, " ").slice(0, 160).replace(/\.+$/, "");
          io.log(`step ${step} ← ${tool.name}: ${text}`);
          results.push(`${tool.name} returned ${text}`);
        } catch (e) {
          io.log(`step ${step} ← ${tool.name} failed: ${(e as Error).message}`);
          results.push(`${tool.name} failed (${(e as Error).message})`);
        }
        step += 1;
        await sleep(200);
      }
      await say(`\nHere's what I found: ${results.join("; ")}.`);
      return { out: transcript.slice(transcript.lastIndexOf("\n") + 1).trim() };
    }
    default:
      throw new Error("can't run yet: this node arrives in a later version");
  }
}

/** Roughly what a model call would bill: about four characters a token. */
function usageFor(config: Record<string, JsonValue>, input: JsonValue, outputs: Ports, io: AiIo) {
  const chars = (v: JsonValue) => asText(v).length;
  const prompt = chars(input) + chars((config.prompt ?? config.instructions ?? "") as JsonValue) + 120;
  const reply = chars(outputs.out ?? null);
  const calls = Math.max(1, io.tools.length + (io.tools.length ? 1 : 0));
  io.usage(nodeModel(config, useAi.getState().settings), Math.round((prompt / 4) * calls), Math.round(reply / 4) + 8 * calls);
}

async function execute(kind: string, config: Record<string, JsonValue>, input: JsonValue, scope: Ports, io: AiIo, runInput: JsonValue = null): Promise<Ports> {
  const s = { ...scope, input };
  if (MODEL_KINDS.has(kind) || kind === "ai.embed") {
    const outputs = await simulateAi(kind, config, input, s, io);
    usageFor(config, input, outputs, io);
    return outputs;
  }
  switch (kind) {
    case "trigger.manual": {
      const out: Ports = {};
      for (const f of (config.fields as { name: string; type?: string; value?: string }[]) ?? []) {
        if (!f.name) continue;
        const raw = f.value ?? "";
        out[f.name] = f.type === "number" ? Number(raw) || 0 : f.type === "boolean" ? /^(true|yes|1|on)$/i.test(raw) : raw;
      }
      if (runInput && typeof runInput === "object" && !Array.isArray(runInput)) Object.assign(out, runInput);
      return { out };
    }
    case "trigger.schedule":
      return { out: { time: new Date().toISOString(), timestamp: Date.now(), cron: config.cron ?? "", timezone: config.timezone ?? "local" } };
    case "trigger.webhook": {
      let body: JsonValue = String(config.testBody ?? "");
      try {
        body = body ? JSON.parse(body) : null;
      } catch {
        /* text */
      }
      const method = config.method === "ANY" ? "POST" : (config.method ?? "POST");
      const path = `/hooks/${String(config.path ?? "").replace(/^\/+|\/+$/g, "")}`;
      return { out: { method, path, headers: { "content-type": "application/json" }, query: {}, body, receivedAt: new Date().toISOString() } };
    }
    case "trigger.file_watch": {
      const folder = String(config.folder ?? "~").replace(/\/+$/, "");
      const name = String(config.pattern || "example.txt").replace(/\*\*?/g, "example");
      const event = { path: `${folder}/${name}`, name, kind: "create" };
      return { out: { folder, ...event, count: 1, events: [event] } };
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
    case "logic.if": {
      const yes = evaluateCondition(String(config.condition ?? "{{ input }}"), s);
      return yes ? { true: input } : { false: input };
    }
    case "logic.delay":
      await sleep(Number(config.seconds ?? 1) * 1000);
      return { out: input };
    case "output.display":
      return { display: { title: config.title ?? "Result", format: "auto", value: input } };
    case "output.write_file": {
      const path = String(config.path ?? "").trim();
      if (!/^(?:~[/\\]|\/|[a-z]:[/\\]).+$/i.test(path)) throw new Error("Enter a complete path to an output file");
      const key = `minicoder.dev.file:${path}`;
      const content = asText(input);
      const previous = config.append === true ? (localStorage.getItem(key) ?? "") : "";
      localStorage.setItem(key, previous + content + (config.append === true && !content.endsWith("\n") ? "\n" : ""));
      io.log(`Saved to simulated file ${path}`);
      return {};
    }
    case "output.notify": {
      const body = asText(evalTemplate(String(config.body ?? "{{ input }}"), s));
      io.log(`Simulated notification — ${config.title ?? "Minicoder"}: ${body}`);
      return {};
    }
    default:
      return { out: input };
  }
}

export async function simulateRun(
  wf: Workflow,
  runInput: JsonValue,
  emit: (e: RunEvent) => void,
  options?: RunOptions,
): Promise<string> {
  // Nodes on an agent's tools port run only when the agent calls them.
  const toolEdges = wf.edges.filter((e) => e.sourcePort === "tools");
  const toolIds = new Set(toolEdges.map((e) => e.target));
  const edges = wf.edges.filter((e) => !toolIds.has(e.target));
  for (const node of wf.nodes) {
    if (node.kind === "ai.agent" && !node.pinned && !toolIds.has(node.id) &&
        !edges.some((e) => e.target === node.id && e.targetPort === "in")) {
      throw new Error(`Connect an input to the Task port on “${node.label || "Agent"}”`);
    }
  }
  // A re-run executes its start node and everything downstream.
  let rerun: Set<string> | null = null;
  if (options?.from) {
    if (!wf.nodes.some((n) => n.id === options.from)) throw new Error(`there's no node \`${options.from}\` to re-run from`);
    if (toolIds.has(options.from)) throw new Error("this node is an agent's tool; re-run from the agent instead");
    rerun = new Set();
    const queue = [options.from];
    while (queue.length) {
      const id = queue.shift()!;
      if (rerun.has(id)) continue;
      rerun.add(id);
      for (const e of edges) if (e.source === id) queue.push(e.target);
    }
  }
  const runId = crypto.randomUUID();
  const t0 = performance.now();
  queueMicrotask(async () => {
    emit({ type: "runStarted", runId, workflowId: wf.id, nodes: wf.nodes.map((n) => n.id) });
    const done = new Map<string, Ports>();
    const failed = new Set<string>();
    const remaining = new Set(wf.nodes.filter((n) => !toolIds.has(n.id)).map((n) => n.id));
    if (rerun) {
      for (const id of [...remaining]) {
        if (rerun.has(id)) continue;
        remaining.delete(id);
        const outputs = options?.reuse[id];
        if (outputs) {
          done.set(id, outputs);
          emit({ type: "nodeOutput", node: id, outputs });
          emit({ type: "nodeFinished", node: id, status: "done", durationMs: 0, origin: "reused" });
        } else {
          failed.add(id);
          emit({ type: "nodeFinished", node: id, status: "skipped", durationMs: 0, reason: "didn't run last time" });
        }
      }
    }
    // Started by a trigger: it emits the event, the other triggers skip.
    const otherTrigger = new Set<string>();
    if (options?.trigger) {
      for (const n of wf.nodes) {
        if (!n.kind.startsWith("trigger.") || !remaining.has(n.id)) continue;
        remaining.delete(n.id);
        if (n.id === options.trigger) {
          const outputs = { out: runInput };
          done.set(n.id, outputs);
          emit({ type: "nodeStarted", node: n.id, inputs: {} });
          emit({ type: "nodeOutput", node: n.id, outputs });
          emit({ type: "nodeFinished", node: n.id, status: "done", durationMs: 0 });
        } else {
          failed.add(n.id);
          otherTrigger.add(n.id);
          emit({ type: "nodeFinished", node: n.id, status: "skipped", durationMs: 0, reason: "another trigger started this run" });
        }
      }
    }
    const pinnedOf = (id: string) => wf.nodes.find((n) => n.id === id)?.pinned as Ports | undefined;
    const scopeNow = (): Ports => ({ nodes: Object.fromEntries([...done].map(([id, output]) => [id, { output }])) });
    const ioFor = (id: string): AiIo => ({
      token: (text) => emit({ type: "nodeToken", node: id, text }),
      log: (line) => emit({ type: "nodeLog", node: id, line }),
      usage: (model, inputTokens, outputTokens) => emit({ type: "nodeUsage", node: id, model, inputTokens, outputTokens }),
      cancelled: () => cancelled.has(runId),
      tools: toolEdges
        .filter((e) => e.source === id)
        .flatMap((e) => wf.nodes.filter((n) => n.id === e.target))
        .map((t) => ({
          name: (t.label || t.kind.split(".").pop() || "tool").toLowerCase().replace(/[^a-z0-9]+/g, "_"),
          call: async (input: JsonValue) => {
            const start = performance.now();
            emit({ type: "nodeStarted", node: t.id, inputs: { in: input } });
            try {
              const pinned = pinnedOf(t.id);
              await sleep(pinned ? 40 : 300 + Math.random() * 300);
              const outputs = pinned ?? (await execute(t.kind, t.config as Record<string, JsonValue>, input, scopeNow(), ioFor(t.id)));
              emit({ type: "nodeOutput", node: t.id, outputs });
              emit({
                type: "nodeFinished",
                node: t.id,
                status: "done",
                durationMs: Math.round(performance.now() - start),
                ...(pinned ? { origin: "pinned" as const } : {}),
              });
              return outputs.out ?? outputs;
            } catch (e) {
              emit({ type: "nodeError", node: t.id, message: (e as Error).message, attempt: 1, willRetry: false });
              emit({ type: "nodeFinished", node: t.id, status: "failed", durationMs: Math.round(performance.now() - start) });
              throw e;
            }
          },
        })),
    });
    let error: string | undefined;
    while (remaining.size && !cancelled.has(runId)) {
      const ready = wf.nodes.filter(
        (n) => remaining.has(n.id) && edges.every((e) => e.target !== n.id || !remaining.has(e.source)),
      );
      if (!ready.length) break;
      await Promise.all(
        ready.map(async (n) => {
          remaining.delete(n.id);
          const incoming = edges.filter((e) => e.target === n.id);
          if (incoming.some((e) => failed.has(e.source))) {
            failed.add(n.id);
            const offBranch = incoming.every((e) => otherTrigger.has(e.source));
            if (offBranch) otherTrigger.add(n.id);
            const reason = offBranch ? "another trigger started this run" : "an earlier step failed";
            emit({ type: "nodeFinished", node: n.id, status: "skipped", durationMs: 0, reason });
            return;
          }
          const inputs: Ports = {};
          for (const e of incoming) {
            const v = done.get(e.source)?.[e.sourcePort];
            if (v !== undefined) inputs[e.targetPort] = v;
          }
          // Only fed by an If's other branch: not taken.
          if (incoming.length && Object.keys(inputs).length === 0) {
            failed.add(n.id);
            emit({ type: "nodeFinished", node: n.id, status: "skipped", durationMs: 0, reason: "branch not taken" });
            return;
          }
          const start = performance.now();
          emit({ type: "nodeStarted", node: n.id, inputs });
          try {
            const pinned = pinnedOf(n.id);
            await sleep(pinned ? 40 : 350 + Math.random() * 300);
            const outputs =
              pinned ??
              (await execute(n.kind, n.config as Record<string, JsonValue>, inputs.in ?? null, scopeNow(), ioFor(n.id), runInput));
            done.set(n.id, outputs);
            emit({ type: "nodeOutput", node: n.id, outputs });
            emit({
              type: "nodeFinished",
              node: n.id,
              status: "done",
              durationMs: Math.round(performance.now() - start),
              ...(pinned ? { origin: "pinned" as const } : {}),
            });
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
