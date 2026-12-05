/** The mail service a link opens: `Gmail` for a thread on
 * mail.google.com, else `Outlook`. Review items and drafts keep only the
 * link, so this is how they name where the message lives. */
export function mailService(link: string | null | undefined): "Gmail" | "Outlook" {
  try {
    return link && new URL(link).hostname === "mail.google.com" ? "Gmail" : "Outlook";
  } catch {
    return "Outlook";
  }
}
