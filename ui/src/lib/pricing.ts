// Rough list prices in USD per million tokens, to show what a run cost.
// Estimates only: providers change prices and OpenRouter adds its margin.
import type { TokenUsage } from "./types";

const PRICES: [RegExp, input: number, output: number][] = [
  [/opus/i, 15, 75],
  [/sonnet/i, 3, 15],
  [/haiku/i, 1, 5],
  [/gpt-5(\.\d+)?-mini|gpt-4o-mini|gpt-4\.1-mini/i, 0.25, 2],
  [/gpt-5(\.\d+)?-nano|gpt-4\.1-nano/i, 0.05, 0.4],
  [/gpt-5|o3\b/i, 1.25, 10],
  [/gpt-4o|gpt-4\.1/i, 2.5, 10],
  [/gemini.*flash/i, 0.3, 2.5],
  [/gemini/i, 1.25, 10],
  // Local models (Ollama ids look like `llama3.2`, `qwen2.5:7b`).
  [/^(llama|qwen|mistral|phi|gemma|deepseek-r1)[\w.:-]*$/i, 0, 0],
];

/** Estimated cost of `usage`, or null when the model's price is unknown. */
export function estimateCost(usage: TokenUsage | undefined): number | null {
  if (!usage) return null;
  const row = PRICES.find(([re]) => re.test(usage.model));
  if (!row) return null;
  return (usage.inputTokens * row[1] + usage.outputTokens * row[2]) / 1_000_000;
}

export function formatCost(usd: number): string {
  if (usd === 0) return "$0";
  if (usd < 0.0001) return "<$0.0001";
  if (usd < 0.01) return `$${usd.toFixed(4)}`;
  return `$${usd.toFixed(usd < 1 ? 3 : 2)}`;
}

export function formatTokens(n: number): string {
  return n < 1000 ? `${n}` : n < 100_000 ? `${(n / 1000).toFixed(1)}k` : `${Math.round(n / 1000)}k`;
}
