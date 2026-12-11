import { useMemo, useState, type ReactNode } from "react";
import { ArrowRight, Check, CircleAlert, LayoutTemplate, Link2, Plug, Puzzle, Search, Workflow, X } from "lucide-react";
import clsx from "clsx";
import { api, transport } from "../lib/ipc";
import { nodeIcon } from "../lib/icons";
import { ModalDialog } from "./ModalDialog";
import type { Bundle, NeededConnection, NeededMcpServer, Template } from "../lib/types";
import { useWorkflows } from "../store/workflows";
import { useGraph } from "../store/graph";
import { replyCheckMailService, workflowNeedsProvider } from "../lib/template-review";
import { MODEL_KINDS, useAi } from "../store/ai";
import { useBundles } from "../store/bundles";
import { describe } from "../store/catalog";
import { useApp } from "../store/app";
import { toast } from "../store/toast";

function Dialog({ label, width, onClose, children }: { label: string; width: number; onClose: () => void; children: ReactNode }) {
  return (
    <ModalDialog label={label} width={width} onClose={onClose}>
      {children}
    </ModalDialog>
  );
}

function Header({ icon, title, onClose }: { icon: ReactNode; title: string; onClose: () => void }) {
  return (
    <header className="flex h-12 shrink-0 items-center justify-between border-b border-line pl-5 pr-3">
      <h2 className="flex items-center gap-2 text-[14px] font-medium">
        <span className="text-subtle">{icon}</span>
        {title}
      </h2>
      <button
        onClick={onClose}
        title="Close (Esc)"
        className="grid size-7 place-items-center rounded-md text-subtle transition-colors hover:bg-hover hover:text-text"
      >
        <X size={15} />
      </button>
    </header>
  );
}

/** What a template or bundle needs, as small chips. */
function Needs({ connections, servers, needsModel }: { needsModel: boolean; connections: NeededConnection[]; servers: NeededMcpServer[] }) {
  if (!needsModel && !connections.length && !servers.length) return <span className="bundle-chip" data-kind="none">Needs nothing to set up</span>;
  return (
    <>
      {needsModel && <span className="bundle-chip">Uses an AI provider</span>}
      {connections.map((c) => (
        <span key={`c-${c.name}`} className="bundle-chip" title="A connection: its value stays on your machine">
          <Link2 size={11} />
          <span className="font-mono">{c.name}</span>
        </span>
      ))}
      {servers.map((s) => (
        <span key={`s-${s.name}`} className="bundle-chip" title="An MCP server">
          <Plug size={11} />
          {s.name}
        </span>
      ))}
    </>
  );
}

export type TemplateCategory = "all" | "forms" | "email" | "webhooks" | "github" | "notion" | "ai";

export const TEMPLATE_CATEGORIES: { id: TemplateCategory; label: string }[] = [
  { id: "all", label: "All" },
  { id: "forms", label: "Forms" },
  { id: "email", label: "Email" },
  { id: "webhooks", label: "Webhooks" },
  { id: "github", label: "GitHub" },
  { id: "notion", label: "Notion" },
  { id: "ai", label: "AI" },
];

export function templateNeedsModel(t: Template): boolean {
  return t.outlookMessageText || t.gmailMessageText || t.requires.nodeKinds.some((kind) => MODEL_KINDS.has(kind));
}

export function templateNeedsSetup(t: Template): boolean {
  return templateNeedsModel(t) || t.requires.connections.length > 0 || t.requires.mcpServers.length > 0;
}

export function matchesTemplateCategory(t: Template, category: TemplateCategory): boolean {
  const kinds = new Set(t.requires.nodeKinds);
  switch (category) {
    case "all":
      return true;
    case "forms":
      return (
        kinds.has("trigger.form") ||
        kinds.has("trigger.mini_app") ||
        kinds.has("output.mini_app_add") ||
        kinds.has("output.mini_app_email")
      );
    case "email":
      return kinds.has("data.outlook_mail") || kinds.has("data.gmail_mail") || kinds.has("output.mini_app_email");
    case "webhooks":
      return kinds.has("trigger.webhook");
    case "github":
      return (
        kinds.has("data.github_issues") ||
        kinds.has("ai.issue_summary") ||
        kinds.has("ai.issue_labels") ||
        /\bgithub\b/i.test(`${t.name} ${t.description}`)
      );
    case "notion":
      return kinds.has("data.notion_query") || kinds.has("output.notion_create_page") || kinds.has("output.notion_update_page");
    case "ai":
      return templateNeedsModel(t);
  }
}

