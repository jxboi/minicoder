import { Copy, KeyRound, SlidersHorizontal, Trash2 } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { deleteSelection, duplicateSelection, renameNode, setErrorOutput, updateConfig } from "../canvas/commands";
import { nodeIcon } from "../lib/icons";
import { PROVIDER_LABELS } from "../lib/ipc";
import { CATEGORY_LABELS, PORT_TYPE_LABELS, type PortSpec } from "../lib/types";
import { MODEL_KINDS, nodeModel, useAi, useMissingKey } from "../store/ai";
import { canRouteErrors, inputsOf, ON_ERROR, outputsOf, useCatalog } from "../store/catalog";
import { useGraph } from "../store/graph";
import { NodeAssist } from "./NodeAssist";
import { ScheduleEditor } from "./ScheduleEditor";
import { TriggerPanel } from "../components/Triggers";
import { BACKGROUND_TRIGGERS } from "../lib/types";
import { CopyButton, RunPanel } from "./RunPanel";
import { Field, SchemaForm, type FieldSchema } from "./SchemaForm";

export function Inspector() {
  // Granular selectors: dragging a node changes its position, not its id
  // or data, so the inspector doesn't re-render during a drag.
  const selected = useGraph(useShallow((s) => s.nodes.filter((n) => n.selected).map((n) => n.id)));

  return (
    <aside className="flex w-[300px] shrink-0 flex-col border-l border-line bg-surface">
      <div className="flex h-10 shrink-0 items-center border-b border-line px-3 font-medium">Inspector</div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {selected.length === 1 ? (
          <NodeInspector key={selected[0]} id={selected[0]} />
        ) : selected.length > 1 ? (
          <MultiSelection count={selected.length} />
        ) : (
          <Empty />
        )}
      </div>
    </aside>
  );
}

function NodeInspector({ id }: { id: string }) {
  const data = useGraph((s) => s.nodes.find((n) => n.id === id)?.data);
  const d = useCatalog((s) => (data ? s.byKind[data.kind] : undefined));
  const missingKey = useMissingKey(data?.kind ?? "", data?.config ?? {});
  const defaultModel = useAi((s) => (data && MODEL_KINDS.has(data.kind) ? nodeModel({ ...data.config, model: "" }, s.settings) : null));
  if (!data || !d) return null;
  const Icon = nodeIcon(d.icon, d.kind);

  return (
    <div className="flex flex-col">
      <div className="flex flex-col gap-3 border-b border-line p-3" data-category={d.category}>
        <div className="flex items-center gap-2.5">
          <span className="flow-node-icon grid size-7 shrink-0 place-items-center rounded-md">
            <Icon size={14} />
          </span>
          <input
            value={data.label ?? ""}
            placeholder={d.label}
            onChange={(e) => renameNode(id, e.target.value)}
            spellCheck={false}
            className="min-w-0 flex-1 rounded-md bg-transparent px-1.5 py-1 text-[14px] font-medium outline-none placeholder:text-text hover:bg-hover focus:bg-hover"
          />
        </div>
        <p className="text-muted">{d.description}</p>
        <div className="flex items-center gap-1.5 text-[11px] text-subtle">
          <span className="rounded border border-line px-1.5 py-px">{CATEGORY_LABELS[d.category]}</span>
          {data.label?.trim() && data.label.trim() !== d.label && <span data-step-type-label>{d.label} step</span>}
        </div>
      </div>

      {missingKey && (
        <div className="border-b border-line p-3">
          <div className="key-callout">
            <KeyRound size={14} className="mt-px shrink-0" />
            <div className="flex-1">
              No {PROVIDER_LABELS[missingKey]} API key yet. This node will fail until you add one.
            </div>
            <button onClick={() => useAi.getState().setOpen(true)} className="key-callout-action">
              Add key
            </button>
          </div>
        </div>
      )}

      {BACKGROUND_TRIGGERS.has(data.kind) && <TriggerPanel id={id} kind={data.kind} config={data.config} />}

      <RunPanel id={id} />

      <NodeAssist id={id} />

      <section className="border-b border-line p-3">
        <h4 className="section-title">Settings</h4>
        {data.kind === "trigger.schedule" ? (
          <ScheduleEditor key={id} config={data.config} schema={d.configSchema as FieldSchema} onChange={(key, value) => updateConfig(id, key, value)} />
        ) : <SchemaForm
          schema={d.configSchema as FieldSchema}
          value={data.config}
          onChange={(key, value) => updateConfig(id, key, value)}
          placeholders={defaultModel ? { model: `${defaultModel} (default)` } : undefined}
        />}
        {canRouteErrors(d) && (
          <div className="mt-3 border-t border-line pt-3">
            <Field
              name={ON_ERROR}
              schema={ERROR_OUTPUT_FIELD}
              value={data.config[ON_ERROR] === true}
              onChange={(v) => setErrorOutput(id, v === true)}
            />
          </div>
        )}
      </section>

      {(inputsOf(d, data.config).length > 0 || outputsOf(d, data.config).length > 0) && (
        <section className="p-3">
          <h4 className="section-title">Ports</h4>
          <div className="flex flex-col gap-1">
            {inputsOf(d, data.config).map((p) => (
              <PortLine key={`in-${p.id}`} port={p} dir="in" />
            ))}
            {outputsOf(d, data.config).map((p) => (
              <PortLine key={`out-${p.id}`} port={p} dir="out" reference={`{{ nodes.${id}.output.${p.id} }}`} />
            ))}
          </div>
        </section>
      )}

      <TechnicalDetailsView id={id} kind={d.kind} />
    </div>
  );
}

