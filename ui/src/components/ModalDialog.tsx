import { useLayoutEffect, useRef, type ReactNode } from "react";
import clsx from "clsx";
import { focusableControls, handleDialogKey, modalOpen } from "../lib/modal";

/** Native modal `<dialog>` with trapped Tab/Shift+Tab focus, Escape cancel,
 * backdrop click dismissal, and focus restoration to its opener. */
export function ModalDialog({
  label,
  width,
  className,
  fallbackFocus = "[data-workflow-active] button, .mini-app-item[data-active], .mini-app-list button, main button",
  onClose,
  children,
}: {
  label: string;
  width: number;
  className?: string;
  fallbackFocus?: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);

  useLayoutEffect(() => {
    const element = dialog.current;
    if (!element) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    element.showModal();
    const preferred = element.querySelector<HTMLElement>("[data-modal-initial]");
    if (preferred && !preferred.matches(":disabled") && preferred.getClientRects().length > 0) {
      preferred.focus();
    } else if (!element.contains(document.activeElement) || document.activeElement === element) {
      focusableControls(element)[0]?.focus();
    }
    return () => {
      if (element.open) element.close();
      if (!modalOpen()) {
        if (previous?.isConnected && previous !== document.body) {
          previous.focus({ preventScroll: true });
        } else {
          document.querySelector<HTMLElement>(fallbackFocus)?.focus({ preventScroll: true });
        }
      }
    };
  }, [fallbackFocus]);

  return (
    <dialog
      ref={dialog}
      aria-label={label}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onKeyDown={handleDialogKey}
      onMouseDown={(e) => {
        if (e.target !== e.currentTarget) return;
        e.preventDefault();
        onClose();
      }}
      style={{ width }}
      className={clsx(
        "pop-in m-auto max-h-[calc(100vh-48px)] max-w-[calc(100vw-48px)] flex-col overflow-hidden rounded-xl border border-line bg-surface text-text shadow-pop open:flex backdrop:bg-[var(--overlay)]",
        className,
      )}
    >
      {children}
    </dialog>
  );
}
