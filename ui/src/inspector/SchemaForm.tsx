// Renders a form from a node's JSON Schema config (the subset our node
// descriptors use: string / enum / number / integer / boolean / arrays of
// strings or flat objects, plus `x-widget` and `x-order` hints).
import { Fragment, useEffect, useId, useState } from "react";
import { Minus, Plus } from "lucide-react";
import clsx from "clsx";
import type { JsonValue } from "../lib/types";
import { useAi } from "../store/ai";
import { useConnections } from "../store/connections";
import { MailFolderPicker } from "../components/Outlook";
import { NotionDataSourcePicker, NotionRulesEditor, NotionWriteTarget } from "../components/Notion";
import { useMcp } from "../store/mcp";
import { useWorkflows } from "../store/workflows";
import { FormFieldsEditor } from "./FormFieldsEditor";
import { AskedFieldsNote, EmailFieldPicker, EventPicker, FindFiltersEditor, ListPicker, MiniAppPicker } from "./MiniAppPickers";

export interface FieldSchema {
  type?: "string" | "number" | "integer" | "boolean" | "array" | "object";
  title?: string;
  description?: string;
  enum?: string[];
  default?: JsonValue;
  minimum?: number;
  maximum?: number;
  items?: FieldSchema;
  properties?: Record<string, FieldSchema>;
  "x-widget"?:
    | "textarea"
    | "code"
    | "template"
    | "secret"
    | "connection"
    | "workflow"
    | "mcp_server"
    | "mcp_tool"
    | "mcp_tools"
    | "mail_folder"
    | "mail_label"
    | "notion_data_source"
    | "notion_rules"
    | "notion_create_target"
    | "notion_update_target"
    | "form_fields"
    | "mini_app"
    | "mini_app_ask"
    | "mini_app_filters"
    | "mini_app_email_field"
    | "event"
    | "list";
  /** Set by another field's widget (e.g. a folder's name with its id); not shown. */
  "x-hidden"?: boolean;
  /** Shown only once this sibling setting is set (non-empty). */
  "x-requires"?: string;
  "x-order"?: string[];
  "x-placeholder"?: string;
  /** Offered in a dropdown; any other value is allowed too. */
  "x-suggestions"?: string[];
}

type Obj = Record<string, JsonValue>;

/** A webhook set to reply "after run" sends the run's own result, so its
 * custom reply status and body don't apply (#279). They stay saved and come
 * back when the reply mode is switched to "immediately". */
const AFTER_RUN_REPLY_FIELDS = ["responseStatus", "responseBody"];

export function repliesAfterRun(schema: FieldSchema, value: Obj): boolean {
  const respond = schema.properties?.respond;
  if (!respond?.enum?.includes("after run")) return false;
  return (value.respond ?? respond.default) === "after run";
}

export function orderedKeys(schema: FieldSchema): string[] {
  const keys = Object.keys(schema.properties ?? {});
  const order = schema["x-order"] ?? [];
  return [...order.filter((k) => keys.includes(k)), ...keys.filter((k) => !order.includes(k))];
}

export function SchemaForm({
  schema,
  value,
  onChange,
  placeholders,
}: {
  schema: FieldSchema;
  value: Obj;
  onChange: (key: string, value: JsonValue) => void;
  /** Overrides `x-placeholder` per field (e.g. the resolved default model). */
  placeholders?: Record<string, string>;
}) {
  const afterRun = repliesAfterRun(schema, value);
  const keys = orderedKeys(schema).filter((k) => {
    const p = schema.properties![k];
    if (p["x-hidden"]) return false;
    if (afterRun && AFTER_RUN_REPLY_FIELDS.includes(k)) return false;
    const needs = p["x-requires"];
    return !needs || (value[needs] != null && value[needs] !== "" && value[needs] !== false);
  });
  if (keys.length === 0) return <p className="text-muted">This node has no settings.</p>;
  return (
    <div className="flex flex-col gap-4">
      {keys.map((key) => (
        <Fragment key={key}>
        <Field
          schema={
            placeholders?.[key] ? { ...schema.properties![key], "x-placeholder": placeholders[key] } : schema.properties![key]
          }
          name={key}
          value={value[key] ?? schema.properties![key].default ?? null}
          onChange={(v) => {
            onChange(key, v);
            if (key === "connection" && schema.properties?.dataSource?.["x-widget"] === "notion_data_source") {
              for (const field of ["dataSource", "dataSourceName", "workspace", "workspaceName"]) onChange(field, "");
            }
          }}
          notionRead={schema.properties?.dataSource?.["x-widget"] === "notion_data_source"}
          onPatch={(patch) => Object.entries(patch).forEach(([k, v]) => onChange(k, v))}
          siblings={value}
        />
        {key === "respond" && afterRun && <AfterRunReplyHint />}
        </Fragment>
      ))}
    </div>
  );
}

