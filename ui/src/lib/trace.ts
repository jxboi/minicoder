// Mirrors `flow_engine::Recorder`: folds a run's events into a RunRecord.
// The desktop app records in Rust; the browser dev build uses this.
import type { JsonValue, NodeTrace, RunEvent, RunRecord, RunSummary, RunTrigger, Workflow } from "./types";
import { notionWriteOutcomeFromNodes } from "./notion-outcome";

const blank = (): NodeTrace => ({ status: "skipped", retries: 0, logs: [], tokens: "" });

export class Recorder {
  private record: RunRecord;
  private t0 = performance.now();

  constructor(workflow: Workflow, input: JsonValue, fromNode: string | null, trigger?: RunTrigger) {
    this.record = {
      id: "",
      workflowId: workflow.id,
      startedAt: Date.now(),
      durationMs: 0,
      status: "cancelled",
      input,
      workflow: structuredClone(workflow),
      nodes: {},
      waits: [],
    };
    if (fromNode) this.record.fromNode = fromNode;
    if (trigger) this.record.trigger = trigger;
  }

  private node(id: string): NodeTrace {
    return (this.record.nodes[id] ??= blank());
  }

  apply(e: RunEvent) {
    const now = Math.round(performance.now() - this.t0);
    switch (e.type) {
      case "runStarted":
        this.record.id = e.runId;
        for (const id of e.nodes) this.node(id);
        break;
      case "nodeStarted": {
        const n = this.node(e.node);
        n.startedMs ??= now;
        if (e.iteration === undefined || !n.inputs) n.inputs = e.inputs;
        break;
      }
      case "nodeToken":
        this.node(e.node).tokens += e.text;
        break;
      case "nodeLog": {
        const n = this.node(e.node);
        if (n.logs.length < 500) n.logs.push(e.line);
        break;
      }
      case "nodeUsage": {
        const n = this.node(e.node);
        const u = (n.usage ??= { model: "", inputTokens: 0, outputTokens: 0, calls: 0 });
        u.model = e.model;
        u.inputTokens += e.inputTokens;
        u.outputTokens += e.outputTokens;
        u.calls += 1;
        break;
      }
      case "nodeOutput":
        if (e.iteration === undefined) this.node(e.node).outputs = e.outputs;
        break;
      case "nodeError": {
        const n = this.node(e.node);
        if (e.willRetry) n.retries += 1;
        else n.error = e.message;
        break;
      }
      case "nodeFinished": {
        if (e.iteration !== undefined && e.iterations === undefined) break;
        const n = this.node(e.node);
        n.status = e.status;
        n.durationMs = e.durationMs;
        n.reason = e.reason;
        n.iterations = e.iterations;
        n.origin = e.origin;
        break;
      }
      case "nodeWaiting":
        this.node(e.node).status = "waiting";
        this.record.waits = [...this.record.waits.filter((w) => w.key !== e.wait.key), e.wait];
        break;
      case "nodeResumed":
        this.record.waits = this.record.waits.filter((w) => w.key !== e.key);
        break;
      case "runFinished":
        Object.assign(this.record, { id: e.runId, status: e.status, durationMs: e.durationMs, error: e.error });
        this.record.waits = [];
        for (const n of Object.values(this.record.nodes)) {
          const cutOff = e.status === "cancelled" && n.startedMs !== undefined && n.durationMs === undefined;
          if (n.status === "waiting" || cutOff) n.status = "cancelled";
        }
        break;
    }
  }

  /** The run so far, as `waiting` while a wait is open, else `running`. */
  checkpoint(): RunRecord {
    const r = structuredClone(this.record);
    r.status = r.waits.length ? "waiting" : "running";
    r.durationMs = Math.round(performance.now() - this.t0);
    return r;
  }

  finish(): RunRecord {
    return this.record;
  }
}

export const totalTokens = (nodes: Record<string, NodeTrace | { usage?: NodeTrace["usage"] }>) =>
  Object.values(nodes).reduce((sum, n) => sum + (n.usage ? n.usage.inputTokens + n.usage.outputTokens : 0), 0);

export function summarize(r: RunRecord): RunSummary {
  const outcome = notionWriteOutcomeFromNodes(r.workflow.nodes, r.nodes);
  return {
    id: r.id,
    workflowId: r.workflowId,
    startedAt: r.startedAt,
    durationMs: r.durationMs,
    status: r.status,
    error: r.error,
    input: r.input,
    fromNode: r.fromNode,
    tokens: totalTokens(r.nodes),
    ...(r.trigger ? { trigger: r.trigger } : {}),
    ...(outcome ? { outcome } : {}),
  };
}
