import { useLayoutEffect, useRef, type ReactNode } from "react";
import { ArrowRight, Check, CircleAlert, LayoutTemplate, Link2, Plug, Puzzle, Workflow, X } from "lucide-react";
import { transport } from "../lib/ipc";
import { nodeIcon } from "../lib/icons";
import { focusableControls, handleDialogKey, modalOpen } from "../lib/modal";
import type { NeededConnection, NeededMcpServer, Template } from "../lib/types";
import { useWorkflows } from "../store/workflows";
import { useGraph } from "../store/graph";
import { MODEL_KINDS, nodeProvider, useAi } from "../store/ai";
import { useBundles } from "../store/bundles";
import { describe } from "../store/catalog";

function Dialog({ label, width, onClose, children }: { label: string; width: number; onClose: () => void; children: ReactNode }) {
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
          document.querySelector<HTMLElement>("[data-workflow-active] button, main button")?.focus({ preventScroll: true });
        }
      }
    };
  }, []);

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
      className="pop-in m-auto max-h-[calc(100vh-48px)] max-w-[calc(100vw-48px)] flex-col overflow-hidden rounded-xl border border-line bg-surface text-text shadow-pop open:flex backdrop:bg-[var(--overlay)]"
    >
      {children}
    </dialog>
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
        <Needs needsModel={t.requires.nodeKinds.some((kind) => MODEL_KINDS.has(kind))} connections={t.requires.connections} servers={t.requires.mcpServers} />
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
  const close = useBundles.getState().closeGallery;
  if (!open) return null;
  return <TemplateGalleryView templates={templates} onClose={close} />;
}

export function TemplateGalleryView({ templates, onClose }: { templates: Template[] | null; onClose: () => void }) {
  return (
    <Dialog label="New from template" width={760} onClose={onClose}>
      <Header icon={<LayoutTemplate size={15} />} title="New from template" onClose={onClose} />
      <div className="min-h-0 overflow-y-auto px-5 py-4">
        <p className="mb-4 text-[12.5px] leading-relaxed text-muted">
          Each template becomes a new workflow you can change. The chips show the connections and MCP servers it uses; if you don't
          have them yet, you can add them after.
        </p>
        {templates === null ? (
          <div className="h-48" />
        ) : templates.length === 0 ? (
          <div className="grid justify-items-center gap-3 py-10 text-[12.5px] text-subtle">
            {transport === "simulator" ? "Templates are available in the desktop app or when connected to the server." : "No templates available."}
            <button className="btn" onClick={() => { onClose(); void useWorkflows.getState().create(); }}>Start from scratch</button>
          </div>
        ) : (
          <div className="grid grid-cols-2 gap-3">
            {templates.map((t) => (
              <TemplateCard key={t.id} t={t} />
            ))}
          </div>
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

/** What an import brought in, and what to set up before it runs. */
export function ImportSummary() {
  const report = useBundles((s) => s.report);
  const source = useBundles((s) => s.source);
  const close = useBundles.getState().closeReport;
  const nodes = useGraph((s) => s.nodes);
  const { settings: aiSettings, providers, loaded } = useAi();
  if (!report) return null;
  return (
    <ImportSummaryView
      report={report}
      source={source}
      needsProvider={nodes.some((n) => {
        if (!MODEL_KINDS.has(n.data.kind)) return false;
        const provider = providers.find((p) => p.provider === nodeProvider(n.data.config, aiSettings));
        return !provider || (provider.needsKey && !provider.hasKey);
      })}
      loaded={loaded}
      onClose={close}
    />
  );
}

export function ImportSummaryView({
  report,
  source,
  needsProvider,
  loaded,
  onClose,
}: {
  report: NonNullable<ReturnType<typeof useBundles.getState>["report"]>;
  source: "file" | "template" | null;
  needsProvider: boolean;
  loaded: boolean;
  onClose: () => void;
}) {
  const settings = (section: "connections" | "mcp", name: string, kind?: NeededConnection["kind"]) => {
    onClose();
    useAi.getState().openSettings(section, { name, kind });
  };
  const missing = report.missingConnections.length + report.missingMcpServers.length + report.unknownKinds.length;
  const subs = report.imported.slice(1);
  return (
    <Dialog label="Import summary" width={520} onClose={onClose}>
      <Header
        icon={missing || needsProvider ? <CircleAlert size={15} /> : <Check size={15} />}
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
            {missing || needsProvider ? "Set up what's below before you run it." : "No missing connections or servers were found."}
          </p>
        </div>

        {source === "file" && <p>Saved tests stay on the original machine. Workflow files exclude their recorded inputs and outputs.</p>}
        {needsProvider && (
          <section>
            <p>{loaded ? "Configure an AI provider for the model steps before running." : "Check your AI provider settings before running."}</p>
            <button className="btn mt-2" onClick={() => { onClose(); useAi.getState().openSettings("ai"); }}>Open AI settings</button>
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

        {report.unknownKinds.length > 0 && (
          <section>
            <h3 className="section-title">Node types this version doesn't have</h3>
            <div className="flex flex-wrap gap-1.5">
              {report.unknownKinds.map((k) => (
                <span key={k} className="bundle-chip" data-kind="warn">
                  <Puzzle size={11} />
                  <span className="font-mono">{k}</span>
                </span>
              ))}
            </div>
          </section>
        )}
      </div>
      <footer className="flex justify-end gap-2 border-t border-line px-5 py-3">
        <button onClick={onClose} className="btn-primary" autoFocus data-modal-initial>
          Open workflow
        </button>
      </footer>
    </Dialog>
  );
}
