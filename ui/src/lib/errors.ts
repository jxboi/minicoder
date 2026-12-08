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
