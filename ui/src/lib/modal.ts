/** Whether a modal dialog is open: a `role="dialog"` marked `aria-modal`,
 * or a `<dialog>` opened with `showModal()`. Global shortcuts that act on
 * the workflow behind it (Run, Stop, editing) stay off while one is. */
export function modalOpen(doc: Pick<Document, "querySelector"> = document): boolean {
  if (doc.querySelector('[aria-modal="true"]')) return true;
  try {
    return !!doc.querySelector("dialog:modal");
  } catch {
    // `:modal` is unsupported: a showModal() dialog is still `[open]`.
    return !!doc.querySelector("dialog[open]");
  }
}
