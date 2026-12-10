import { useState } from "react";
import { ClipboardPen, Copy, ExternalLink, Link2, UserCheck, Webhook } from "lucide-react";
import type { OpenWait } from "../lib/types";
import { usePreview } from "../store/preview";
import { useRun } from "../store/run";
import { toast } from "../store/toast";
import { useWaits, waitId } from "../store/waits";
import { useWorkflows } from "../store/workflows";
import { useRelativeTime } from "./History";
import { AnswerFields } from "./AnswerFields";
import { isNotionDestinationWait, NotionDestinationChoicesView, primaryWaitOption, waitOptionLabel } from "./NotionDestinationChoices";

/** What this workflow's runs are paused on: approvals and Wait for answers
 * nodes to answer here (or with their link), and webhook waits with the
 * URL that resumes them. */
export function Waits() {
  const workflowId = useWorkflows((s) => s.currentId);
  const liveRun = useRun((s) => s.runId);
  const list = useWaits((s) => s.list);
  const shown = list.filter((w) => w.workflowId === workflowId || (liveRun && w.runId === liveRun));
  if (!shown.length) return null;
  return (
    <div className="waits">
      {shown.map((w) => (
        <WaitCard key={waitId(w)} w={w} />
      ))}
    </div>
  );
}

function copy(text: string, what: string) {
  void navigator.clipboard?.writeText(text).then(
    () => toast(`Copied the ${what}`),
    () => toast(`Couldn't copy the ${what}`),
  );
}

function WaitCard({ w }: { w: OpenWait }) {
  const busy = useWaits((s) => !!s.busy[waitId(w)]);
  const shownRun = usePreview((s) => s.opened?.record.id ?? null);
  const liveRun = useRun((s) => s.runId);
  const runs = usePreview((s) => s.runs);
  const since = useRelativeTime(w.wait.since);
  const isShown = (shownRun ?? liveRun) === w.runId;
  const index = runs.findIndex((r) => r.id === w.runId);
  const number = index >= 0 ? runs.length - index : null;

  return (
    <WaitCardView
      w={w}
      busy={busy}
      since={since}
      number={number}
      isShown={isShown}
      onOpenRun={() => void usePreview.getState().open(w.runId)}
      onAnswer={(choice, comment) => void useWaits.getState().answer(w, choice, comment)}
      onCopy={copy}
    />
  );
}

export function WaitCardView({
  w,
  busy,
  since,
  number,
  isShown,
  onOpenRun,
  onAnswer,
  onCopy,
}: {
  w: OpenWait;
  busy: boolean;
  since: string;
  number: number | null;
  isShown: boolean;
  onOpenRun: () => void;
  onAnswer: (choice: string, comment?: string) => void;
  onCopy?: (text: string, what: string) => void;
}) {
  const [comment, setComment] = useState("");
  const approval = w.wait.kind === "approval";
  const primary = primaryWaitOption(w.wait.options);
  const destination = isNotionDestinationWait(w);
  const form = w.wait.kind === "form";
  const deadline = w.wait.deadline
    ? new Date(w.wait.deadline).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })
    : null;

  return (
    <section className="wait-card" data-kind={w.wait.kind}>
      <header className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[12px]">
        {approval ? (
          <UserCheck size={13} className="text-[var(--cat-logic)]" />
        ) : form ? (
          <ClipboardPen size={13} className="text-[var(--cat-logic)]" />
        ) : (
          <Webhook size={13} className="text-[var(--cat-logic)]" />
        )}
        <span className="font-medium">
          {destination
            ? "Choose destination"
            : approval
              ? "Waiting for your approval"
              : form
                ? w.wait.miniApp
                  ? `Ask with ${w.wait.miniApp.name}`
                  : "Waiting for your answers"
                : "Waiting for a webhook"}
        </span>
        <span className="text-subtle">
          {number ? `Run #${number} · ` : ""}
          {since}
          {deadline && ` · gives up ${deadline}`}
        </span>
        <span className="flex-1" />
        {!isShown && (
          <button className="btn h-6 text-[11.5px]" onClick={onOpenRun} title="Show this run">
            <ExternalLink size={11} /> Open run
          </button>
        )}
      </header>
      <p className="wait-message">{w.wait.message}</p>
      {form ? (
        <AnswerFields w={w} idPrefix="wait" />
      ) : destination ? (
        <NotionDestinationChoicesView w={w} busy={busy} onAnswer={(choice) => onAnswer(choice)} />
      ) : approval ? (
        <>
          <textarea
            className="wait-comment"
            rows={1}
            placeholder="Comment (optional)"
            value={comment}
            onChange={(e) => setComment(e.target.value)}
          />
          <div className="flex flex-wrap items-center gap-1.5">
            {w.wait.options.map((o) => (
              <button
                key={o}
                disabled={busy}
                className={o === primary ? "btn-primary h-7" : "btn h-7"}
                data-choice={o}
                onClick={() => onAnswer(o, comment)}
              >
                {waitOptionLabel(w, o)}
              </button>
            ))}
            <span className="flex-1" />
            {w.link && (
              <button className="btn h-7 text-[11.5px]" onClick={() => onCopy?.(w.link!, "approval link")} title={w.link}>
                <Link2 size={11} /> Copy approval link
              </button>
            )}
          </div>
        </>
      ) : (
        <div className="flex items-center gap-1.5 text-[11.5px]">
          {w.url ? (
            <>
              <code className="wait-url" title="POST (or GET) here to resume the run; the request becomes the node's output">
                {w.url}
              </code>
              <button className="btn h-7" onClick={() => onCopy?.(w.url!, "URL")} title="Copy the URL">
                <Copy size={11} />
              </button>
            </>
          ) : (
            <span className="text-muted">The webhook server isn't listening yet, so there's no URL to call.</span>
          )}
        </div>
      )}
    </section>
  );
}