/** Stands in for the reply status and body while the webhook replies after the run (#279). */
export function AfterRunReplyHint() {
  return (
    <p className="-mt-2 rounded-md border border-line bg-bg px-3 py-2 text-[12px] text-muted" data-after-run-reply-hint>
      The workflow supplies the reply: the run's Display outputs, with 200 when it succeeds (500 if it fails, 504 if it's still
      going after 30 s). A custom response status and body apply only when replying immediately, and are kept for then.
    </p>
  );
}

export function Field({
  schema,
  name,
  value,
  onChange,
  compact,
  siblings,
  onPatch,
  notionRead,
}: {
  schema: FieldSchema;
  name: string;
  value: JsonValue;
  onChange: (v: JsonValue) => void;
  compact?: boolean;
  /** The rest of the config, for pickers that depend on another field. */
  siblings?: Obj;
  /** Sets several config fields at once (a picker that fills hidden ones). */
  onPatch?: (patch: Record<string, JsonValue>) => void;
  notionRead?: boolean;
}) {
  const id = useId();
  const label = schema.title ?? name;
  const control = (
    <Control id={id} schema={schema} value={value} onChange={onChange} label={label} siblings={siblings} onPatch={onPatch} notionRead={notionRead} />
  );
  if (compact) return control;
  if (schema.type === "boolean") {
    return (
      <div className="flex items-start justify-between gap-3">
        <div className="flex flex-col gap-0.5">
          <label htmlFor={id} className="font-medium">
            {label}
          </label>
          {schema.description && <p className="text-[12px] text-subtle">{schema.description}</p>}
        </div>
        {control}
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={id} className="font-medium">
        {label}
      </label>
      {control}
      {schema.description && <p className="text-[12px] text-subtle">{schema.description}</p>}
    </div>
  );
}

function Control({
  id,
  schema,
  value,
  onChange,
  label,
  siblings,
  onPatch,
  notionRead,
}: {
  id: string;
  schema: FieldSchema;
  value: JsonValue;
  onChange: (v: JsonValue) => void;
  label: string;
  siblings?: Obj;
  onPatch?: (patch: Record<string, JsonValue>) => void;
  notionRead?: boolean;
}) {
  const server = typeof siblings?.server === "string" ? siblings.server : "";
  if (schema["x-widget"] === "notion_rules") {
    return <NotionRulesEditor value={value} siblings={siblings ?? {}} onChange={onChange} />;
  }
  if (schema["x-widget"] === "form_fields") {
    // Ask with mini app asks with the app's fields instead.
    const asks = typeof siblings?.miniApp === "string" ? siblings.miniApp.trim() : "";
    if (asks) return <AskedFieldsNote app={asks} />;
    return <FormFieldsEditor value={value} onChange={onChange} />;
  }
  if (schema["x-widget"] === "mini_app_filters") {
    return <FindFiltersEditor value={value} app={typeof siblings?.miniApp === "string" ? siblings.miniApp : ""} onChange={onChange} />;
  }
  if (schema["x-widget"] === "mcp_tools") {
    return <McpToolsPicker server={server} value={Array.isArray(value) ? value.map(String) : []} onChange={onChange} />;
  }
  switch (schema.type) {
    case "boolean":
      return (
        <button
          id={id}
          role="switch"
          aria-checked={value === true}
          onClick={() => onChange(!(value === true))}
          className="switch"
        >
          <span />
        </button>
      );
    case "number":
    case "integer":
      return <NumberControl id={id} schema={schema} value={value} onChange={onChange} />;
    case "array":
      return <ArrayControl schema={schema} value={Array.isArray(value) ? value : []} onChange={onChange} label={label} />;
    case "string":
    default: {
      const text = typeof value === "string" ? value : value == null ? "" : JSON.stringify(value);
      if (schema.enum) {
        return (
          <select id={id} value={text} onChange={(e) => onChange(e.target.value)} className="field">
            {schema.enum.map((o) => (
              <option key={o} value={o}>
                {o}
              </option>
            ))}
          </select>
        );
      }
      const widget = schema["x-widget"];
      if (widget === "secret") return <SecretInput id={id} value={text} onChange={onChange} placeholder={schema["x-placeholder"]} />;
      if (widget === "connection") return <ConnectionPicker id={id} value={text} onChange={onChange} notionOnly={notionRead} />;
      if (widget === "mail_folder")
        return (
          <MailFolderPicker id={id} value={text} siblings={siblings ?? {}} onPatch={onPatch ?? ((p) => onChange(p.folder ?? ""))} />
        );
      if (widget === "mail_label")
        return (
          <MailFolderPicker
            id={id}
            value={text}
            siblings={siblings ?? {}}
            onPatch={onPatch ?? ((p) => onChange(p.label ?? ""))}
            service="gmail"
          />
        );
      if ((widget === "notion_create_target" || widget === "notion_update_target") && onPatch)
        return <NotionWriteTarget id={id} value={text} siblings={siblings ?? {}} onPatch={onPatch} allowDatabase={widget === "notion_create_target"} />;
      if (widget === "notion_data_source")
        return (
          <NotionDataSourcePicker
            id={id}
            value={text}
            siblings={siblings ?? {}}
            onPatch={onPatch ?? ((p) => onChange(p.dataSource ?? ""))}
          />
        );
      if (widget === "workflow") return <WorkflowPicker id={id} value={text} onChange={onChange} />;
      if (widget === "mini_app")
        return <MiniAppPicker id={id} value={text} siblings={siblings ?? {}} onPatch={onPatch ?? ((p) => onChange(p.miniApp ?? ""))} />;
      if (widget === "mini_app_ask")
        // Wait for answers keeps its own `fields` (a form): the picker leaves them be.
        return <MiniAppPicker id={id} value={text} siblings={{}} onPatch={(p) => onChange(p.miniApp ?? "")} optional />;
      if (widget === "event") return <EventPicker id={id} value={text} onChange={onChange} />;
      if (widget === "list") return <ListPicker id={id} value={text} onChange={onChange} />;
      if (widget === "mini_app_email_field")
        return <EmailFieldPicker id={id} value={text} app={typeof siblings?.miniApp === "string" ? siblings.miniApp : ""} onChange={onChange} />;
      if (widget === "mcp_server") return <McpServerPicker id={id} value={text} onChange={onChange} />;
      if (widget === "mcp_tool") return <McpToolPicker id={id} server={server} value={text} onChange={onChange} />;
      if (widget) {
        return (
          <textarea
            id={id}
            value={text}
            onChange={(e) => onChange(e.target.value)}
            placeholder={schema["x-placeholder"]}
            spellCheck={widget === "textarea"}
            rows={widget === "code" ? 6 : widget === "textarea" ? 4 : 2}
            className={clsx("field resize-y py-1.5", widget !== "textarea" && "font-mono text-[12px]")}
          />
        );
      }
      const suggestions = schema["x-suggestions"];
      return (
        <>
          <input
            id={id}
            value={text}
            onChange={(e) => onChange(e.target.value)}
            placeholder={schema["x-placeholder"]}
            list={suggestions ? `${id}-options` : undefined}
            spellCheck={false}
            autoCorrect="off"
            autoCapitalize="off"
            className="field placeholder:text-subtle"
          />
          {suggestions && (
            <datalist id={`${id}-options`}>
              {suggestions.map((o) => (
                <option key={o} value={o} />
              ))}
            </datalist>
          )}
        </>
      );
    }
  }
}

/** A masked text field with a show/hide toggle. */
function SecretInput({ id, value, onChange, placeholder }: { id: string; value: string; onChange: (v: JsonValue) => void; placeholder?: string }) {
  const [shown, setShown] = useState(false);
  return (
    <div className="relative">
      <input
        id={id}
        type={shown ? "text" : "password"}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        spellCheck={false}
        autoComplete="off"
        className="field pr-12 font-mono text-[12px] placeholder:font-sans placeholder:text-subtle"
      />
      {value && (
        <button
          type="button"
          onClick={() => setShown((v) => !v)}
          className="absolute right-1 top-1/2 -translate-y-1/2 rounded px-1.5 py-0.5 text-[11px] text-subtle hover:bg-hover hover:text-text"
        >
          {shown ? "Hide" : "Show"}
        </button>
      )}
    </div>
  );
}

function NumberControl({
  id,
  schema,
  value,
  onChange,
}: {
  id: string;
  schema: FieldSchema;
  value: JsonValue;
  onChange: (v: JsonValue) => void;
}) {
  const n = typeof value === "number" ? value : Number(schema.default ?? 0);
  const step = schema.type === "integer" ? 1 : (schema.maximum ?? 10) - (schema.minimum ?? 0) <= 2 ? 0.05 : 0.1;
  const clamp = (v: number) => Math.min(schema.maximum ?? Infinity, Math.max(schema.minimum ?? -Infinity, v));
  const slider = schema.minimum !== undefined && schema.maximum !== undefined && schema.maximum - schema.minimum <= 2;
  return (
    <div className="flex items-center gap-2">
      {slider && (
        <input
          type="range"
          min={schema.minimum}
          max={schema.maximum}
          step={step}
          value={n}
          onChange={(e) => onChange(Number(e.target.value))}
          className="range flex-1"
        />
      )}
      <input
        id={id}
        type="number"
        value={Number.isFinite(n) ? n : ""}
        min={schema.minimum}
        max={schema.maximum}
        step={step}
        onChange={(e) => {
          if (e.target.value === "") return;
          const v = clamp(Number(e.target.value));
          onChange(schema.type === "integer" ? Math.round(v) : v);
        }}
        className={clsx("field tabular-nums", slider ? "w-[72px]" : "w-full")}
      />
    </div>
  );
}

function ArrayControl({
  schema,
  value,
  onChange,
  label,
}: {
  schema: FieldSchema;
  value: JsonValue[];
  onChange: (v: JsonValue) => void;
  label: string;
}) {
  const item = schema.items ?? { type: "string" };
  const isObject = item.type === "object";
  const blank = (): JsonValue =>
    isObject
      ? Object.fromEntries(orderedKeys(item).map((k) => [k, item.properties![k].default ?? (item.properties![k].enum?.[0] ?? "")]))
      : "";
  const set = (i: number, v: JsonValue) => onChange(value.map((x, j) => (j === i ? v : x)));
  const keys = isObject ? orderedKeys(item) : [];

  return (
    <div className="flex flex-col gap-1.5">
      {isObject && value.length > 0 && (
        <div className="grid gap-1.5 pr-7 text-[11px] text-subtle" style={{ gridTemplateColumns: `repeat(${keys.length}, 1fr)` }}>
          {keys.map((k) => (
            <span key={k}>{item.properties![k].title ?? k}</span>
          ))}
        </div>
      )}
      {value.map((v, i) => (
        <div key={i} className="flex items-center gap-1.5">
          {isObject ? (
            <div className="grid flex-1 gap-1.5" style={{ gridTemplateColumns: `repeat(${keys.length}, 1fr)` }}>
              {keys.map((k) => {
                const obj = (v && typeof v === "object" && !Array.isArray(v) ? v : {}) as Obj;
                return (
                  <Field
                    key={k}
                    compact
                    name={k}
                    schema={item.properties![k]}
                    value={obj[k] ?? ""}
                    onChange={(nv) => set(i, { ...obj, [k]: nv })}
                  />
                );
              })}
            </div>
          ) : (
            <div className="flex-1">
              <Field compact name={`${label} ${i + 1}`} schema={item} value={v} onChange={(nv) => set(i, nv)} />
            </div>
          )}
          <button
            title="Remove"
            onClick={() => onChange(value.filter((_, j) => j !== i))}
            className="grid size-6 shrink-0 place-items-center rounded text-subtle transition-colors hover:bg-hover hover:text-text"
          >
            <Minus size={13} />
          </button>
        </div>
      ))}
      <button
        onClick={() => onChange([...value, blank()])}
        className="flex h-7 items-center gap-1.5 self-start rounded-md px-1.5 text-muted transition-colors hover:bg-hover hover:text-text"
      >
        <Plus size={13} /> Add {isObject ? "row" : "item"}
      </button>
    </div>
  );
}

/** Picks a connection by name (Settings → Connections). A name that no
 * longer exists stays selected, flagged, so a run's error makes sense. */
function ConnectionPicker({ id, value, onChange, notionOnly }: { id: string; value: string; onChange: (v: JsonValue) => void; notionOnly?: boolean }) {
  const connections = useConnections((s) => s.list);
  const list = notionOnly ? connections.filter((connection) => connection.kind === "notion") : connections;
  const loaded = useConnections((s) => s.loaded);
  useEffect(() => {
    if (!loaded) void useConnections.getState().load();
  }, [loaded]);
  const missing = value !== "" && loaded && !list.some((c) => c.name === value);
  return (
    <div className="flex flex-col gap-1">
      <select id={id} value={value} onChange={(e) => onChange(e.target.value)} className="field">
        <option value="">None</option>
        {list.map((c) => (
          <option key={c.id} value={c.name}>
            {c.name} —{" "}
            {c.kind === "microsoft"
              ? `Outlook · ${c.account ?? "not signed in"}`
              : c.kind === "google"
                ? `Gmail · ${c.account ?? "not signed in"}`
              : c.kind === "notion"
                ? `Notion · ${c.account ?? "no token"}`
                : c.hostAllowlist.join(", ")}
          </option>
        ))}
        {missing && <option value={value}>{value} (missing)</option>}
      </select>
      {!notionOnly && (missing || (loaded && list.length === 0)) && (
        <button
          type="button"
          onClick={() => useAi.getState().openSettings("connections")}
          className="self-start text-[11.5px] text-subtle underline-offset-2 hover:text-text hover:underline"
        >
          {missing ? `No connection named “${value}”. Add it in Settings → Connections` : "Add one in Settings → Connections"}
        </button>
      )}
    </div>
  );
}

/** A saved workflow, by id, for Call workflow nodes. */
function WorkflowPicker({ id, value, onChange }: { id: string; value: string; onChange: (v: JsonValue) => void }) {
  const list = useWorkflows((s) => s.list);
  const current = useWorkflows((s) => s.currentId);
  // The copilot may name a workflow; the runtime takes an id or a name.
  const selected = list.find((w) => w.id === value || w.name === value)?.id ?? value;
  const known = list.some((w) => w.id === selected);
  return (
    <select id={id} value={selected} onChange={(e) => onChange(e.target.value)} className="field">
      <option value="">Pick a workflow…</option>
      {list.map((w) => (
        <option key={w.id} value={w.id}>
          {w.name}
          {w.id === current ? " (this one)" : ""}
        </option>
      ))}
      {value !== "" && !known && <option value={value}>{value} (missing)</option>}
    </select>
  );
}

/** Loads the MCP server list once, and a server's tools when it's picked. */
function useMcpTools(server: string) {
  const loaded = useMcp((s) => s.loaded);
  const tools = useMcp((s) => (server ? s.tools[server] : undefined));
  useEffect(() => {
    if (!loaded) void useMcp.getState().load();
  }, [loaded]);
  useEffect(() => {
    if (server) void useMcp.getState().loadTools(server);
  }, [server]);
  return tools;
}

function SettingsLink({ children }: { children: string }) {
  return (
    <button
      type="button"
      onClick={() => useAi.getState().setOpen(true)}
      className="self-start text-left text-[11.5px] text-subtle underline-offset-2 hover:text-text hover:underline"
    >
      {children}
    </button>
  );
}

/** An MCP server by name (Settings → MCP servers). */
function McpServerPicker({ id, value, onChange }: { id: string; value: string; onChange: (v: JsonValue) => void }) {
  const list = useMcp((s) => s.list);
  const loaded = useMcp((s) => s.loaded);
  useMcpTools("");
  const missing = value !== "" && loaded && !list.some((s) => s.name === value);
  return (
    <div className="flex flex-col gap-1">
      <select id={id} value={value} onChange={(e) => onChange(e.target.value)} className="field">
        <option value="">Pick a server…</option>
        {list.map((s) => (
          <option key={s.name} value={s.name}>
            {s.name}
          </option>
        ))}
        {missing && <option value={value}>{value} (missing)</option>}
      </select>
      {(missing || (loaded && list.length === 0)) && (
        <SettingsLink>{missing ? `No MCP server named “${value}”. Add it in Settings → MCP servers` : "Add one in Settings → MCP servers"}</SettingsLink>
      )}
    </div>
  );
}

/** One of the picked server's tools; free text until the list arrives. */
function McpToolPicker({ id, server, value, onChange }: { id: string; server: string; value: string; onChange: (v: JsonValue) => void }) {
  const tools = useMcpTools(server);
  if (!server) return <p className="text-[12px] text-subtle">Pick a server first.</p>;
  if (!tools || "error" in tools) {
    return (
      <div className="flex flex-col gap-1">
        <input id={id} value={value} onChange={(e) => onChange(e.target.value)} placeholder="tool_name" spellCheck={false} className="field font-mono text-[12px]" />
        {tools && <p className="text-[11.5px] text-[var(--danger)]">{tools.error}</p>}
      </div>
    );
  }
  const picked = tools.find((t) => t.name === value);
  return (
    <div className="flex flex-col gap-1">
      <select id={id} value={value} onChange={(e) => onChange(e.target.value)} className="field">
        <option value="">Pick a tool…</option>
        {tools.map((t) => (
          <option key={t.name} value={t.name}>
            {t.name}
          </option>
        ))}
        {value !== "" && !picked && <option value={value}>{value} (missing)</option>}
      </select>
      {picked?.description && <p className="text-[12px] text-subtle">{picked.description}</p>}
    </div>
  );
}

/** Which of the server's tools an agent gets; none ticked means all. */
function McpToolsPicker({ server, value, onChange }: { server: string; value: string[]; onChange: (v: JsonValue) => void }) {
  const tools = useMcpTools(server);
  if (!server) return <p className="text-[12px] text-subtle">Pick a server first.</p>;
  if (!tools) return <p className="text-[12px] text-subtle">Starting “{server}” to list its tools…</p>;
  if ("error" in tools) {
    return (
      <div className="flex flex-col gap-1">
        <p className="text-[11.5px] text-[var(--danger)]">{tools.error}</p>
        <button type="button" onClick={() => void useMcp.getState().loadTools(server, true)} className="btn h-7 self-start">
          Try again
        </button>
      </div>
    );
  }
  const names = new Set(value);
  const stale = value.filter((v) => !tools.some((t) => t.name === v));
  const toggle = (name: string) => onChange(names.has(name) ? value.filter((v) => v !== name) : [...value, name]);
  return (
    <div className="flex flex-col gap-1">
      <p className="text-[12px] text-subtle">{value.length ? `${value.length} of ${tools.length} tools` : `All ${tools.length} tools; tick some to offer only those`}</p>
      {[...tools.map((t) => ({ name: t.name, description: t.description })), ...stale.map((name) => ({ name, description: "(missing)" }))].map((t) => (
        <label key={t.name} className="flex items-start gap-2 text-[12.5px]">
          <input type="checkbox" checked={names.has(t.name)} onChange={() => toggle(t.name)} className="mt-[3px]" />
          <span className="min-w-0">
            <span className="font-mono">{t.name}</span>
            {t.description && <span className="text-subtle"> — {t.description}</span>}
          </span>
        </label>
      ))}
    </div>
  );
}
