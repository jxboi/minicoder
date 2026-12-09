import type { ReactNode } from "react";
import { ChevronRight, Database, FileText } from "lucide-react";
import type { OpenWait } from "../lib/types";
import { useWaits, waitId } from "../store/waits";

export function isNotionDestinationWait(w: OpenWait) {
  const key = w.wait.key.slice(w.wait.key.lastIndexOf("/") + 1);
  return w.wait.kind === "approval" && key.startsWith("notion-write:destination:");
}

export function NotionDestinationChoices({ w, children }: { w: OpenWait; children?: ReactNode }) {
  const busy = useWaits((s) => !!s.busy[waitId(w)]);
  const choices = w.wait.options.filter((option) => option !== "Cancel").map((option) => {
    const [, name, kind, id] = /^(.*) · (Page|Database) · ([0-9a-f]{32})$/s.exec(option) ?? [];
    return { option, name: name ?? option, kind, id };
  });
  const counts = new Map<string, number>();
  for (const { name, kind } of choices) {
    const label = `${name} · ${kind}`;
    counts.set(label, (counts.get(label) ?? 0) + 1);
  }
  const answer = (choice: string) => void useWaits.getState().answer(w, choice);
  return (
    <div className="mt-1 grid min-w-0 gap-2">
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
                onClick={() => answer(option)}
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
        <button type="button" className="routine-quiet ml-auto" disabled={busy} onClick={() => answer("Cancel")}>
          Cancel
        </button>
      </div>
    </div>
  );
}