export function filterTemplates(
  templates: Template[],
  { query, category, noSetup }: { query: string; category: TemplateCategory; noSetup: boolean },
): Template[] {
  const q = query.trim().toLowerCase();
  return templates.filter((t) => {
    if (noSetup && templateNeedsSetup(t)) return false;
    if (!matchesTemplateCategory(t, category)) return false;
    if (!q) return true;
    return t.name.toLowerCase().includes(q) || t.description.toLowerCase().includes(q);
  });
}

function TemplateCard({ t }: { t: Template }) {
  const busy = useBundles((s) => s.busy);
  const kinds = t.requires.nodeKinds.filter((k) => describe(k)).slice(0, 6);
  return (
    <button
      data-template={t.id}
      disabled={busy}
      onClick={() => void useBundles.getState().useTemplate(t.id)}
      className="template-card group flex flex-col gap-2.5 rounded-lg border border-line p-4 text-left transition-colors hover:border-line-strong hover:bg-hover disabled:opacity-60"
    >
      <div className="flex items-center gap-1">
        {kinds.map((k) => {
          const d = describe(k)!;
          const Icon = nodeIcon(d.icon);
          return (
            <span key={k} className="flow-node-icon grid size-5 place-items-center rounded-[5px]" data-category={d.category} title={d.label}>
              <Icon size={12} />
            </span>
          );
        })}
        <span className="ml-auto text-[11.5px] text-subtle tabular-nums">{t.nodeCount} nodes</span>
      </div>
      <div>
        <div className="font-medium">{t.name}</div>
        <p className="mt-1 text-[12.5px] leading-relaxed text-muted">{t.description}</p>
      </div>
      <div className="mt-auto flex flex-wrap items-center gap-1.5">
        <Needs needsModel={templateNeedsModel(t)} connections={t.requires.connections} servers={t.requires.mcpServers} />
        {t.subWorkflows.map((w) => (
          <span key={w} className="bundle-chip" title="Brings this workflow along, for its Call workflow node">
            <Workflow size={11} />
            {w}
          </span>
        ))}
        <ArrowRight size={14} className="ml-auto text-subtle opacity-0 transition-opacity group-hover:opacity-100" />
      </div>
    </button>
  );
}

/** "New from template": the examples in docs/, ready to copy. */
export function TemplateGallery() {
  const open = useBundles((s) => s.galleryOpen);
  const templates = useBundles((s) => s.templates);
  const error = useBundles((s) => s.templateError);
  const close = useBundles.getState().closeGallery;
  if (!open) return null;
  return <TemplateGalleryView templates={templates} error={error} onClose={close} />;
}

