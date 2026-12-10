// `pnpm dev:ui:sim` has no Rust engine. This stand-in walks the graph in
// topological order with small delays so the live run UI can be developed
// and screenshotted in a plain browser. Templates support path lookups and
// If conditions support basic comparisons. Real runs use the Rust engine.
// AI nodes stream made-up replies (no keys, no network), and agents call
// the nodes on their tools port.
import { MODEL_KINDS, nodeModel, nodeProvider, useAi } from "../store/ai";
import { fieldError, formFields, initialValue, typedValue } from "./form-fields";
import { PROVIDER_LABELS } from "./ipc";
import { indexDocuments, parseDocument, retrieveChunks } from "./simulate-data";
import { executeReach, mcpToolSet } from "./simulate-mcp";
import * as waits from "./simulate-waits";
import type { Answer, JsonValue, McpToolInfo, RunEvent, RunOptions, RunParent, RunRecord, Wait, Workflow } from "./types";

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

/** Saved workflows for Call workflow nodes: the dev build's store. */
export interface ChildRunner {
  load: (ref: string) => Workflow | undefined;
  run: (wf: Workflow, input: JsonValue, parent: RunParent) => Promise<RunRecord>;
}
let children: ChildRunner | null = null;
export const setChildRunner = (runner: ChildRunner) => void (children = runner);

/** A Manual trigger's input fields: [name, type]. */
function formOf(wf: Workflow): [string, string][] {
  const fields = (wf.nodes.find((n) => n.kind === "trigger.manual")?.config as { fields?: { name?: string; type?: string }[] })?.fields ?? [];
  return fields.filter((f) => f.name?.trim()).map((f) => [f.name!.trim(), f.type ?? "text"]);
}

/** Arguments a model would pass for a workflow's form, guessed from the task. */
function argsFor(form: [string, string][], task: string): JsonValue {
  const places = [...task.matchAll(/(?<!^)\b([A-Z][a-z]{2,})\b/g)].map((m) => m[1]);
  return Object.fromEntries(
    form.map(([name, type]) => [
      name,
      type === "number" ? Number(/-?\d+(\.\d+)?/.exec(task)?.[0] ?? 0) : type === "boolean" ? false : (places.at(-1) ?? sampleFor({ type: "string" }, task, name)),
    ]),
  );
}

/** What an AI node can do while it runs: stream text, log, call tools.
 * `run`, `node` and `depth` place it for Call workflow nodes. */
