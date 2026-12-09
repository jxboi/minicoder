import type { JsonValue, NodeTrace, WireNode } from "./types";
import type { NodeRun } from "../store/run";

export const NOTION_CREATE_KIND = "output.notion_create_page";
export const NOTION_UPDATE_KIND = "output.notion_update_page";
export const NOTION_WRITE_APPROVED_LOG = "Approved Notion write.";
export const NOTION_DESTINATION_CANCELLED_LOG =
  "Destination selection cancelled. Nothing was written to Notion.";

export type NotionOutcomeTone = "ok" | "muted" | "danger";

export function isNotionWriteKind(kind: string): boolean {
  return kind === NOTION_CREATE_KIND || kind === NOTION_UPDATE_KIND;
}

/** Plain-language outcome for a single Notion write node trace (#231). */
export function notionWriteNodeOutcome(
  kind: string,
  run?: Pick<NodeRun | NodeTrace, "status" | "outputs" | "error" | "logs">,
): string | undefined {
  if (!isNotionWriteKind(kind) || !run) return undefined;
  const isCreate = kind === NOTION_CREATE_KIND;
  if (run.status === "done") {
    const out = run.outputs?.out as { status?: JsonValue } | undefined;
    const status = out && typeof out === "object" && !Array.isArray(out) ? out.status : undefined;
    if (status === "written") {
      return isCreate ? "Approved · Notion page created" : "Approved · Notion page updated";
    }
    if (status === "rejected") {
      return run.logs?.includes(NOTION_DESTINATION_CANCELLED_LOG)
        ? "Cancelled · nothing was written"
        : "Rejected · nothing was written";
    }
    return undefined;
  }
  if (run.status === "failed") {
    if (!run.logs?.includes(NOTION_WRITE_APPROVED_LOG)) return undefined;
    if (typeof run.error === "string" && run.error.includes("delivery is uncertain")) {
      return "Approved · delivery uncertain";
    }
    return "Approved · write failed";
  }
  return undefined;
}

/** Summarizes Notion write approval outcomes across a run's graph (#231). */
export function notionWriteOutcomeFromNodes(
  graphNodes: Pick<WireNode, "id" | "kind" | "label">[],
  nodeRuns: Record<string, Pick<NodeRun | NodeTrace, "status" | "outputs" | "error" | "logs"> | undefined>,
): string | undefined {
  const outcomes: { label: string; outcome: string }[] = [];
  for (const node of graphNodes) {
    if (!isNotionWriteKind(node.kind)) continue;
    const outcome = notionWriteNodeOutcome(node.kind, nodeRuns[node.id]);
    if (!outcome) continue;
    const label =
      node.label?.trim() ||
      (node.kind === NOTION_CREATE_KIND ? "Create Notion page" : "Update Notion page");
    outcomes.push({ label, outcome });
  }
  if (outcomes.length === 0) return undefined;
  if (outcomes.length === 1) return outcomes[0].outcome;
  if (outcomes.every((entry) => entry.outcome === outcomes[0].outcome)) return outcomes[0].outcome;
  return outcomes.map((entry) => `${entry.label}: ${entry.outcome}`).join("; ");
}

export function notionOutcomeTone(outcome: string): NotionOutcomeTone {
  if (outcome.includes("write failed") || outcome.includes("delivery uncertain")) return "danger";
  if (outcome.includes("Notion page created") || outcome.includes("Notion page updated")) return "ok";
  return "muted";
}
