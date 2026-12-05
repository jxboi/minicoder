import { defaultFilter } from "cmdk";
import { CATEGORY_LABELS, CATEGORY_ORDER, type NodeDescriptor } from "./types";

export function nodeSearchKeywords(node: NodeDescriptor): string[] {
  const keywords = [node.description, CATEGORY_LABELS[node.category]];
  if (node.icon === "mail") keywords.push("email", "mail");
  return keywords;
}

const norm = (s: string) => s.trim().toLowerCase().replace(/\s+/g, " ");

/** How well `node` matches `query`: a match on the node's own name always
 * beats one found only in its description or category, so typing a node's
 * exact name puts that node first. 0 means no match. */
export function nodeSearchScore(node: NodeDescriptor, query: string): number {
  const q = norm(query);
  if (!q) return 1;
  const label = norm(node.label);
  if (label === q) return 4;
  if (label.startsWith(q)) return 3;
  const inLabel = defaultFilter(label, q);
  if (inLabel > 0) return 2 + inLabel;
  return defaultFilter(`${label} ${node.kind}`, q, nodeSearchKeywords(node));
}

/** The nodes that match `query`, best first; ties keep catalog category order. */
export function rankNodes(nodes: NodeDescriptor[], query: string): NodeDescriptor[] {
  const order = (n: NodeDescriptor) => CATEGORY_ORDER.indexOf(n.category);
  return nodes
    .map((node, i) => ({ node, i, score: nodeSearchScore(node, query) }))
    .filter((r) => r.score > 0)
    .sort((a, b) => b.score - a.score || order(a.node) - order(b.node) || a.i - b.i)
    .map((r) => r.node);
}