interface AiIo {
  token: (text: string) => void;
  log: (line: string) => void;
  tools: { name: string; call: (input: JsonValue) => Promise<JsonValue>; args?: (task: string) => JsonValue }[];
  cancelled: () => boolean;
  usage: (model: string, inputTokens: number, outputTokens: number) => void;
  run: string;
  node: string;
  depth: number;
  workflow: string;
  /** Pauses the node until `wait` is answered; null at its deadline. */
  wait: (wait: Omit<Wait, "node" | "since">) => Promise<Answer | null>;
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
  for (const path of Array.isArray(config.attachments) ? config.attachments : []) {
    if (String(path).trim()) io.log(`attached ${asText(evalTemplate(String(path), s))} (simulated: the browser preview can't read files)`);
  }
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
    case "ai.embed": {
      // A stable pseudo-vector from the text, so reruns compare equal.
      const dims = 8;
      const vector = Array.from({ length: dims }, (_, i) => {
        let h = 2166136261 ^ i;
        for (const ch of source) h = Math.imul(h ^ ch.charCodeAt(0), 16777619);
        return Math.round(((h >>> 0) / 0xffffffff - 0.5) * 2000) / 1000;
      });
      return { out: { vector, model: String(config.model || "text-embedding-3-small"), dims } };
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
      const found: string[] = [];
      const maxCalls = Number(config.maxToolCalls ?? 20);
      const askBefore = new Set((Array.isArray(config.askBefore) ? config.askBefore : []).map((t) => toolKey(String(t))));
      let step = 1;
      for (const tool of io.tools.slice(0, 3)) {
        if (io.cancelled()) break;
        if (maxCalls > 0 && step > maxCalls) throw new Error(`stopped at ${step} tool calls, over this agent's limit of ${maxCalls} (Max tool calls)`);
        await say(`${step === 1 ? "Let me" : "Next, I'll"} use ${tool.name} for this.\n`);
        // Like a model would, later calls build on what earlier ones found.
        const arg = tool.args ? tool.args([source, ...found].join(" ")) : input;
        io.log(`step ${step} → ${tool.name}(${asText(arg).replace(/\s+/g, " ").slice(0, 80)})`);
        try {
          if (askBefore.has(toolKey(tool.name))) {
            const pretty = JSON.stringify(arg, null, 2);
            const answer = await io.wait({
              key: `${io.node}/tool:${tool.name}:${fnv(pretty)}`,
              kind: "approval",
              message: `The agent wants to call \`${tool.name}\` with:\n\n${pretty}`,
              options: ["Allow", "Deny"],
            });
            if (answer?.choice !== "Allow") {
              throw new Error(`the user didn't allow this call${answer?.comment ? `: ${answer.comment}` : ""}`);
            }
          }
          const result = await tool.call(arg);
          const text = asText(result).replace(/\s+/g, " ").slice(0, 160).replace(/\.+$/, "");
          if (typeof result === "string" && result.length < 40) found.push(result);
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

/** 32-bit FNV-1a, as hex: like the engine's ask keys. */
function fnv(text: string) {
  let h = 0x811c9dc5;
  for (const b of new TextEncoder().encode(text)) h = Math.imul(h ^ b, 0x01000193) >>> 0;
  return h.toString(16).padStart(8, "0");
}

const toolKey = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "");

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
    case "trigger.form": {
      const out: Ports = {};
      const given = runInput && typeof runInput === "object" && !Array.isArray(runInput) ? (runInput as Ports) : {};
      for (const f of formFields(config.fields)) {
        const raw = Object.hasOwn(given, f.name) ? given[f.name] : f.value;
        const v = typeof raw === "boolean" ? raw : Array.isArray(raw) ? raw.map(String) : String(raw ?? "");
        const loose = { ...f, required: false };
        out[f.name] = fieldError(loose, initialValue(f, v)) ? (raw ?? null) : typedValue(f, initialValue(f, v));
      }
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
      const templated = [config.url, config.body, JSON.stringify(config.headers ?? [])].map(String).join(" ");
      if (String(config.auth ?? "").trim() || /\bsecrets\./.test(templated))
        throw new Error("browser preview has no connection values; run this in the desktop app");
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
    case "logic.switch": {
      const v = evalTemplate(String(config.value ?? ""), s);
      const value = (v === null ? "" : typeof v === "string" ? v : JSON.stringify(v)).trim();
      const cases = Array.isArray(config.cases) ? config.cases : [];
      const hit = cases.find((c) => typeof c === "string" && c.trim() !== "" && c.trim() === value);
      return hit !== undefined ? { [`case:${hit}`]: input } : { default: input };
    }
    case "logic.call_workflow": {
      const ref = String(config.workflow ?? "").trim();
      if (!ref) throw new Error("pick a workflow to call");
      const max = Math.max(1, Number(config.maxDepth ?? 8));
      if (io.depth + 1 > max) throw new Error(`workflows call each other more than ${max} deep; check for a workflow that calls itself`);
      const wf = children?.load(ref);
      if (!wf) throw new Error(`there's no saved workflow “${ref}”`);
      let arg = evalTemplate(String(config.input ?? "{{ input }}"), s);
      if (arg === null) arg = {};
      if (typeof arg !== "object" || Array.isArray(arg)) {
        const form = formOf(wf);
        arg = { [form.length === 1 ? form[0][0] : "input"]: arg };
      }
      const rec = await children!.run(wf, arg, { runId: io.run, nodeId: io.node, depth: io.depth + 1 });
      io.log(`child run ${rec.id} of “${wf.name}”`);
      if (rec.status !== "succeeded") throw new Error(`“${wf.name}” ${rec.status === "failed" ? `failed: ${rec.error ?? "error"}` : "was cancelled"}`);
      const label = (id: string) => rec.workflow.nodes.find((n) => n.id === id)?.label || id;
      const shown = (id: string) => rec.nodes[id]?.inputs?.in ?? null;
      let out: JsonValue;
      const pick = String(config.output ?? "").trim();
      if (pick) {
        const n = rec.workflow.nodes.find((n) => n.id === pick || n.label === pick);
        if (!n) throw new Error(`“${wf.name}” has no node “${pick}” to return`);
        const o = rec.nodes[n.id]?.outputs ?? {};
        const keys = Object.keys(o);
        out = n.kind === "output.display" ? shown(n.id) : keys.length === 1 ? o[keys[0]] : keys.length ? (o as JsonValue) : shown(n.id);
      } else {
        const displays = rec.workflow.nodes.filter((n) => n.kind === "output.display");
        if (!displays.length) throw new Error(`“${wf.name}” has no Display node; add one, or set Return to the node whose output you want`);
        const done = displays.filter((n) => rec.nodes[n.id]?.status === "done");
        out = displays.length === 1 ? (done.length ? shown(done[0].id) : null) : Object.fromEntries(done.map((n) => [label(n.id), shown(n.id)]));
      }
      return { out, run: { runId: rec.id, workflowId: rec.workflowId } };
    }
    case "logic.delay":
      await sleep(Number(config.seconds ?? 1) * 1000);
      return { out: input };
    case "logic.approve": {
      const options = (Array.isArray(config.options) ? config.options : ["Approve", "Reject"]).map(String).filter((o) => o.trim());
      if (!options.length) throw new Error("add at least one option to choose from");
      const minutes = Number(config.timeoutMinutes ?? 0);
      const answer = await io.wait({
        key: io.node,
        kind: "approval",
        message: asText(evalTemplate(String(config.message ?? "Approve this?"), s)),
        options,
        ...(minutes > 0 ? { deadline: Date.now() + minutes * 60_000 } : {}),
      });
      if (!answer) return { timeout: input };
      const out = { choice: answer.choice ?? null, comment: answer.comment ?? null, via: answer.via, input };
      return { [`choice:${answer.choice}`]: out };
    }
    case "logic.ask": {
      if (typeof config.miniApp === "string" && config.miniApp.trim())
        throw new Error("Ask with mini app needs the app's database: run it with pnpm dev:ui or the desktop app");
      const fields = Array.isArray(config.fields) ? config.fields : [];
      if (!formFields(fields).some((f) => f.type !== "hidden")) throw new Error("add at least one field to fill in");
      const minutes = Number(config.timeoutMinutes ?? 0);
      const answer = await io.wait({
        key: io.node,
        kind: "form",
        message: asText(evalTemplate(String(config.message ?? "A few details, please"), s)).trim(),
        options: [],
        fields,
        ...(minutes > 0 ? { deadline: Date.now() + minutes * 60_000 } : {}),
      });
      if (!answer) return { timeout: input };
      return { answers: { answers: answer.data, via: answer.via, input } };
    }
    case "logic.wait_for_webhook": {
      const raw = asText(evalTemplate(String(config.key ?? "{{ input.id }}"), s));
      // Like the engine: each other character becomes "-".
      const key = Array.from(raw.trim(), (c) => (/[A-Za-z0-9\-_.]/.test(c) ? c : "-")).join("");
      if (!key) throw new Error("the key came out blank; check its template");
      const minutes = Number(config.timeoutMinutes ?? 60);
      const answer = await io.wait({
        key: io.node,
        kind: "webhook",
        message: `Waiting for a request to /wait/${key}`,
        options: [],
        correlation: key,
        ...(minutes > 0 ? { deadline: Date.now() + minutes * 60_000 } : {}),
      });
      if (!answer) return { timeout: input };
      return { out: { ...(answer.data as Record<string, JsonValue>), input } };
    }
    case "data.read_file": {
      const path = asText(evalTemplate(String(config.path ?? ""), s));
      if (String(config.format) === "json" || (config.format !== "text" && /\.json$/i.test(path))) return { out: { path, simulated: true } };
      return { out: `(Simulated contents of ${path}: the browser preview can't read files. Run the desktop app for real output.)` };
    }
    case "data.parse":
      return parseDocument(config, input, asText(evalTemplate(String(config.path ?? ""), s)).trim());
    case "data.index":
      return indexDocuments(config, input, asText(evalTemplate(String(config.source ?? ""), s)).trim());
    case "data.retrieve":
      return retrieveChunks(config, asText(evalTemplate(String(config.query ?? "{{ input }}"), s)));
    case "output.write_file": {
      const path = asText(evalTemplate(String(config.path ?? ""), s));
      const full = /^(\/|~)/.test(path) ? path : `~/Minicoder/${path}`;
      const key = `minicoder.dev.file:${full}`;
      const content = asText(input);
      const append = config.append === true;
      const previous = append ? (localStorage.getItem(key) ?? "") : "";
      localStorage.setItem(key, previous + content + (append && !content.endsWith("\n") ? "\n" : ""));
      return { written: { path: full, bytes: new TextEncoder().encode(content).length, appended: append } };
    }
    case "output.notify": {
      const title = asText(evalTemplate(String(config.title ?? "Minicoder"), s)).trim() || "Minicoder";
      const body = asText(evalTemplate(String(config.body ?? "{{ input }}"), s)).trim();
      return { notified: { title, body } };
    }
    case "output.display": {
      const format = String(config.format ?? "auto");
      return {
        display: { title: config.title ?? "Result", format: format === "auto" ? (typeof input === "string" ? "text" : "json") : format, value: input },
      };
    }
    default:
      return (await executeReach(kind, config, input, (t) => evalTemplate(t, s), io.workflow, io.log)) ?? { out: input };
  }
}

export async function simulateRun(
  wf: Workflow,
  runInput: JsonValue,
  emit: (e: RunEvent) => void,
  options?: RunOptions,
  depth = 0,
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
      run: runId,
      node: id,
      depth,
      workflow: wf.id,
      wait: async (w) => {
        const wait: Wait = { ...w, node: id, since: Date.now() };
        emit({ type: "nodeWaiting", node: id, wait });
        const answer = await waits.waitFor(runId, wf.id, wait);
        if (cancelled.has(runId)) throw new Error("cancelled");
        emit({ type: "nodeResumed", node: id, key: wait.key, ...(answer ? { answer } : {}) });
        return answer;
      },
      tools: toolEdges
        .filter((e) => e.source === id)
        .flatMap((e) => wf.nodes.filter((n) => n.id === e.target))
        // An MCP tools node offers each of its server's tools.
        .flatMap((t): { t: Workflow["nodes"][number]; tool?: McpToolInfo }[] =>
          t.kind === "ai.mcp_tools"
            ? mcpToolSet(t.config as Record<string, JsonValue>).map((tool) => ({ t, tool }))
            : [{ t }],
        )
        .map(({ t, tool }) => ({
          name: tool?.name ?? (t.label || t.kind.split(".").pop() || "tool").toLowerCase().replace(/[^a-z0-9]+/g, "_"),
          // A workflow tool takes its form's fields as arguments; an MCP
          // tool, its schema's properties.
          args: (() => {
            if (tool) {
              const props = Object.keys((tool.inputSchema.properties ?? {}) as object);
              return (task: string) => argsFor(props.map((p) => [p, "text"]), task);
            }
            if (t.kind !== "logic.call_workflow") return undefined;
            const child = children?.load(String((t.config as Record<string, JsonValue>).workflow ?? ""));
            return child ? (task: string) => argsFor(formOf(child), task) : undefined;
          })(),
          call: async (arg: JsonValue) => {
            const input: JsonValue = tool ? { tool: tool.name, arguments: arg } : arg;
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
            const message = (e as Error).message;
            emit({ type: "nodeError", node: n.id, message, attempt: 1, willRetry: false });
            // An error output takes the failure; the run goes on.
            if ((n.config as Record<string, JsonValue>).onError === true && !n.kind.startsWith("trigger.")) {
              const outputs = { error: { error: message, input: inputs.in ?? inputs } };
              done.set(n.id, outputs);
              emit({ type: "nodeOutput", node: n.id, outputs });
              emit({
                type: "nodeFinished",
                node: n.id,
                status: "done",
                durationMs: Math.round(performance.now() - start),
                reason: "failed; sent to its error output",
              });
              return;
            }
            failed.add(n.id);
            error ??= `${n.label ?? n.kind}: ${message}`;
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
  waits.dropRun(runId);
  return true;
}
