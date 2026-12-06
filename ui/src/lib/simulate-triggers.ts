// Browser dev build stand-in for `flow-trigger`: which workflows are on
// (localStorage), cron times, and webhooks delivered by the Vite dev server
// (`/hooks/*` in vite.config.ts) to this page over the HMR socket. File
// watching needs the desktop app. Runs go through the simulated engine and
// land in the dev run history like the real thing.
import type {
  JsonValue,
  RunSummary,
  RunTrigger,
  TriggerPreview,
  TriggerSettings,
  TriggerStatus,
  Workflow,
  WorkflowTriggers,
} from "./types";
import { BACKGROUND_TRIGGERS } from "./types";

// Cron ------------------------------------------------------------------

const NAMES: Record<string, number> = {
  jan: 1, feb: 2, mar: 3, apr: 4, may: 5, jun: 6, jul: 7, aug: 8, sep: 9, oct: 10, nov: 11, dec: 12,
  sun: 0, mon: 1, tue: 2, wed: 3, thu: 4, fri: 5, sat: 6,
};
const MACROS: Record<string, string> = {
  "@yearly": "0 0 1 1 *", "@annually": "0 0 1 1 *", "@monthly": "0 0 1 * *",
  "@weekly": "0 0 * * 0", "@daily": "0 0 * * *", "@midnight": "0 0 * * *", "@hourly": "0 * * * *",
};

interface Cron {
  minute: Set<number>;
  hour: Set<number>;
  dom: Set<number>;
  month: Set<number>;
  dow: Set<number>;
  domAny: boolean;
  dowAny: boolean;
}

function field(src: string, min: number, max: number, label: string): Set<number> {
  const out = new Set<number>();
  const num = (s: string) => {
    const v = NAMES[s.toLowerCase()] ?? Number(s);
    if (!Number.isInteger(v)) throw new Error(`Invalid cron expression: bad ${label} \`${s}\``);
    return v;
  };
  for (const part of src.split(",")) {
    const [range, stepText] = part.split("/");
    const step = stepText === undefined ? 1 : Number(stepText);
    if (!Number.isInteger(step) || step < 1) throw new Error(`Invalid cron expression: bad step in ${label}`);
    let [lo, hi] = [min, max];
    if (range !== "*") {
      const [a, b] = range.split("-");
      lo = num(a);
      hi = b === undefined ? (stepText === undefined ? lo : max) : num(b);
    }
    if (lo < min || hi > (label === "weekday" ? 7 : max) || lo > hi) {
      throw new Error(`Invalid cron expression: ${label} out of range`);
    }
    for (let v = lo; v <= hi; v += step) out.add(label === "weekday" ? v % 7 : v);
  }
  return out;
}

export function parseCron(expr: string): Cron {
  const src = MACROS[expr.trim().toLowerCase()] ?? expr.trim();
  if (!src) throw new Error("Enter a cron expression");
  const parts = src.split(/\s+/);
  if (parts.length !== 5) throw new Error("Invalid cron expression: expected 5 fields");
  return {
    minute: field(parts[0], 0, 59, "minute"),
    hour: field(parts[1], 0, 23, "hour"),
    dom: field(parts[2], 1, 31, "day of month"),
    month: field(parts[3], 1, 12, "month"),
    dow: field(parts[4], 0, 6, "weekday"),
    domAny: parts[2] === "*",
    dowAny: parts[4] === "*",
  };
}

type Parts = { mo: number; d: number; h: number; mi: number; dow: number };
const WEEKDAYS: Record<string, number> = { Sun: 0, Mon: 1, Tue: 2, Wed: 3, Thu: 4, Fri: 5, Sat: 6 };
const formatters = new Map<string, Intl.DateTimeFormat>();

function partsIn(t: number, tz: string): Parts {
  const d = new Date(t);
  if (tz === "local" || tz === "") return { mo: d.getMonth() + 1, d: d.getDate(), h: d.getHours(), mi: d.getMinutes(), dow: d.getDay() };
  if (tz === "UTC") return { mo: d.getUTCMonth() + 1, d: d.getUTCDate(), h: d.getUTCHours(), mi: d.getUTCMinutes(), dow: d.getUTCDay() };
  let f = formatters.get(tz);
  if (!f) {
    f = new Intl.DateTimeFormat("en-US", {
      timeZone: tz, hourCycle: "h23", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", weekday: "short",
    });
    formatters.set(tz, f);
  }
  const p = Object.fromEntries(f.formatToParts(d).map((x) => [x.type, x.value]));
  return { mo: +p.month, d: +p.day, h: +p.hour % 24, mi: +p.minute, dow: WEEKDAYS[p.weekday] };
}

