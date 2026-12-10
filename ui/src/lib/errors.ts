/** Turns an arbitrary thrown value (string, Error, parsed HTTP JSON body) into
 * a non-empty message safe to display in error banners and empty states. */
export function errorMessage(e: unknown, fallback = "Request failed."): string {
  if (typeof e === "string") return e.trim() || fallback;
  if (e instanceof Error) return e.message.trim() || fallback;
  if (e && typeof e === "object") {
    const record = e as { message?: unknown; error?: unknown };
    const msg = typeof record.message === "string" ? record.message : typeof record.error === "string" ? record.error : null;
    if (msg?.trim()) return msg.trim();
  }
  const text = String(e ?? "").trim();
  return text && text !== "[object Object]" ? text : fallback;
}

/** The message when Notion turns down a pasted token (#287). */
export const NOTION_TOKEN_REFUSED =
  "Notion didn't accept this token. Copy a fresh token from your Notion integration's Configuration tab, paste it here, and try again.";

/** What Connect Notion and Replace token show when checking a token fails.
 * A refused token (Notion's 401) gets one message and the retry step; Notion's
 * own answer is returned as `detail` for an optional Diagnostics line, with
 * anything shaped like a token masked. A timeout, a network failure or a
 * token that isn't an integration's keeps its own message. */
export function notionTokenError(e: unknown): { message: string; detail: string | null } {
  const raw = errorMessage(e, "Couldn't check the token.");
  if (!/Notion refused this token/i.test(raw)) return { message: raw, detail: null };
  const inner = raw.match(/\((Notion answered[\s\S]*)\)\s*$/)?.[1] ?? raw;
  return { message: NOTION_TOKEN_REFUSED, detail: maskTokens(inner) };
}

/** Masks Notion token shapes (`ntn_…`, `secret_…`) in text shown to people. */
export function maskTokens(text: string): string {
  return text.replace(/\b(ntn|secret)_[A-Za-z0-9]+/g, "$1_…");
}

/** The message shown when the picked file isn't a workflow file at all. */
export const WRONG_WORKFLOW_FILE =
  "This isn't a Minicoder workflow file. Choose the .minicoder file exported from Minicoder.";

/** What to show when importing a workflow file fails (#286). A file that
 * isn't JSON, or is JSON without the bundle marker, gets one plain message
 * and the step to take; the parse details are returned as `detail` for the
 * console, not the toast. Other failures (a newer bundle version, a damaged
 * bundle, the server) keep their own message. */
export function importErrorMessage(e: unknown): { message: string; detail: string | null } {
  const raw = errorMessage(e, "Import failed.");
  if (/isn't a Minicoder bundle/i.test(raw)) return { message: WRONG_WORKFLOW_FILE, detail: raw };
  return { message: `Couldn't import: ${raw}`, detail: null };
}
