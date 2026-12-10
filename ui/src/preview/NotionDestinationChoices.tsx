import type { ReactNode } from "react";
import { ChevronRight, Database, FileText } from "lucide-react";
import type { OpenWait } from "../lib/types";
import { useWaits, waitId } from "../store/waits";

function waitKeySuffix(w: OpenWait) {
  return w.wait.key.slice(w.wait.key.lastIndexOf("/") + 1);
}

export function isNotionDestinationWait(w: OpenWait) {
  return w.wait.kind === "approval" && waitKeySuffix(w).startsWith("notion-write:destination:");
}

export function isNotionWriteApprovalWait(w: OpenWait) {
  const key = waitKeySuffix(w);
  return w.wait.kind === "approval" && key.startsWith("notion-write:") && !key.startsWith("notion-write:destination:");
}

export function notionWriteActionLabel(w: OpenWait): string {
  return w.wait.message.startsWith("Update Notion page ") ? "Approve and update page" : "Approve and create page";
}

export function waitOptionLabel(w: OpenWait, option: string): string {
  if (option === "Approve" && isNotionWriteApprovalWait(w)) return notionWriteActionLabel(w);
  return option;
}

/** The one option an approval may emphasise: an affirmative "Approve…"
 * choice, wherever it sits in the list. Order alone never makes a choice
 * primary, so "Reject, Approve" doesn't style Reject as the yes, and
 * custom choices with no Approve all stay neutral (#272). */
export function primaryWaitOption(options: string[]): string | undefined {
  return options.find((o) => /^approve\b/i.test(o.trim()));
}

export function NotionDestinationChoices({ w, children }: { w: OpenWait; children?: ReactNode }) {
  const busy = useWaits((s) => !!s.busy[waitId(w)]);
  return (
    <NotionDestinationChoicesView
      w={w}
      busy={busy}
      onAnswer={(choice) => void useWaits.getState().answer(w, choice)}
    >
      {children}
    </NotionDestinationChoicesView>
  );
}

export function NotionDestinationChoicesView({
  w,
  busy,
  onAnswer,
  children,
}: {
  w: OpenWait;
  busy: boolean;
  onAnswer: (choice: string) => void;
  children?: ReactNode;
}) {
  const choices = w.wait.options.filter((option) => option !== "Cancel").map((option) => {
    const [, name, kind, id] = /^(.*) · (Page|Database) · ([0-9a-f]{32})$/s.exec(option) ?? [];
    return { option, name: name ?? option, kind, id };
  });
  const counts = new Map<string, number>();
  for (const { name, kind } of choices) {
    const label = `${name} · ${kind}`;
    counts.set(label, (counts.get(label) ?? 0) + 1);
  }
  const mentionsNextReview = /review the write/i.test(w.wait.message);
  return (
    <div className="mt-1 grid min-w-0 gap-2">
      {!mentionsNextReview && <p className="text-[11.5px] text-muted">You'll review the write next.</p>}
      <ul aria-label="Notion destinations" className="grid min-w-0 gap-1">
        {choices.map(({ option, name, kind, id }) => {
          const Icon = kind === "Database" ? Database : FileText;
          const duplicate = (counts.get(`${name} · ${kind}`) ?? 0) > 1;
          return (
            <li key={option} className="min-w-0">
              <button
                type="button"
                className="grid w-full grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-2 rounded-md border border-line px-2.5 py-2 text-left hover:bg-hover disabled:opacity-55"
                disabled={busy}
                onClick={() => onAnswer(option)}
              >
                <Icon size={14} className="text-subtle" />
                <span className="grid gap-0.5 [overflow-wrap:anywhere]">
                  <span className="text-[12px] font-medium">{name}</span>
                  {kind && <span className="text-[11px] text-subtle">{kind}{duplicate && id ? ` · ${id}` : ""}</span>}
                </span>
                <ChevronRight size={14} className="text-subtle" />
              </button>
            </li>
          );
        })}
      </ul>
      <div className="flex flex-wrap items-center justify-between gap-2">
        {children}
        <button type="button" className="routine-quiet ml-auto" disabled={busy} onClick={() => onAnswer("Cancel")}>
          Cancel
        </button>
      </div>
    </div>
  );
}
