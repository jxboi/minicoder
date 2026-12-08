import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useReactFlow } from "@xyflow/react";
import clsx from "clsx";
import {
  ArrowUp,
  Check,
  CircleAlert,
  KeyRound,
  LayoutTemplate,
  Loader2,
  MessageCircleQuestionMark,
  Minus,
  Plus,
  RefreshCw,
  Settings2,
  TriangleAlert,
  Sparkles,
  Wand2,
  X,
} from "lucide-react";
import { PROVIDER_LABELS } from "../lib/ipc";
import type { ChangeItem, CopilotError, Progress } from "../lib/types";
import { useAi } from "../store/ai";
import { useBundles } from "../store/bundles";
import { staleReview, useCopilot, useCopilotMissingKey, useIssues, type Job } from "../store/copilot";
import { useGraph, type FlowEdge, type FlowNode } from "../store/graph";

const EXAMPLES: Record<"describe" | "edit", string[]> = {
  describe: [
    "Every morning, summarize the top Hacker News stories by topic",
    "Triage a support email and page me if it's urgent",
    "Summarize a web page from a URL",
  ],
  edit: ["Add a retry and send failures to a file", "Summarize the result before showing it", "Notify me when it finishes"],
};

/** Fit the whole graph once React Flow has measured new nodes. */
export function useFitSoon() {
  const rf = useReactFlow<FlowNode, FlowEdge>();
  return (delay = 60) =>
    setTimeout(
      () =>
        requestAnimationFrame(() => {
          // Leave room for the review panel at the bottom when it's up.
          const panel = document.querySelector(".copilot-dock .copilot-panel")?.getBoundingClientRect().height ?? 40;
          void rf.fitView({ duration: 360, maxZoom: 1, padding: { top: "48px", left: "48px", right: "48px", bottom: `${panel + 40}px` } });
        }),
      delay,
    );
}

function stageText(job: Job, p: Progress | null): ReactNode {
  if (!p) return job === "describe" ? "Designing your workflow…" : job === "fix" ? "Reading the errors…" : "Reading your workflow…";
  switch (p.stage) {
    case "drafting": {
      const what = job === "describe" ? "Drafting nodes and connections" : "Planning changes";
      const k = p.chars >= 1000 ? `${(p.chars / 1000).toFixed(1)}k` : `${p.chars}`;
      return (
        <>
          {p.attempt > 1 ? "Second try: " : ""}
          {what}…{p.chars > 0 && <span className="ml-1.5 tabular-nums text-subtle">{k} chars</span>}
        </>
      );
    }
    case "validating":
      return "Checking against node schemas…";
    case "repairing":
      return `Fixing ${p.issues.length === 1 ? "1 problem" : `${p.issues.length} problems`} and trying again…`;
  }
}

