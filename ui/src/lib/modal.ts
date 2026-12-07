import type { KeyboardEvent } from "react";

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

export function handleDialogKey(e: KeyboardEvent<HTMLDialogElement>) {
  if (e.key === "Escape") {
    e.stopPropagation();
    return;
  }
  if (e.key !== "Tab") return;

  const controls = [...e.currentTarget.querySelectorAll<HTMLElement>(
    "button, input, select, textarea, a[href], [tabindex]",
  )].filter((control) =>
    control.tabIndex >= 0 && !control.matches(":disabled") && control.getClientRects().length > 0,
  );
  const first = controls[0];
  const last = controls.at(-1);
  if (!first || !last) return;

  // A native modal makes the app inert, but Tab can still reach browser chrome.
  const active = document.activeElement;
  if (e.shiftKey && active === first) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && active === last) {
    e.preventDefault();
    first.focus();
  }
}