export function checkZone(tz: string) {
  if (tz === "local" || tz === "UTC" || tz === "") return;
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: tz });
  } catch {
    throw new Error(`Unknown time zone \`${tz}\``);
  }
}

/** The first time strictly after `after` (ms), or null within ~5 years. */
export function nextAfter(c: Cron, tz: string, after: number): number | null {
  const MIN = 60_000;
  let t = Math.floor(after / MIN) * MIN + MIN;
  for (let i = 0; i < 200_000; i++) {
    const p = partsIn(t, tz);
    const dayOk = c.domAny || c.dowAny ? c.dom.has(p.d) && c.dow.has(p.dow) : c.dom.has(p.d) || c.dow.has(p.dow);
    if (!c.month.has(p.mo) || !dayOk) t += ((24 - p.h) * 60 - p.mi) * MIN;
    else if (!c.hour.has(p.h)) t += (60 - p.mi) * MIN;
    else if (!c.minute.has(p.mi)) t += MIN;
    else return t;
  }
  return null;
}

export function upcoming(expr: string, tz: string, from: number, n = 5): number[] {
  checkZone(tz);
  const c = parseCron(expr);
  const out: number[] = [];
  let t = from;
  while (out.length < n) {
    const next = nextAfter(c, tz, t);
    if (next == null) break;
    out.push(next);
    t = next;
  }
  return out;
}

// Hub ---------------------------------------------------------------------

export interface HubDeps {
  loadWorkflow(id: string): Promise<Workflow>;
  runWorkflow(wf: Workflow, input: JsonValue, trigger: RunTrigger): Promise<string>;
}

type Listener = { status: (s: WorkflowTriggers) => void; run: (r: RunSummary) => void };

const ENABLED_KEY = "minicoder.dev.triggers";
const SETTINGS_KEY = "minicoder.dev.trigger-settings";

const hookPath = (configured: string, workflowId: string) => {
  let p = configured.trim().replace(/^\/+|\/+$/g, "");
  if (p.startsWith("hooks/")) p = p.slice(6);
  if (!p || p === "hooks") p = workflowId.slice(0, 8);
  return p.replace(/[^A-Za-z0-9\-_./]/g, "-");
};
const hookUrl = (path: string) => `${location.origin}/hooks/${path}`;
/** Where the desktop app serves a Form trigger. The browser dev build only
 * shows the address: `pnpm dev:ui` serves the real page. */
const formUrl = (path: string) => `http://127.0.0.1:8787/forms/${path}`;

const text = (config: Record<string, JsonValue>, key: string, fallback = "") =>
  typeof config[key] === "string" ? (config[key] as string) : fallback;

interface Active {
  workflow: Workflow;
  status: WorkflowTriggers;
  timers: number[];
  routes: string[];
}

