import { CATEGORY_LABELS, type NodeDescriptor } from "./types";

export function nodeSearchKeywords(node: NodeDescriptor): string[] {
  const keywords = [node.description, CATEGORY_LABELS[node.category]];
  if (node.icon === "mail") keywords.push("email", "mail");
  return keywords;
}