/** A step's internal identifiers, for diagnostics and support (#292): folded
 * away so the header shows only what the step is and does. */
export function TechnicalDetailsView({ id, kind }: { id: string; kind: string }) {
  return (
    <details className="inspector-tech border-t border-line px-3 py-2 text-[11.5px] text-subtle" data-technical-details>
      <summary className="cursor-pointer select-none py-0.5 hover:text-text">Technical details</summary>
      <dl className="mt-1.5 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
        <dt>Step type</dt>
        <dd className="flex min-w-0 items-center gap-1">
          <code className="truncate font-mono text-text">{kind}</code>
          <CopyButton text={kind} />
        </dd>
        <dt>Step id</dt>
        <dd className="flex min-w-0 items-center gap-1">
          <code className="truncate font-mono text-text">{id}</code>
          <CopyButton text={id} />
        </dd>
      </dl>
    </details>
  );
}

const ERROR_OUTPUT_FIELD: FieldSchema = {
  type: "boolean",
  title: "Error output",
  description: "On failure, send { error, input } to an Error port instead of failing the run.",
};

function PortLine({ port, dir, reference }: { port: PortSpec; dir: "in" | "out"; reference?: string }) {
  return (
    <div className="group flex h-6 items-center gap-2">
      <span className="port-dot" data-type={port.type} />
      <span className="flex-1 truncate">{port.label}</span>
      <span className="text-[11px] text-subtle">
        {dir === "in" ? "input" : "output"} · {PORT_TYPE_LABELS[port.type]}
        {port.multiple ? " · many" : ""}
      </span>
      {reference && (
        <span className="opacity-0 transition-opacity group-hover:opacity-100">
          <CopyButton text={reference} title={`Copy ${reference} for use in templates`} />
        </span>
      )}
    </div>
  );
}

function MultiSelection({ count }: { count: number }) {
  return (
    <div className="flex flex-col gap-3 p-3">
      <p className="font-medium">{count} nodes selected</p>
      <div className="flex gap-2">
        <button onClick={duplicateSelection} className="btn">
          <Copy size={13} /> Duplicate
        </button>
        <button onClick={deleteSelection} className="btn">
          <Trash2 size={13} /> Delete
        </button>
      </div>
    </div>
  );
}

const SHORTCUTS: [string, string][] = [
  ["Run / Stop", "⌘↵"],
  ["Add node", "/"],
  ["Command menu", "⌘K"],
  ["Ask AI", "⌘J"],
  ["Undo / Redo", "⌘Z  ⇧⌘Z"],
  ["Duplicate", "⌘D"],
  ["Copy / Paste", "⌘C  ⌘V"],
  ["Select all", "⌘A"],
  ["Delete", "⌫"],
  ["Fit view", "F"],
  ["Pan", "Space + drag"],
  ["Free move (no snap)", "⌥ + drag"],
];

function Empty() {
  const counts = useGraph(useShallow((s) => [s.nodes.length, s.edges.length]));
  return (
    <div className="flex flex-col gap-5 p-3">
      <div className="flex flex-col items-center gap-2 py-6 text-center">
        <SlidersHorizontal size={18} className="text-subtle" />
        <p className="text-muted">Select a node to configure it.</p>
        <p className="text-[12px] text-subtle">
          {counts[0]} nodes · {counts[1]} connections
        </p>
      </div>
      <section>
        <h4 className="section-title">Shortcuts</h4>
        <dl className="flex flex-col gap-1.5">
          {SHORTCUTS.map(([label, keys]) => (
            <div key={label} className="flex items-center justify-between">
              <dt className="text-muted">{label}</dt>
              <dd className="flex gap-1">
                {keys.split("  ").map((k) => (
                  <kbd key={k} className="kbd">
                    {k}
                  </kbd>
                ))}
              </dd>
            </div>
          ))}
        </dl>
      </section>
    </div>
  );
}