export function createTriggerHub(deps: HubDeps) {
  const active = new Map<string, Active>();
  const listeners = new Set<Listener>();
  const routes = new Map<string, { workflow: string; node: string }>();
  const enabledIds = (): string[] => {
    try {
      return JSON.parse(localStorage.getItem(ENABLED_KEY) ?? "[]");
    } catch {
      return [];
    }
  };
  const saveEnabled = (ids: string[]) => localStorage.setItem(ENABLED_KEY, JSON.stringify([...new Set(ids)]));
  const emit = (s: WorkflowTriggers) => listeners.forEach((l) => l.status(structuredClone(s)));
  const off = (id: string): WorkflowTriggers => ({ workflowId: id, enabled: false, triggers: [], running: 0 });

  function stop(id: string) {
    const a = active.get(id);
    if (!a) return;
    a.timers.forEach(clearTimeout);
    for (const r of a.routes) routes.delete(r);
    active.delete(id);
  }

  function update(a: Active, node: string, f: (t: TriggerStatus) => void) {
    const t = a.status.triggers.find((x) => x.node === node);
    if (t) f(t);
  }

  async function fire(workflowId: string, node: string, input: JsonValue, detail: string): Promise<string> {
    const a = active.get(workflowId);
    if (!a) throw new Error("disabled");
    const kind = a.workflow.nodes.find((n) => n.id === node)?.kind ?? "";
    a.status.running += 1;
    update(a, node, (t) => {
      t.fired += 1;
      t.lastFired = Date.now();
      delete t.lastStatus;
    });
    emit(a.status);
    const runId = await deps.runWorkflow(a.workflow, input, { kind, node, detail });
    update(a, node, (t) => (t.lastRun = runId));
    emit(a.status);
    return runId;
  }

  /** Called by the dev history when a trigger run finishes. */
  function finished(summary: RunSummary) {
    const a = active.get(summary.workflowId);
    if (a && summary.trigger) {
      a.status.running = Math.max(0, a.status.running - 1);
      update(a, summary.trigger.node, (t) => {
        if (t.lastRun === summary.id || !t.lastRun) t.lastStatus = summary.status;
      });
      emit(a.status);
    }
    listeners.forEach((l) => l.run(summary));
  }

  function schedule(a: Active, node: string, expr: string, tz: string) {
    const next = upcoming(expr, tz, Date.now());
    update(a, node, (t) => (t.nextRuns = next));
    if (!next.length) return;
    const wait = Math.min(next[0] - Date.now(), 2 ** 31 - 1);
    const timer = window.setTimeout(() => {
      if (active.get(a.workflow.id) !== a) return;
      const at = new Date(next[0]);
      void fire(a.workflow.id, node, { time: at.toISOString(), timestamp: next[0], cron: expr, timezone: tz, late: false }, expr);
      schedule(a, node, expr, tz);
      emit(a.status);
    }, Math.max(0, wait));
    a.timers.push(timer);
  }

  function start(wf: Workflow, previous?: WorkflowTriggers): WorkflowTriggers {
    const nodes = wf.nodes.filter((n) => BACKGROUND_TRIGGERS.has(n.kind));
    if (!nodes.length) throw new Error("This workflow has no Schedule, Webhook, Form or File watcher trigger to turn on");
    stop(wf.id);
    const a: Active = { workflow: wf, status: { workflowId: wf.id, enabled: true, triggers: [], running: 0 }, timers: [], routes: [] };
    active.set(wf.id, a);
    for (const n of nodes) {
      const config = (n.config ?? {}) as Record<string, JsonValue>;
      const prev = previous?.triggers.find((t) => t.node === n.id);
      const t: TriggerStatus = {
        node: n.id,
        kind: n.kind,
        name: n.label || n.kind,
        state: "active",
        nextRuns: [],
        fired: prev?.fired ?? 0,
        ...(prev?.lastFired ? { lastFired: prev.lastFired, lastRun: prev.lastRun, lastStatus: prev.lastStatus } : {}),
      };
      a.status.triggers.push(t);
      try {
        if (n.kind === "trigger.schedule") {
          schedule(a, n.id, text(config, "cron"), text(config, "timezone", "local"));
        } else if (n.kind === "trigger.webhook") {
          const path = hookPath(text(config, "path"), wf.id);
          t.url = hookUrl(path);
          const owner = routes.get(path);
          if (owner && (owner.workflow !== wf.id || owner.node !== n.id)) throw new Error(`/hooks/${path} is already used by another workflow`);
          routes.set(path, { workflow: wf.id, node: n.id });
          a.routes.push(path);
        } else if (n.kind === "trigger.form") {
          t.url = formUrl(hookPath(text(config, "path"), wf.id));
          throw new Error("Forms are served by the desktop app and `pnpm dev:ui` (this is the browser dev build)");
        } else {
          t.folder = text(config, "folder");
          throw new Error("File watching runs in the desktop app (this is the browser dev build)");
        }
      } catch (e) {
        t.state = "error";
        t.error = (e as Error).message;
      }
    }
    emit(a.status);
    return structuredClone(a.status);
  }

  // Webhooks from the Vite dev server.
  const hot = import.meta.hot;
  hot?.on("mc:webhook", async (req: { id: string; method: string; path: string; headers: Record<string, string>; query: Record<string, string>; body: string }) => {
    const reply = (status: number, body: JsonValue) => hot.send("mc:webhook-reply", { id: req.id, status, body });
    const path = req.path.replace(/^\/hooks\//, "").replace(/\/+$/, "");
    const route = routes.get(path);
    const a = route && active.get(route.workflow);
    const n = a?.workflow.nodes.find((x) => x.id === route!.node);
    if (!route || !a || !n) return reply(404, { ok: false, error: "No webhook here" });
    const config = (n.config ?? {}) as Record<string, JsonValue>;
    const method = text(config, "method", "POST").toUpperCase();
    if (method !== "ANY" && method !== req.method) return reply(405, { ok: false, error: `This webhook takes ${method}` });
    const secret = text(config, "secret");
    if (secret && req.headers["x-webhook-secret"] !== secret) return reply(401, { ok: false, error: "Missing or wrong X-Webhook-Secret" });
    let body: JsonValue = req.body || null;
    try {
      body = req.body ? JSON.parse(req.body) : null;
    } catch {
      /* text */
    }
    const { "x-webhook-secret": _, ...headers } = req.headers;
    const input = { method: req.method, path: `/hooks/${path}`, headers, query: req.query, body, receivedAt: new Date().toISOString() };
    const runId = await fire(route.workflow, route.node, input, `${req.method} /hooks/${path}`);
    const status = Number(config.responseStatus) || 202;
    const custom = text(config, "responseBody").trim();
    reply(status, custom ? custom.replaceAll("{{ runId }}", runId) : { ok: true, runId });
  });

  // Turn back on what was on before a reload.
  void (async () => {
    for (const id of enabledIds()) {
      try {
        start(await deps.loadWorkflow(id));
      } catch {
        /* removed since */
      }
    }
  })();

  return {
    finished,
    async enable(id: string): Promise<WorkflowTriggers> {
      const wf = await deps.loadWorkflow(id);
      // As the desktop hub does: a schedule that can't be read never fires,
      // so don't let it look live.
      const unreadable = wf.nodes
        .filter((n) => n.kind === "trigger.schedule")
        .flatMap((n) => {
          const config = (n.config ?? {}) as Record<string, JsonValue>;
          try {
            parseCron(text(config, "cron"));
            return [];
          } catch (e) {
            return [`${n.label || "Schedule"}: ${(e as Error).message}`];
          }
        });
      if (unreadable.length) throw new Error(`Fix the schedule before turning triggers on. ${unreadable.join("\n")}`);
      const status = start(wf);
      saveEnabled([...enabledIds(), id]);
      return status;
    },
    async disable(id: string): Promise<WorkflowTriggers> {
      stop(id);
      saveEnabled(enabledIds().filter((x) => x !== id));
      emit(off(id));
      return off(id);
    },
    /** A saved edit: runs use the new graph from now on. */
    update(wf: Workflow) {
      const a = active.get(wf.id);
      if (!a) return;
      try {
        start(wf, a.status);
      } catch {
        stop(wf.id);
        saveEnabled(enabledIds().filter((x) => x !== wf.id));
        emit(off(wf.id));
      }
    },
    isEnabled: (id: string) => enabledIds().includes(id),
    async statuses(): Promise<WorkflowTriggers[]> {
      return [...active.values()].map((a) => structuredClone(a.status));
    },
    async preview(workflowId: string, kind: string, config: Record<string, JsonValue>): Promise<TriggerPreview> {
      try {
        if (kind === "trigger.schedule") {
          const next = upcoming(text(config, "cron"), text(config, "timezone", "local"), Date.now());
          return next.length ? { nextRuns: next } : { nextRuns: [], error: "This expression never matches" };
        }
        if (kind === "trigger.webhook") return { nextRuns: [], url: hookUrl(hookPath(text(config, "path"), workflowId)) };
        if (kind === "trigger.form") return { nextRuns: [], url: formUrl(hookPath(text(config, "path"), workflowId)) };
        if (kind === "trigger.file_watch") return { nextRuns: [], folder: text(config, "folder") };
      } catch (e) {
        return { nextRuns: [], error: (e as Error).message };
      }
      return { nextRuns: [] };
    },
    async settings(): Promise<TriggerSettings> {
      try {
        return { webhookPort: 8787, ...JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}") };
      } catch {
        return { webhookPort: 8787 };
      }
    },
    async saveSettings(s: TriggerSettings) {
      localStorage.setItem(SETTINGS_KEY, JSON.stringify(s));
    },
    listen(l: Listener) {
      listeners.add(l);
      return () => void listeners.delete(l);
    },
    /** For scripted checks in the dev build. */
    fire,
  };
}

export type TriggerHubSim = ReturnType<typeof createTriggerHub>;
