import { Fragment, useEffect, type ReactNode } from "react";
import { CircleAlert, Plus, RotateCw } from "lucide-react";
import { CopilotErrorView, SparkButton } from "../components/Copilot";
import { nodeIcon } from "../lib/icons";
import { useCatalog } from "../store/catalog";
import {
  applySuggestion,
  assistKey,
  loadExplanation,
  loadSuggestions,
  useAssist,
  useCopilot,
  useCopilotMissingKey,
  useIssues,
} from "../store/copilot";
import { useGraph } from "../store/graph";

/** `**bold**` and `code` inside a line. */
function inline(text: string): ReactNode[] {
  return text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((part, i) =>
    part.startsWith("**") && part.endsWith("**") ? (
      <b key={i}>{part.slice(2, -2)}</b>
    ) : part.startsWith("`") && part.endsWith("`") ? (
      <code key={i}>{part.slice(1, -1)}</code>
    ) : (
      <Fragment key={i}>{part}</Fragment>
    ),
  );
}

/** Just enough Markdown for short explanations: paragraphs and bullets. */
export function Markdownish({ text }: { text: string }) {
  const blocks: ReactNode[] = [];
  let bullets: string[] = [];
  const flush = () => {
    if (bullets.length) {
      blocks.push(
        <ul key={blocks.length}>
          {bullets.map((b, i) => (
            <li key={i}>
              <span>{inline(b)}</span>
            </li>
          ))}
        </ul>,
      );
      bullets = [];
    }
  };
  for (const line of text.split("\n")) {
    const bullet = /^\s*[-*•]\s+(.*)/.exec(line);
    if (bullet) bullets.push(bullet[1]);
    else {
      flush();
      if (line.trim()) blocks.push(<p key={blocks.length}>{inline(line.replace(/^#+\s*/, ""))}</p>);
    }
  }
  flush();
  return <div className="prose-sm flex flex-col gap-1.5">{blocks}</div>;
}

/** The copilot's help for the selected node: what to add next, what it
 * does, and what's wrong with it. */
export function NodeAssist({ id }: { id: string }) {
  const key = useGraph(() => assistKey(id));
  const hasOutputs = useGraph((s) => {
    const n = s.nodes.find((x) => x.id === id);
    return !!n && (useCatalog.getState().byKind[n.data.kind]?.outputs.length ?? 0) > 0;
  });
  const suggestions = useAssist((s) => s.suggestions[key]);
  const explanation = useAssist((s) => s.explanations[key]);
  const issues = useIssues((s) => s.byNode[id]);
  const missing = useCopilotMissingKey();
  const byKind = useCatalog((s) => s.byKind);
  const fixing = useCopilot((s) => s.busy?.job === "fix");

  // Offer next nodes on selection, after a beat so arrowing through nodes
  // doesn't fire a request for each.
  useEffect(() => {
    if (missing || !hasOutputs) return;
    const t = setTimeout(() => void loadSuggestions(id), 350);
    return () => clearTimeout(t);
  }, [key, id, missing, hasOutputs]);

  return (
    <section className="border-b border-line p-3">
      <div className="mb-2.5 flex items-center">
        <h4 className="section-title !mb-0 flex-1">Copilot</h4>
        {/* With no key the callout below is the one setup action (#371). */}
        {!missing && (
          <SparkButton onClick={() => void loadExplanation(id)} busy={explanation?.state === "loading"} title="Explain what this node does here">
            Explain
          </SparkButton>
        )}
      </div>

      {issues && (
        <div className="mb-3 copilot-error">
          <CircleAlert size={14} className="mt-px shrink-0" />
          <div className="min-w-0 flex-1">
            {issues.map((m) => (
              <div key={m}>{m}</div>
            ))}
            <button
              className="mt-1.5 font-medium text-[var(--danger)] hover:underline disabled:opacity-60"
              disabled={fixing}
              onClick={() => void useCopilot.getState().fix()}
            >
              {fixing ? "Fixing…" : "Fix with AI →"}
            </button>
          </div>
        </div>
      )}

      {explanation && !missing && (
        <div className="mb-3 rounded-md border border-line bg-[var(--bg)] p-2.5">
          {explanation.state === "loading" ? (
            <div className="flex flex-col gap-1.5">
              <div className="skeleton h-3 w-[92%]" />
              <div className="skeleton h-3 w-[80%]" />
              <div className="skeleton h-3 w-[60%]" />
            </div>
          ) : explanation.state === "error" ? (
            <CopilotErrorView error={explanation.error} compact />
          ) : (
            <Markdownish text={explanation.value} />
          )}
        </div>
      )}

      {missing ? (
        <CopilotErrorView error={{ kind: "missingKey", provider: missing, message: "" }} compact />
      ) : hasOutputs ? (
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center text-[11.5px] text-subtle">
            <span className="flex-1">Suggested next</span>
            {suggestions?.state === "done" && (
              <button className="icon-btn !size-5" title="More ideas" onClick={() => void loadSuggestions(id, true)}>
                <RotateCw size={11} />
              </button>
            )}
          </div>
          {!suggestions || suggestions.state === "loading" ? (
            [0, 1, 2].map((i) => <div key={i} className="skeleton h-[42px]" style={{ opacity: 1 - i * 0.25 }} />)
          ) : suggestions.state === "error" ? (
            <CopilotErrorView error={suggestions.error} compact />
          ) : (
            suggestions.value.map((s, i) => {
              const d = byKind[s.kind];
              if (!d) return null;
              const Icon = nodeIcon(d.icon, d.kind);
              return (
                <button key={i} className="suggestion pop-in" style={{ animationDelay: `${i * 40}ms` }} onClick={() => applySuggestion(id, s)}>
                  <span className="flow-node-icon grid size-6 shrink-0 place-items-center rounded-md" data-category={d.category}>
                    <Icon size={12} />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block truncate font-medium">{s.label ?? d.label}</span>
                    <span className="block truncate text-[11.5px] text-muted">{s.reason || d.description}</span>
                  </span>
                  <Plus size={14} className="suggestion-add shrink-0" />
                </button>
              );
            })
          )}
        </div>
      ) : (
        <p className="text-[12px] text-subtle">This node ends its branch: nothing comes after it.</p>
      )}
    </section>
  );
}
