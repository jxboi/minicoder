// Mirrors `flow_core::NodeDescriptor` (serde camelCase).
export type NodeCategory = "trigger" | "ai" | "logic" | "data" | "output";

export interface NodeDescriptor {
  kind: string;
  label: string;
  category: NodeCategory;
  description: string;
  icon: string;
}

export const CATEGORY_LABELS: Record<NodeCategory, string> = {
  trigger: "Triggers",
  ai: "AI",
  logic: "Logic",
  data: "Data",
  output: "Output",
};

export const CATEGORY_ORDER: NodeCategory[] = ["trigger", "ai", "logic", "data", "output"];