export function TemplateGalleryView({ templates, error, onClose }: { templates: Template[] | null; error?: string | null; onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<TemplateCategory>("all");
  const [noSetup, setNoSetup] = useState(false);

  const filtered = useMemo(
    () => (templates ? filterTemplates(templates, { query, category, noSetup }) : []),
    [templates, query, category, noSetup],
  );
  const hasFilters = query.trim() !== "" || category !== "all" || noSetup;
  const resetFilters = () => {
    setQuery("");
    setCategory("all");
    setNoSetup(false);
  };

  return (
    <Dialog label="New from template" width={760} onClose={onClose}>
      <Header icon={<LayoutTemplate size={15} />} title="New from template" onClose={onClose} />
      <div className="min-h-0 overflow-y-auto px-5 py-4">
        <p className="mb-3 text-[12.5px] leading-relaxed text-muted">
          Each template becomes a new workflow you can change. The chips show the connections and MCP servers it uses; if you don't
          have them yet, you can add them after.
        </p>
        {error ? (
          <div className="grid justify-items-center gap-3 py-10 text-[12.5px] text-muted">
            <span role="alert">Couldn't load templates: {error}</span>
            <button className="btn" onClick={() => void useBundles.getState().loadTemplates()}>Retry</button>
          </div>
        ) : templates === null ? (
          <div role="status" className="grid justify-items-center py-10 text-[12.5px] text-muted">Loading templates…</div>
        ) : templates.length === 0 ? (
          <div className="grid justify-items-center gap-3 py-10 text-[12.5px] text-subtle">
            {transport === "simulator" ? "Templates are available in the desktop app or when connected to the server." : "No templates available."}
            <button className="btn" onClick={() => { onClose(); void useWorkflows.getState().create(); }}>Start from scratch</button>
          </div>
        ) : (
          <>
            <div className="mb-4 flex flex-col gap-2.5" data-template-filters>
              <div className="flex flex-wrap items-center gap-2">
                <label className="mini-app-search min-w-[220px] flex-1">
                  <Search size={13} className="shrink-0 text-subtle" />
                  <input
                    aria-label="Search templates"
                    placeholder="Search templates by name or task…"
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                    data-template-search
                  />
                  {query && (
                    <button
                      type="button"
                      aria-label="Clear template search"
                      onClick={() => setQuery("")}
                      className="grid size-5 shrink-0 place-items-center rounded text-subtle hover:text-text"
                    >
                      <X size={11} />
                    </button>
                  )}
                </label>
                <button
                  type="button"
                  aria-pressed={noSetup}
                  className={clsx("chip h-8 px-2.5 text-[12px]", noSetup && "is-on")}
                  style={
                    noSetup
                      ? { borderColor: "var(--accent)", color: "var(--text)", background: "color-mix(in srgb, var(--accent) 10%, transparent)" }
                      : undefined
                  }
                  onClick={() => setNoSetup((v) => !v)}
                  data-template-no-setup
                >
                  No setup needed
                </button>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                <div className="flex flex-wrap items-center gap-1" role="group" aria-label="Filter templates by task">
                  {TEMPLATE_CATEGORIES.map((c) => (
                    <button
                      key={c.id}
                      type="button"
                      aria-pressed={category === c.id}
                      className={clsx("chip h-6 px-2 text-[11.5px]", category === c.id && "is-on")}
                      style={
                        category === c.id
                          ? { borderColor: "var(--accent)", color: "var(--text)", background: "color-mix(in srgb, var(--accent) 10%, transparent)" }
                          : undefined
                      }
                      onClick={() => setCategory(c.id)}
                      data-template-category={c.id}
                    >
                      {c.label}
                    </button>
                  ))}
                </div>
                <span className="ml-auto text-[11.5px] tabular-nums text-subtle" data-template-count>
                  {hasFilters ? `${filtered.length} of ${templates.length}` : `${templates.length} templates`}
                </span>
                {hasFilters && (
                  <button type="button" className="btn h-6 px-2 text-[11px]" onClick={resetFilters} data-template-clear>
                    Clear
                  </button>
                )}
              </div>
            </div>
            {filtered.length === 0 ? (
              <div className="grid justify-items-center gap-2.5 rounded-lg border border-line py-10 text-center text-[12.5px] text-muted" data-template-empty>
                <span>No templates match your search or filters.</span>
                <button type="button" className="btn h-7" onClick={resetFilters}>
                  Clear filters
                </button>
              </div>
            ) : (
              <div className="grid grid-cols-2 gap-3">
                {filtered.map((t) => (
                  <TemplateCard key={t.id} t={t} />
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </Dialog>
  );
}

function SetUp({ icon, name, detail, onClick }: { icon: ReactNode; name: string; detail: string; onClick: () => void }) {
  return (
    <li className="flex items-center gap-3 rounded-md border border-line px-3 py-2">
      <span className="text-subtle">{icon}</span>
      <div className="min-w-0 flex-1">
        <div className="truncate font-mono text-[12.5px]">{name}</div>
        <div className="truncate text-[12px] text-muted">{detail}</div>
      </div>
      <button onClick={onClick} className="btn h-7 shrink-0 text-[12px]">
        Add in Settings
        <ArrowRight size={12} />
      </button>
    </li>
  );
}

const KIND_LABEL = { bearer: "Bearer token", basic: "Basic auth", header: "API key header", microsoft: "Outlook sign-in (Connect Outlook)", google: "Gmail sign-in (Connect Gmail)", notion: "Notion integration (Connect Notion)" } as const;

const SETUP_ITEM_LABEL: Record<string, string> = {
  event: "Done: the event is set up",
  form: "Done: the form is set up",
  outlook: "Done: Outlook can send mail",
};

export type UnknownStep = { name: string | null; kind: string };

/** The steps whose type this version doesn't have, named the way the canvas
 * names them (#290): each step's own label, else its id. Types no step uses
 * (they come from a called workflow) are listed by type alone. */
export function unknownSteps(nodes: { id: string; kind: string; label?: string }[], kinds: string[]): UnknownStep[] {
  const out: UnknownStep[] = [];
  for (const kind of kinds) {
    const named = nodes.filter((n) => n.kind === kind);
    if (!named.length) out.push({ name: null, kind });
    for (const n of named) out.push({ name: n.label?.trim() || n.id, kind });
  }
  return out;
}

/** What an import brought in, and what to set up before it runs. */
export function ImportSummary() {
  const report = useBundles((s) => s.report);
  const source = useBundles((s) => s.source);
  const templateId = useBundles((s) => s.templateId);
  const close = useBundles.getState().closeReport;
  const pending = useBundles((s) => (s.report ? s.pendingSetup[s.report.workflowId] : undefined));
  const nodes = useGraph((s) => s.nodes);
  const { settings: aiSettings, providers, loaded } = useAi();
  if (!report) return null;
  return (
    <ImportSummaryView
      report={report}
      source={source}
      registerPatron={templateId === "register-patron"}
      outlookMessageText={nodes.some(({ data }) => replyCheckMailService(data.kind, data.config) === "Outlook")}
      gmailMessageText={nodes.some(({ data }) => replyCheckMailService(data.kind, data.config) === "Gmail")}
      needsProvider={workflowNeedsProvider(nodes, aiSettings, providers, loaded)}
      unknownSteps={unknownSteps(nodes.map((n) => ({ id: n.id, ...n.data })), report.unknownKinds)}
      loaded={loaded}
      onClose={close}
      done={pending?.done}
      onToggle={pending ? (key, on) => useBundles.getState().toggleSetupItem(key, on) : undefined}
      onFinish={pending ? () => useBundles.getState().finishSetup(report.workflowId) : undefined}
    />
  );
}

export function ImportSummaryView({
  report,
  source,
  needsProvider,
  outlookMessageText = false,
  gmailMessageText = false,
  registerPatron = false,
  unknownSteps: steps,
  loaded,
  onClose,
  done = [],
  onToggle,
  onFinish,
}: {
  report: NonNullable<ReturnType<typeof useBundles.getState>["report"]>;
  source: "file" | "template" | null;
  needsProvider: boolean;
  outlookMessageText?: boolean;
  gmailMessageText?: boolean;
  registerPatron?: boolean;
  /** The imported steps whose type this version doesn't have, by name. */
  unknownSteps?: UnknownStep[];
  loaded: boolean;
  onClose: () => void;
  /** Ticked checklist items, kept across visits (#318). */
  done?: string[];
  onToggle?: (key: string, done: boolean) => void;
  /** Ends setup; without it the summary is a one-off. */
  onFinish?: () => void;
}) {
  const step = (key: string, label: ReactNode, action?: { label: string; onClick: () => void }) => (
    <li className="flex items-start gap-2" data-setup-item={key}>
      {onToggle ? (
        <input
          type="checkbox"
          className="mt-[3px]"
          checked={done.includes(key)}
          aria-label={SETUP_ITEM_LABEL[key] ?? "Done"}
          onChange={(e) => onToggle(key, e.target.checked)}
        />
      ) : null}
      <span className={clsx("flex-1", done.includes(key) && "text-subtle line-through")}>{label}</span>
      {action && (
        <button type="button" className="btn h-7 shrink-0 text-[12px]" onClick={action.onClick}>
          {action.label}
        </button>
      )}
    </li>
  );
  const unknown = steps ?? report.unknownKinds.map((kind) => ({ name: null, kind }));
  const settings = (section: "connections" | "mcp", name: string, kind?: NeededConnection["kind"]) => {
    onClose();
    useAi.getState().openSettings(section, { name, kind });
  };
  const missing = report.missingConnections.length + report.missingMcpServers.length + report.unknownKinds.length;
  // The unknown-type warning repeats what "Steps this version can't run" says.
  const issues = (report.issues ?? []).filter((issue) => !/has unknown kind/.test(issue.message));
  const needsSetup = missing > 0 || issues.length > 0 || needsProvider || outlookMessageText || gmailMessageText || registerPatron;
  const subs = report.imported.slice(1);
  return (
    <Dialog label="Import summary" width={520} onClose={onClose}>
      <Header
        icon={needsSetup ? <CircleAlert size={15} /> : <Check size={15} />}
        title={source === "template" ? "Created from template" : "Workflow imported"}
        onClose={onClose}
      />
      <div className="flex min-h-0 flex-col gap-5 overflow-y-auto px-5 py-4" data-import-report>
        <div>
          <div className="font-medium">{report.name}</div>
          <p className="mt-1 text-[12.5px] leading-relaxed text-muted">
            {subs.length
              ? `Saved with the ${subs.length === 1 ? "workflow" : `${subs.length} workflows`} it calls: ${subs.map((w) => `“${w.name}”`).join(", ")}.`
              : "Saved as a new workflow."}{" "}
            {needsSetup ? "Set up what's below before you run it." : "No missing connections or servers were found."}
          </p>
        </div>

        {source === "file" && <p>Saved tests stay on the original machine. Workflow files exclude their recorded inputs and outputs.</p>}
        {needsProvider && (
          <section>
            <p>{loaded ? "Configure an AI provider for the model steps before running." : "Check your AI provider settings before running."}</p>
            <button className="btn mt-2" onClick={() => { onClose(); useAi.getState().openSettings("ai"); }}>Open AI settings</button>
          </section>
        )}
        {(["Outlook", "Gmail"] as const).filter((mail) => mail === "Gmail" ? gmailMessageText : outlookMessageText).map((mail) => (
          <section key={mail}>
            <h3 className="section-title">{mail} message text</h3>
            <p>In Connect {mail}, enable <b>Also read message text</b> for the reply check. The check shares message text with your AI provider.</p>
            {mail === "Gmail" && <p className="mt-1">Choose your account and label in the <b>Read Gmail label</b> step after connecting.</p>}
          </section>
        ))}
        {registerPatron && (
          <section>
            <h3 className="section-title">Form and event</h3>
            <p>The template includes the workflow. Create or reuse the event and form in your workspace.</p>
            <ol className="mt-2 flex flex-col gap-2" data-setup-checklist>
              {step(
                "event",
                <>In Events, create <b>Gala Night</b> with your dates and capacity.</>,
                { label: "Open Events", onClick: () => { onClose(); useApp.getState().setEvents(true); } },
              )}
              {step(
                "form",
                <>In Mini apps, start with <b>RSVP</b>, name it <b>Gala RSVP</b>, and select Gala Night. Check the form's URL slug is <b>gala-rsvp</b>. The workflow uses that slug to find the form.</>,
                { label: "Open Mini apps", onClick: () => { onClose(); useApp.getState().setMiniApps(true); } },
              )}
            </ol>
            <h3 className="section-title mt-4">Outlook send permission</h3>
            <ol className="flex flex-col gap-2">
              {step(
                "outlook",
                <>Use <b>Connect Outlook</b> and choose <b>Also send mail</b> when you are ready. The workflow uses the connection named <b>outlook</b>. Each email needs your approval in Inbox.</>,
                { label: "Open Connections", onClick: () => { onClose(); useAi.getState().openSettings("connections"); } },
              )}
            </ol>
          </section>
        )}
        {report.missingConnections.length > 0 && (
          <section>
            <h3 className="section-title">Connections to add</h3>
            <p className="mb-2 text-[12px] text-muted">Bundles carry a connection's name, never its value. Add one with the same name.</p>
            <ul className="flex flex-col gap-1.5">
              {report.missingConnections.map((c) => (
                <SetUp
                  key={c.name}
                  icon={<Link2 size={14} />}
                  name={c.name}
                  detail={c.kind ? KIND_LABEL[c.kind] : "Used by an HTTP node or a {{ secrets }} template"}
                  onClick={() => settings("connections", c.name, c.kind)}
                />
              ))}
            </ul>
          </section>
        )}

        {report.missingMcpServers.length > 0 && (
          <section>
            <h3 className="section-title">MCP servers to add</h3>
            <ul className="flex flex-col gap-1.5">
              {report.missingMcpServers.map((s) => (
                <SetUp
                  key={s.name}
                  icon={<Plug size={14} />}
                  name={s.name}
                  detail={s.transport === "http" ? "A remote server (HTTP)" : s.transport === "stdio" ? "A local program" : "Used by an MCP node"}
                  onClick={() => settings("mcp", s.name)}
                />
              ))}
            </ul>
          </section>
        )}

        {unknown.length > 0 && (
          <section data-unknown-steps>
            <h3 className="section-title">Steps this version can't run</h3>
            <ul className="flex flex-col gap-2">
              {unknown.map((step, i) => (
                <li key={`${step.kind}-${i}`} className="rounded-md border border-line px-3 py-2" data-unknown-step={step.kind}>
                  <p className="flex items-start gap-2 font-medium">
                    <Puzzle size={13} className="mt-[3px] shrink-0 text-[var(--warn)]" />
                    <span>{step.name ? `This version can't run “${step.name}.”` : "This version can't run one of the steps."}</span>
                  </p>
                  <p className="mt-1 text-[12px] leading-relaxed text-muted">
                    Open the workflow to find that step. Update Minicoder, install the needed add-on if one is available, or replace
                    the step. It stays in the workflow until you do.
                  </p>
                  <details className="mt-1 text-[11.5px] text-subtle" data-unknown-step-details>
                    <summary className="cursor-pointer select-none hover:text-text">Technical details</summary>
                    <span className="mt-1 block">
                      Step type <code className="font-mono">{step.kind}</code>
                    </span>
                  </details>
                </li>
              ))}
            </ul>
          </section>
        )}

        {issues.length > 0 && (
          <section>
            <h3 className="section-title">Things to review</h3>
            <ul className="flex flex-col gap-1 text-[12px] text-muted">
              {issues.map((issue, i) => (
                <li key={`${issue.node ?? "wf"}-${i}`}>{issue.message}</li>
              ))}
            </ul>
          </section>
        )}
      </div>
      <footer className="flex items-center justify-end gap-2 border-t border-line px-5 py-3">
        {onFinish && (
          <>
            <span className="mr-auto text-[11.5px] text-subtle">Continue setup from the top bar any time.</span>
            <button onClick={onFinish} className="btn" data-finish-setup>
              Setup is done
            </button>
          </>
        )}
        <button onClick={onClose} className="btn-primary" autoFocus data-modal-initial>
          Open workflow
        </button>
      </footer>
    </Dialog>
  );
}

export function ExportTestReview() {
  const bundle = useBundles((state) => state.exportReview);
  if (!bundle) return null;
  return <ExportTestReviewDialog key={bundle.workflow.id} bundle={bundle} onClose={() => useBundles.setState({ exportReview: null })} />;
}

function ExportTestReviewDialog({ bundle, onClose }: { bundle: Bundle; onClose: () => void }) {
  const [selected, setSelected] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tests = bundle.tests ?? [];
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      const file = await api.saveReviewedBundle({ ...bundle, tests: tests.filter((_, index) => selected.includes(index)) });
      if (file) {
        toast(`Exported “${bundle.name}” with ${selected.length} saved test(s).`);
        onClose();
      }
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog label="Review saved tests" width={620} onClose={onClose}>
      <Header icon={<Check size={15} />} title="Review saved tests" onClose={onClose} />
      <div className="min-h-0 space-y-3 overflow-auto p-5 text-[12.5px]">
        <p className="text-muted">Review and select the tests to include from “{bundle.name}”. Inputs, expectations and recorded outputs may contain sensitive examples.</p>
        {tests.map((test, index) => (
          // One row per test: Include and the named disclosure. Opening the details never selects it (#365).
          <div className="flex items-start gap-3 rounded-md border border-line p-3" key={index} data-export-test>
            <label className="flex shrink-0 items-center gap-1.5 text-muted">
              <input
                type="checkbox"
                checked={selected.includes(index)}
                aria-labelledby={`export-test-include-${index} export-test-name-${index}`}
                onChange={(event) => {
                  setSelected(event.target.checked ? [...selected, index] : selected.filter((item) => item !== index));
                }}
              />
              <span id={`export-test-include-${index}`}>Include</span>
            </label>
            <details className="min-w-0 flex-1">
              <summary className="cursor-pointer font-medium" id={`export-test-name-${index}`}>{test.name}</summary>
              <pre className="mt-2 overflow-auto whitespace-pre-wrap break-words text-[11.5px]">{JSON.stringify({
                input: test.input,
                expectations: test.expectations,
                recorded: test.recorded,
              }, null, 2)}</pre>
            </details>
          </div>
        ))}
        {error && <p role="alert" className="text-danger">{error}</p>}
      </div>
      <footer className="flex justify-end gap-2 border-t border-line p-3">
        <button type="button" className="btn" onClick={onClose}>Cancel</button>
        <button type="button" className="btn-primary" disabled={busy || !selected.length} onClick={() => void save()}>
          Export selected tests
        </button>
      </footer>
    </Dialog>
  );
}