export function MissingKeyCalloutView({
  provider,
  compact,
  onAddKey,
  onTryExample,
}: {
  provider: string;
  compact?: boolean;
  onAddKey: () => void;
  onTryExample?: () => void;
}) {
  if (compact) {
    return (
      <div className="key-callout">
        <KeyRound size={14} className="mt-px shrink-0" />
        <div className="flex-1">No {provider} API key.</div>
        <button type="button" onClick={onAddKey} className="key-callout-action">
          Add key
        </button>
      </div>
    );
  }
  return (
    <div className="key-callout" data-missing-key-callout>
      <KeyRound size={14} className="mt-px shrink-0" />
      <div className="min-w-0 flex-1">
        <p>
          <b className="font-medium">AI drafting is optional.</b> The copilot uses a provider key (an API token from your{" "}
          <b className="font-medium">{provider}</b> account, stored in your system keychain). You can build workflows yourself or start
          from a ready-made template with no key.
        </p>
        <div className="mt-2 flex flex-wrap items-center gap-2">
          <button type="button" onClick={onAddKey} className="key-callout-action">
            Add key
          </button>
          {onTryExample && (
            <button type="button" onClick={onTryExample} className="key-callout-action" data-try-example-no-ai>
              Try an example without AI
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

function MissingKeyCallout({ provider, compact }: { provider: string; compact?: boolean }) {
  return (
    <MissingKeyCalloutView
      provider={provider}
      compact={compact}
      onAddKey={() => useAi.getState().openSettings("ai")}
      onTryExample={() => {
        useCopilot.getState().close();
        void useBundles.getState().openGallery();
      }}
    />
  );
}

/** A copilot failure, with the way out when there is one. */
export function CopilotErrorView({ error, compact }: { error: CopilotError; compact?: boolean }) {
  if (error.kind === "missingKey") return <MissingKeyCallout provider={PROVIDER_LABELS[error.provider]} compact={compact} />;
  if (error.kind === "question")
    return (
      <div className="copilot-question" data-copilot-question>
        <MessageCircleQuestionMark size={14} className="mt-px shrink-0" />
        <div className="min-w-0 flex-1">
          <div>{error.message}</div>
          <div className="mt-1 text-[11.5px] text-muted">
            {/\?\s*$/.test(error.message) ? "Add your answer to the prompt and send it again." : "Change the request and send it again."}
          </div>
        </div>
      </div>
    );
  return (
    <div className="copilot-error">
      <CircleAlert size={14} className="mt-px shrink-0" />
      <div className="min-w-0 flex-1">
        <div>{error.message}</div>
        {error.kind === "invalid" && error.issues.length > 0 && (
          <ul className="mt-1.5 flex flex-col gap-0.5 text-[11.5px] text-muted">
            {error.issues.slice(0, 4).map((i) => (
              <li key={i} className="truncate" title={i}>
                · {i}
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

/** The prompt box: describe a new workflow, or change this one. */
export function CopilotComposer() {
  const { open, mode, text, busy, error } = useCopilot();
  const empty = useGraph((s) => s.nodes.length === 0);
  const missing = useCopilotMissingKey();
  const fit = useFitSoon();
  const ref = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (open) requestAnimationFrame(() => ref.current?.focus());
  }, [open, mode]);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 132)}px`;
  }, [text, open]);

  if (!open) return null;
  const s = useCopilot.getState();
  const submit = async () => {
    const result = await s.submit();
    if (result) fit(result === "draft" ? 80 : 40);
  };
  const editing = mode === "edit";

  return (
    <div className="copilot-dock">
      <div className="copilot-panel pop-up" onMouseDown={(e) => e.stopPropagation()}>
        <div className="flex items-center gap-1 px-2 pt-2">
          <div className="segmented">
            <button aria-pressed={!editing} onClick={() => s.setMode("describe")} disabled={!!busy}>
              New workflow
            </button>
            <button aria-pressed={editing} onClick={() => s.setMode("edit")} disabled={!!busy || empty} title={empty ? "Add some nodes first" : undefined}>
              Edit this one
            </button>
          </div>
          <span className="flex-1" />
          <kbd className="kbd">esc</kbd>
          <button className="icon-btn" onClick={s.close} title="Close (esc)">
            <X size={14} />
          </button>
        </div>
        <div className="relative px-3 pb-2 pt-1.5">
          <textarea
            ref={ref}
            rows={1}
            value={text}
            disabled={!!busy}
            spellCheck={false}
            onChange={(e) => s.setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                s.close();
              } else if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                void submit();
              }
            }}
            placeholder={editing ? "What should change? e.g. add a retry and send failures to a file" : "Describe a workflow, e.g. every morning summarize the top Hacker News stories"}
            className="copilot-input"
          />
        </div>

        {busy ? (
          <div className="copilot-status">
            <span className="copilot-spark">
              <Sparkles size={13} />
            </span>
            <span className="shimmer-text min-w-0 flex-1 truncate">{stageText(busy.job, busy.progress)}</span>
            <button className="text-[12px] text-subtle hover:text-text" onClick={s.cancel}>
              Cancel
            </button>
          </div>
        ) : error ? (
          <div className="px-3 pb-3">
            <CopilotErrorView error={error} />
          </div>
        ) : missing ? (
          <div className="px-3 pb-3">
            <MissingKeyCallout provider={PROVIDER_LABELS[missing]} />
          </div>
        ) : !text.trim() ? (
          <div className="flex flex-wrap gap-1.5 px-3 pb-3">
            {EXAMPLES[mode].map((ex) => (
              <button key={ex} className="chip" onClick={() => s.setText(ex)}>
                {ex}
              </button>
            ))}
          </div>
        ) : null}

        <div className="flex items-center gap-2 border-t border-line px-3 py-2 text-[11.5px] text-subtle">
          <Sparkles size={12} className="text-[var(--cat-ai)]" />
          <span className="flex-1 truncate">
            {editing ? "You'll review every change before it's applied." : empty ? "Builds on this empty canvas." : "Opens as a new workflow."}
          </span>
          <span className="hidden sm:inline">
            <kbd className="kbd">↵</kbd> to {editing ? "propose" : "generate"}
          </span>
          <button
            className="send-btn"
            disabled={!text.trim() || !!busy || !!missing}
            onClick={() => void submit()}
            title={editing ? "Propose changes" : "Generate workflow"}
          >
            {busy ? <Loader2 size={14} className="animate-spin" /> : <ArrowUp size={14} />}
          </button>
        </div>
      </div>
    </div>
  );
}

const CHANGE_ICON = { added: Plus, removed: Minus, changed: Wand2 } as const;

function ItemRow({ item }: { item: ChangeItem }) {
  const rf = useReactFlow<FlowNode, FlowEdge>();
  const target = item.node ?? item.edge;
  const Icon = CHANGE_ICON[item.change];
  return (
    <li
      className="diff-item"
      data-change={item.change}
      onMouseEnter={() => useCopilot.getState().setHover(target)}
      onMouseLeave={() => useCopilot.getState().setHover(null)}
      onClick={() => {
        if (item.node) void rf.fitView({ nodes: [{ id: item.node }], duration: 260, maxZoom: 1.1, padding: 0.6 });
      }}
    >
      <span className="diff-icon">
        <Icon size={11} strokeWidth={2.5} />
      </span>
      <div className="min-w-0 flex-1">
        <div className="truncate">{item.text}</div>
        {item.detail && (
          <div className="truncate font-mono text-[11px] text-subtle" title={item.detail}>
            {item.detail}
          </div>
        )}
      </div>
    </li>
  );
}

/** The proposed changes, while the canvas shows them highlighted. */
export function DiffReview() {
  const review = useCopilot((s) => s.review);
  const nodes = useGraph((s) => s.nodes);
  const [showNotes, setShowNotes] = useState(false);
  if (!review) return null;
  const p = review.proposal;
  const stale = staleReview(review, nodes);
  const setup = p.setup ?? [];
  const count = (c: ChangeItem["change"]) => p.items.filter((i) => i.change === c).length;
  const s = useCopilot.getState();

  return (
    <div className="copilot-dock">
      <div className="copilot-panel pop-up" onMouseDown={(e) => e.stopPropagation()}>
        <div className="flex items-start gap-2.5 px-3.5 pb-2 pt-3">
          <span className="copilot-spark mt-px">
            <Sparkles size={13} />
          </span>
          <div className="min-w-0 flex-1">
            <div className="font-medium">{p.summary}</div>
            <div className="mt-0.5 truncate text-[11.5px] text-subtle">
              {review.job === "fix" ? "Fix validation errors" : `“${review.prompt}”`}
            </div>
          </div>
          <div className="flex shrink-0 gap-1 pt-px">
            {count("added") > 0 && <span className="diff-count" data-change="added">+{count("added")}</span>}
            {count("changed") > 0 && <span className="diff-count" data-change="changed">~{count("changed")}</span>}
            {count("removed") > 0 && <span className="diff-count" data-change="removed">−{count("removed")}</span>}
          </div>
        </div>
        <ul className="max-h-[220px] overflow-y-auto px-1.5 pb-1.5">
          {p.items.map((item, i) => (
            <ItemRow key={i} item={item} />
          ))}
        </ul>
        {setup.length > 0 && (
          <div className="flex items-start gap-2 border-t border-line px-3.5 py-2 text-[12px]" data-review-setup>
            <Settings2 size={13} className="mt-0.5 shrink-0 text-[var(--cat-ai)]" />
            <div className="min-w-0">
              <div className="font-medium">Needs setup before it runs</div>
              <ul className="mt-0.5 flex flex-col gap-0.5 text-muted">
                {setup.map((l) => (
                  <li key={l}>{l}</li>
                ))}
              </ul>
            </div>
          </div>
        )}
        {stale.length > 0 && (
          <div className="copilot-warn flex items-start gap-2 border-t border-line px-3.5 py-2 text-[12px]" data-review-stale>
            <TriangleAlert size={13} className="mt-0.5 shrink-0" />
            <div className="min-w-0">
              <div className="font-medium">This proposal is out of date</div>
              <ul className="mt-0.5 flex flex-col gap-0.5">
                {stale.map((l) => (
                  <li key={l}>{l}</li>
                ))}
              </ul>
              <div className="mt-0.5">Accepting it would undo that. Ask again to build on the workflow as it is now.</div>
            </div>
          </div>
        )}
        {p.notes.length > 0 && (
          <div className="border-t border-line px-3.5 py-1.5 text-[11.5px] text-subtle">
            <button className="hover:text-text" onClick={() => setShowNotes(!showNotes)}>
              {p.notes.length} small {p.notes.length === 1 ? "fix" : "fixes"} applied to the model's reply {showNotes ? "▴" : "▾"}
            </button>
            {showNotes && (
              <ul className="mt-1 flex flex-col gap-0.5">
                {p.notes.map((n) => (
                  <li key={n}>· {n}</li>
                ))}
              </ul>
            )}
          </div>
        )}
        <div className="flex items-center gap-2 border-t border-line px-3 py-2">
          <span className="flex-1 text-[11.5px] text-subtle">
            {stale.length > 0 ? "Your changes are kept either way." : "Accepting is one undo step."}
          </span>
          <button className="btn h-[28px]" onClick={s.reject}>
            Reject <kbd className="kbd ml-0.5">esc</kbd>
          </button>
          {stale.length > 0 ? (
            <button className="btn-primary h-[28px] gap-1.5" onClick={() => void s.regenerate()} autoFocus>
              <RefreshCw size={13} /> Ask again
            </button>
          ) : (
            <button className="btn-primary h-[28px] gap-1.5" onClick={s.accept} autoFocus>
              <Check size={13} /> Accept <kbd className="kbd-accent">↵</kbd>
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** Bottom-left: what would stop this workflow from running, and a fix. */
export function IssuesPill() {
  const issues = useIssues((s) => s.list);
  const busy = useCopilot((s) => s.busy?.job === "fix");
  const reviewing = useCopilot((s) => !!s.review);
  const [open, setOpen] = useState(false);
  const fit = useFitSoon();
  if (!issues.length || reviewing) return null;
  return (
    <div className="absolute bottom-3 left-3 z-10 flex flex-col items-start gap-2" onMouseDown={(e) => e.stopPropagation()}>
      {open && (
        <div className="pop-up w-[340px] overflow-hidden rounded-lg border border-line bg-surface shadow-pop">
          <div className="flex items-center gap-2 border-b border-line px-3 py-2 font-medium">
            <CircleAlert size={13} className="text-[var(--danger)]" />
            <span className="flex-1">Can't run yet</span>
            <button className="icon-btn" onClick={() => setOpen(false)}>
              <X size={13} />
            </button>
          </div>
          <ul className="max-h-[180px] overflow-y-auto px-3 py-2 text-[12px]">
            {issues.map((i, n) => (
              <li key={n} className="py-0.5 text-muted">
                {i.message}
              </li>
            ))}
          </ul>
          <div className="border-t border-line p-2">
            <button
              className="btn-primary h-[28px] w-full justify-center gap-1.5"
              disabled={busy}
              onClick={async () => {
                setOpen(false);
                if (await useCopilot.getState().fix()) fit(40);
              }}
            >
              {busy ? <Loader2 size={13} className="animate-spin" /> : <Sparkles size={13} />} Fix with AI
            </button>
          </div>
        </div>
      )}
      <button className="issues-pill" onClick={() => setOpen(!open)}>
        <CircleAlert size={12} />
        {issues.length === 1 ? "1 issue" : `${issues.length} issues`}
        <span className="text-subtle">·</span>
        <span className="font-medium text-text">Fix</span>
      </button>
    </div>
  );
}

/** Bottom-center: opens the composer when nothing else is there. */
export function CopilotLauncher() {
  const open = useCopilot((s) => s.open || !!s.review);
  const empty = useGraph((s) => s.nodes.length === 0);
  if (open || empty) return null;
  return (
    <div className="copilot-dock">
      <button className="copilot-launcher" onClick={() => useCopilot.getState().openComposer()}>
        <Sparkles size={13} className="text-[var(--cat-ai)]" />
        <span>Ask AI to change this workflow…</span>
        <kbd className="kbd">⌘J</kbd>
      </button>
    </div>
  );
}

export function SparkButton({ onClick, children, busy, title }: { onClick: () => void; children: ReactNode; busy?: boolean; title?: string }) {
  return (
    <button className={clsx("spark-btn", busy && "is-busy")} onClick={onClick} disabled={busy} title={title}>
      {busy ? <Loader2 size={12} className="animate-spin" /> : <Sparkles size={12} />}
      {children}
    </button>
  );
}

/** The template the last draft's description matches, once loaded. */
function useSuggestedTemplate() {
  const id = useCopilot((s) => s.templateHint);
  const templates = useBundles((s) => s.templates);
  useEffect(() => {
    if (id) void useBundles.getState().loadTemplates();
  }, [id]);
  return id ? templates?.find((x) => x.id === id) : undefined;
}

/** After a draft or an accepted change, at the bottom of the canvas. */
export function DraftHint() {
  const template = useSuggestedTemplate();
  const setup = useCopilot((s) => s.setupHint);
  const warnings = useCopilot((s) => s.draftWarnings);
  const prompt = useCopilot((s) => s.draftPrompt);
  const hidden = useCopilot((s) => s.open || !!s.review);
  if (hidden) return null;
  return <DraftHintView template={template} setup={setup} warnings={warnings} prompt={prompt} />;
}

/** A template that already does what was described; what the draft lost
 * of what was asked; and what it still needs the user to choose, such as
 * a connection or a database the copilot can't see. All in one card, so
 * the template is a choice made knowing what the draft lost (#116). */
export function DraftHintView({
  template,
  setup,
  warnings,
  prompt,
}: {
  template?: { id: string; name: string };
  setup: string[];
  warnings: string[];
  prompt: string | null;
}) {
  if (!template && !setup.length && !warnings.length) return null;
  const dismiss = () => useCopilot.setState({ setupHint: [], draftWarnings: [] });
  return (
    <div className="copilot-dock">
      <div className="pop-up w-[520px] max-w-full rounded-lg border border-line bg-surface shadow-pop" data-setup-hint>
        {template && (
          <div className="flex items-center gap-3 px-3 py-2" data-template-hint={template.id}>
            <LayoutTemplate size={14} className="shrink-0 text-[var(--cat-ai)]" />
            <span className="min-w-0 flex-1 text-[12.5px]">
              The <span className="font-medium">“{template.name}”</span> template already does this.
            </span>
            <button
              className="btn h-7 text-[12px]"
              onClick={() => {
                useCopilot.setState({ templateHint: null, setupHint: [], draftWarnings: [] });
                void useBundles.getState().useTemplate(template.id);
              }}
            >
              Start from template
            </button>
            <button className="icon-btn" onClick={() => useCopilot.setState({ templateHint: null })} title="Keep this draft">
              <X size={14} />
            </button>
          </div>
        )}
        {warnings.length > 0 && (
          <div className={clsx("copilot-warn flex items-start gap-3 px-3 py-2", template && "border-t border-line")} data-draft-warnings>
            <TriangleAlert size={14} className="mt-0.5 shrink-0" />
            <div className="min-w-0 flex-1 text-[12.5px]">
              <div className="font-medium">Check this draft: it doesn't do everything you asked</div>
              <ul className="mt-0.5 flex flex-col gap-0.5">
                {warnings.map((l) => (
                  <li key={l}>{l}</li>
                ))}
              </ul>
              {prompt && (
                <button
                  className="btn mt-1.5 h-7 gap-1.5 text-[12px]"
                  onClick={() => {
                    dismiss();
                    useCopilot.getState().openComposer("describe", prompt);
                  }}
                >
                  <RefreshCw size={12} /> Edit the request
                </button>
              )}
            </div>
            <button className="icon-btn" onClick={dismiss} title="Dismiss">
              <X size={14} />
            </button>
          </div>
        )}
        {setup.length > 0 && (
          <div className={clsx("flex items-start gap-3 px-3 py-2", (warnings.length > 0 || template) && "border-t border-line")} data-setup-lines>
            <Settings2 size={14} className="mt-0.5 shrink-0 text-[var(--cat-ai)]" />
            <div className="min-w-0 flex-1 text-[12.5px]">
              <div className="font-medium">Before it runs</div>
              <ul className="mt-0.5 flex flex-col gap-0.5 text-muted">
                {setup.map((l) => (
                  <li key={l}>{l}</li>
                ))}
              </ul>
            </div>
            {!warnings.length && (
              <button className="icon-btn" onClick={dismiss} title="Dismiss">
                <X size={14} />
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
