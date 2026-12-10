import { useEffect, useState } from "react";
import { Database, Flag, KeyRound, Plus, RefreshCw, X } from "lucide-react";
import clsx from "clsx";
import { notionTokenError } from "../lib/errors";
import { api, realBackend } from "../lib/ipc";
import { toast } from "../store/toast";
import { useConnections } from "../store/connections";
import type { ConnectionStatus, JsonValue, NotionDataSources, NotionProperty } from "../lib/types";

/** Notion's mark, drawn plainly: an N in a rounded square. */
export function NotionMark({ size = 13 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <rect x="1.5" y="1.5" width="13" height="13" rx="2.5" stroke="currentColor" strokeWidth="1.4" />
      <path d="M5.5 11V5l5 6V5" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** What a Notion integration lets MiniCoder do, said before the token is
 * saved. */
export function NotionAccess({ approvedWrites = false }: { approvedWrites?: boolean }) {
  return (
    <ul className="flex list-disc flex-col gap-1 pl-4 text-[12px] leading-relaxed text-muted" data-notion-access>
      <li>
        The token reaches <b className="font-medium text-text">only the pages and databases you share with the integration</b>, from
        each page's <b className="font-medium text-text">Actions → More → Connections</b> menu in Notion.
      </li>
      <li>
        Read-only by default. MiniCoder reads <b className="font-medium text-text">only the database each routine is bound to</b>: titles,
        properties, edit times and links, not page bodies.{" "}
        {approvedWrites ? (
          <>
            With approved writes enabled, an opted-in saved manual workflow writes{" "}
            <b className="font-medium text-text">only after you approve the target and proposed change</b>.
          </>
        ) : (
          <>
            With approved writes off, it does not write; an opted-in saved manual workflow writes{" "}
            <b className="font-medium text-text">only after you approve the target and proposed change</b>.
          </>
        )}
      </li>
      <li>The token is kept in your system keychain and sent only to Notion's API. Remove the integration any time in Notion.</li>
    </ul>
  );
}

/** **Connect Notion**: how to make an internal integration and share a
 * database or page with it, then a token check that names the workspace. */
function WriteAccess({ enabled, onChange }: { enabled: boolean; onChange: (enabled: boolean) => void }) {
  return (
    <label className="flex items-start gap-2 text-[12.5px]">
      <input type="checkbox" checked={enabled} onChange={(e) => onChange(e.target.checked)} className="mt-[3px]" />
      <span>
        Allow approved Notion writes
        {enabled && (
          <span className="block text-muted">
            Enable Insert content for creation or Update content for updates in Notion. Share only the targets this integration needs. Notion
            checks permissions when the approved action runs.
          </span>
        )}
      </span>
    </label>
  );
}

/** A token check's failure: the message, and Notion's own answer folded
 * under Diagnostics when there is one (#287). */
export function NotionTokenErrorView({ message, detail }: { message: string; detail: string | null }) {
  return (
    <div className="flex flex-col gap-1" role="alert" data-notion-error>
      <p className="text-[11.5px] text-[var(--danger)]">{message}</p>
      {detail && (
        <details className="text-[11px] text-subtle" data-notion-error-detail>
          <summary className="cursor-pointer select-none hover:text-text">Diagnostics</summary>
          <code className="mt-1 block break-words font-mono text-[10.5px]">{detail}</code>
        </details>
      )}
    </div>
  );
}

export function NotionConnect({ onDone, onConnected, initialApprovedWrites = false }: {
  onDone: () => void;
  onConnected?: (connection: ConnectionStatus | undefined) => void;
  initialApprovedWrites?: boolean;
}) {
  const [token, setToken] = useState("");
  const [approvedWrites, setApprovedWrites] = useState(initialApprovedWrites);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<{ message: string; detail: string | null } | null>(null);
  const connect = async () => {
    setChecking(true);
    setError(null);
    try {
      const previous = useConnections.getState().list;
      const list = await api.notionConnect(token.trim(), null, approvedWrites);
      const notions = list.filter((connection) => connection.kind === "notion");
      const added = notions.find((connection) => !previous.some((entry) => entry.id === connection.id))
        ?? (notions.length === 1 ? notions[0] : undefined);
      useConnections.setState({ list, loaded: true });
      toast(added?.account ? `Notion connected: ${added.account}` : "Notion connected");
      onConnected?.(added);
      onDone();
    } catch (e) {
      setError(notionTokenError(e));
    } finally {
      setChecking(false);
    }
  };
  return (
    <section className="rounded-lg border border-line" data-notion-connect>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">
          <NotionMark />
        </span>
        <div className="min-w-0 flex-1">
          <div className="text-[13px] font-medium">Connect Notion</div>
          <div className="text-[12px] text-muted" data-notion-subtitle>
            {approvedWrites
              ? "Read shared pages and databases, or write in an opted-in saved manual workflow after you approve the target and proposed change."
              : "Read a database you share with a Notion integration. Read-only by default; approved manual writes are opt-in."}
          </div>
        </div>
      </div>
      <div className="flex flex-col gap-3 border-t border-line px-4 py-3">
        <ol className="flex list-decimal flex-col gap-1 pl-4 text-[12.5px] leading-relaxed" data-notion-steps>
          <li>
            In Notion, open{" "}
            <a
              href="https://www.notion.so/profile/integrations"
              target="_blank"
              rel="noreferrer noopener"
              className="underline underline-offset-2 hover:text-text"
            >
              Integrations
            </a>{" "}
            and choose <b className="font-medium">New connection → API token</b>.
          </li>
          {approvedWrites ? (
            <li>
              Under content capabilities, keep <b className="font-medium">Read content</b> enabled and turn on{" "}
              <b className="font-medium">Insert content</b> for creation or <b className="font-medium">Update content</b> for updates, then
              copy the API token.
            </li>
          ) : (
            <li>
              Under content capabilities, leave only <b className="font-medium">Read content</b> enabled. Turn off{" "}
              <b className="font-medium">Insert content</b> and <b className="font-medium">Update content</b>, then copy the API token.
            </li>
          )}
          <li>
            {approvedWrites ? "Open each page or database to share" : "Open the database to read"}, then{" "}
            <b className="font-medium">Actions → More → Connections</b> and add the integration.
          </li>
        </ol>
        <NotionAccess approvedWrites={approvedWrites} />
        {!onConnected && <WriteAccess enabled={approvedWrites} onChange={setApprovedWrites} />}
        <label className="grid grid-cols-[112px_1fr] items-center gap-3">
          <span className="text-[12.5px] text-muted">Token</span>
          <input
            type="password"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && token.trim() && void connect()}
            placeholder="ntn_…"
            autoComplete="off"
            spellCheck={false}
            className="field font-mono text-[12px] placeholder:font-sans"
            data-notion-token
          />
        </label>
        {error && <NotionTokenErrorView message={error.message} detail={error.detail} />}
        <div className="flex justify-end gap-2 pt-1">
          <button onClick={onDone} className="btn h-[30px] text-muted">
            Cancel
          </button>
          <button
            onClick={() => void connect()}
            disabled={!realBackend || checking || !token.trim()}
            className="btn-primary disabled:opacity-50"
            title={realBackend ? undefined : "Connecting Notion needs the real backend"}
          >
            {checking ? "Checking…" : "Check and save"}
          </button>
        </div>
      </div>
    </section>
  );
}

/** A Notion connection: its workspace and bot, a rename, **Replace token**
 * and Delete. */
export function NotionCard({ status }: { status: ConnectionStatus }) {
  const { update, remove } = useConnections.getState();
  const [name, setName] = useState(status.name);
  const [confirming, setConfirming] = useState(false);
  const [replacing, setReplacing] = useState(false);
  const [token, setToken] = useState("");
  const [approvedWrites, setApprovedWrites] = useState(false);
  const [checking, setChecking] = useState(false);
  const ready = status.hasValue;
  const replace = async () => {
    setChecking(true);
    try {
      const list = await api.notionConnect(token.trim(), status.id, approvedWrites);
      useConnections.setState({ list, loaded: true });
      toast(`New token saved for ${status.name}`);
      setReplacing(false);
      setToken("");
    } catch (e) {
      toast(notionTokenError(e).message, 6000);
    } finally {
      setChecking(false);
    }
  };
  return (
    <section className="rounded-lg border border-line" data-connection={status.name}>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">
          <NotionMark />
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate font-mono text-[13px] font-medium">{status.name}</div>
          <div className="truncate text-[12px] text-muted">Notion · {status.account ?? "no token saved"}</div>
        </div>
        <span className="key-status" data-ready={ready}>
          <span className="key-status-dot" />
          {ready ? "Token saved" : "Set a token"}
        </span>
      </div>
      <div className="flex flex-col gap-3 border-t border-line px-4 py-3">
        <label className="grid grid-cols-[112px_1fr] items-center gap-3">
          <span className="text-[12.5px] text-muted">Name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} spellCheck={false} className="field font-mono text-[12px]" />
        </label>
        <div className="grid grid-cols-[112px_1fr] items-start gap-3">
          <span className="text-[12.5px] text-muted">Access</span>
          <span className="text-[12px] leading-relaxed text-muted" data-notion-card-access>
            {status.notionWriteWorkspace
              ? "Pages and databases shared with the integration; each routine reads only the database it's bound to (never page bodies), and an opted-in saved manual workflow writes only after you approve the target and proposed change."
              : "Databases shared with the integration; each routine reads only the one it's bound to, never page bodies."}{" "}
            Sent only to <span className="font-mono">{status.hostAllowlist.join(", ")}</span>.
          </span>
        </div>
        {status.notionWriteWorkspace ? (
          <div className="text-[12px] text-muted">
            Approved writes enabled · Workspace ID <code className="select-all">{status.notionWriteWorkspace}</code>
          </div>
        ) : ready && <div className="text-[12px] text-muted">Read only</div>}
        {replacing && <WriteAccess enabled={approvedWrites} onChange={setApprovedWrites} />}
        {replacing && (
          <label className="grid grid-cols-[112px_1fr] items-center gap-3">
            <span className="text-[12.5px] text-muted">New token</span>
            <input
              type="password"
              value={token}
              onChange={(e) => setToken(e.target.value)}
              placeholder="ntn_… (same workspace)"
              autoComplete="off"
              spellCheck={false}
              className="field font-mono text-[12px] placeholder:font-sans"
            />
          </label>
        )}
        <div className="flex justify-end gap-2 pt-1">
          <button
            onClick={() => (confirming ? void remove(status.id) : setConfirming(true))}
            onBlur={() => setConfirming(false)}
            className={clsx("btn h-[30px]", confirming ? "text-[var(--danger)]" : "text-muted")}
          >
            {confirming ? "Click again to delete" : "Delete"}
          </button>
          {replacing ? (
            <button onClick={() => void replace()} disabled={checking || !token.trim()} className="btn h-[30px] disabled:opacity-50">
              <KeyRound size={12} /> {checking ? "Checking…" : "Check and save"}
            </button>
          ) : (
            <button onClick={() => setReplacing(true)} className="btn h-[30px]">
              <KeyRound size={12} /> Replace token
            </button>
          )}
          <button
            onClick={() => {
              const { hasValue: _, account: __, scope: ___, ...connection } = status;
              void update({ ...connection, name: name.trim() }, null);
            }}
            disabled={name.trim() === status.name || !name.trim()}
            className="btn-primary disabled:opacity-50"
          >
            Save
          </button>
        </div>
      </div>
    </section>
  );
}

/** Picks a database (data source) the node's Notion connection can reach.
 * Sets its id, its name and the workspace together, so a run reads exactly
 * that database. */
interface PickerProps {
  id: string;
  value: string;
  siblings: Record<string, unknown>;
  onPatch: (patch: Record<string, string>) => void;
}

export function NotionDataSourcePicker(props: PickerProps) {
  const connection = props.siblings.connection;
  const loaded = useConnections((state) => state.loaded);
  const entry = useConnections((state) => state.list.find((item) => item.kind === "notion" && item.name === connection));
  const [connecting, setConnecting] = useState(false);
  if (!loaded) return <p className="text-[12px] text-subtle">Loading connections…</p>;
  if (!entry?.hasValue) {
    return connecting ? (
      <NotionConnect
        onDone={() => setConnecting(false)}
        onConnected={(added) => {
          if (added) props.onPatch({ connection: added.name, dataSource: "", dataSourceName: "", workspace: "", workspaceName: "" });
        }}
      />
    ) : (
      <button type="button" className="btn self-start" onClick={() => setConnecting(true)}>Connect Notion</button>
    );
  }
  return <DatabasePicker key={entry.id} {...props} connection={entry.name} />;
}

function DatabasePicker({ id, value, siblings, onPatch, connection }: PickerProps & { connection: string }) {
  const name = typeof siblings.dataSourceName === "string" ? siblings.dataSourceName : "";
  const workspace = typeof siblings.workspaceName === "string" ? siblings.workspaceName : "";
  const [sources, setSources] = useState<NotionDataSources | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      setSources(await api.notionDataSources(connection));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };
  useEffect(() => {
    if (!value) void load();
    // The picker remounts for a new connection.
  }, [connection]);

  const choose = (id: string) => {
    const database = sources?.dataSources.find((item) => item.id === id);
    if (sources && database) onPatch({ dataSource: database.id, dataSourceName: database.name, workspace: sources.workspace, workspaceName: sources.workspaceName });
  };
  if (!sources) {
    return (
      <div className="flex flex-col gap-1.5" data-notion-picker>
        <div className="flex items-center gap-2">
          <div className="field flex min-w-0 flex-1 items-center gap-1.5 truncate text-[12.5px]" id={id}>
            <Database size={13} className="shrink-0 text-subtle" />
            {value ? (
              <span className="truncate">
                {name || value}
                {workspace && <span className="text-subtle"> · {workspace}</span>}
              </span>
            ) : (
              <span className="text-subtle">No database picked</span>
            )}
          </div>
          <button type="button" onClick={() => void load()} disabled={loading} className="btn h-[30px] shrink-0 disabled:opacity-50">
            {loading ? "Loading…" : value ? "Change" : "Pick database"}
          </button>
        </div>
        {error && <p className="text-[11.5px] text-[var(--danger)]">{error}</p>}
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-1" data-notion-picker>
      {!value && sources.dataSources.length === 1 ? (
        <button id={id} type="button" className="btn-primary self-start" aria-label={`Use ${sources.dataSources[0].name}`} onClick={() => choose(sources.dataSources[0].id)}>
          Use {sources.dataSources[0].name}
        </button>
      ) : (
        <select
          id={id}
          value={value}
          onChange={(event) => choose(event.target.value)}
          className="field"
        >
          <option value="">Pick a database…</option>
          {sources.dataSources.map((d) => (
            <option key={d.id} value={d.id}>
              {d.name}
              {d.database && d.database !== d.name ? ` (${d.database})` : ""}
            </option>
          ))}
          {value && !sources.dataSources.some((d) => d.id === value) && <option value={value}>{name || value} (not shared)</option>}
        </select>
      )}
      <button type="button" disabled={loading} onClick={() => void load()} className="btn h-[30px] self-start disabled:opacity-50">
        <RefreshCw size={12} /> {loading ? "Refreshing…" : "Refresh databases"}
      </button>
      {error && <p role="alert" className="text-[11.5px] text-[var(--danger)]">{error}</p>}
      <span className="text-[11.5px] text-subtle">
        {sources.dataSources.length === 0
          ? "No databases are shared with this integration yet: in Notion, open one and add it under Actions → More → Connections."
          : `In ${sources.workspaceName || "this workspace"}; only databases shared with the integration are listed.`}
      </span>
    </div>
  );
}

/** One **Flag when…** rule, as the node's config holds it
 * (docs/NOTION-CONNECTOR-PLAN.md, Phase 3). */
type Rule =
  | { when: "becomes"; property: string; propertyName: string; values: string[] }
  | { when: "new" }
  | { when: "due"; property: string; propertyName: string; days: number };

const WHEN: { value: Rule["when"]; label: string }[] = [
  { value: "becomes", label: "Status or select becomes" },
  { value: "new", label: "Page is new" },
  { value: "due", label: "Date is due within" },
];

function asRules(value: JsonValue): Rule[] {
  if (!Array.isArray(value)) return [];
  return value.filter((r): r is Rule => !!r && typeof r === "object" && !Array.isArray(r) && "when" in r) as Rule[];
}

/** The **Flag when…** rules editor: rules built from the bound database's
 * status, select and date properties (by property id), with values picked
 * from the property's options. A page matches if any rule does. */
export function NotionRulesEditor({
  value,
  siblings,
  onChange,
}: {
  value: JsonValue;
  siblings: Record<string, unknown>;
  onChange: (v: JsonValue) => void;
}) {
  const connection = typeof siblings.connection === "string" ? siblings.connection : "";
  const dataSource = typeof siblings.dataSource === "string" ? siblings.dataSource : "";
  const catchUp = siblings.catchUp === true;
  const rules = asRules(value);
  const [props, setProps] = useState<NotionProperty[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = async () => {
    if (!connection || !dataSource) return;
    setLoading(true);
    setError(null);
    try {
      setProps(await api.notionProperties(connection, dataSource));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };
  useEffect(() => {
    setProps(null);
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connection, dataSource]);
  const set = (next: Rule[]) => onChange(next as unknown as JsonValue);
  const update = (i: number, rule: Rule) => set(rules.map((r, j) => (j === i ? rule : r)));
  const choices = (when: Rule["when"]) =>
    (props ?? []).filter((p) => (when === "due" ? p.type === "date" : p.type === "status" || p.type === "select"));
  const blank = (when: Rule["when"]): Rule => {
    if (when === "new") return { when };
    const p = choices(when)[0];
    return when === "due"
      ? { when, property: p?.id ?? "", propertyName: p?.name ?? "", days: 3 }
      : { when, property: p?.id ?? "", propertyName: p?.name ?? "", values: [] };
  };
  if (!dataSource) return <p className="text-[12px] text-subtle">Pick a database first.</p>;
  return (
    <div className="notion-rules flex flex-col gap-2" data-notion-rules>
      {!catchUp && (
        <p className="text-[11.5px] text-[var(--danger)]">Rules compare with the last run: turn on Catch up since the last run.</p>
      )}
      {rules.length === 0 && <p className="text-[12px] text-subtle">No rules: nothing is flagged, and the step shows what changed.</p>}
      {rules.map((rule, i) => {
        const prop = rule.when === "new" ? undefined : props?.find((p) => p.id === rule.property);
        return (
          <div key={i} className="notion-rule" data-rule={rule.when}>
            <div className="flex items-center gap-1.5">
              <Flag size={12} className="shrink-0 text-subtle" />
              <select
                aria-label="Flag when"
                className="field h-[28px] min-w-0 flex-1 py-0 text-[12px]"
                value={rule.when}
                onChange={(e) => update(i, blank(e.target.value as Rule["when"]))}
              >
                {WHEN.map((w) => (
                  <option key={w.value} value={w.value}>
                    {w.label}
                  </option>
                ))}
              </select>
              <button type="button" className="notion-rule-remove" onClick={() => set(rules.filter((_, j) => j !== i))} title="Remove this rule">
                <X size={12} />
              </button>
            </div>
            {rule.when !== "new" && (
              <div className="flex items-center gap-1.5 pl-[18px]">
                <select
                  aria-label="Property"
                  className="field h-[28px] min-w-0 flex-1 py-0 text-[12px]"
                  value={rule.property}
                  onChange={(e) => {
                    const p = props?.find((x) => x.id === e.target.value);
                    if (!p) return;
                    update(i, rule.when === "due" ? { ...rule, property: p.id, propertyName: p.name } : { ...rule, property: p.id, propertyName: p.name, values: [] });
                  }}
                >
                  {!prop && <option value={rule.property}>{rule.propertyName || "Choose a property"}{props ? " (not in the database)" : ""}</option>}
                  {choices(rule.when).map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name}
                    </option>
                  ))}
                </select>
                {rule.when === "due" && (
                  <>
                    <input
                      aria-label="Days"
                      type="number"
                      min={0}
                      max={365}
                      className="field h-[28px] py-0 text-[12px]"
                      style={{ width: 64, flex: "none" }}
                      value={rule.days}
                      onChange={(e) => update(i, { ...rule, days: Math.max(0, Math.min(365, Math.round(Number(e.target.value) || 0))) })}
                    />
                    <span className="text-[12px] text-subtle">days</span>
                  </>
                )}
              </div>
            )}
            {rule.when === "becomes" && (
              <div className="notion-rule-values pl-[18px]">
                {(prop?.options ?? []).concat(rule.values.filter((v) => !prop?.options.includes(v))).map((o) => {
                  const on = rule.values.includes(o);
                  return (
                    <button
                      key={o}
                      type="button"
                      aria-pressed={on}
                      className={clsx("notion-rule-chip", on && "on")}
                      onClick={() => update(i, { ...rule, values: on ? rule.values.filter((v) => v !== o) : [...rule.values, o] })}
                    >
                      {o}
                    </button>
                  );
                })}
                {prop && prop.options.length === 0 && <span className="text-[11.5px] text-subtle">This property has no options yet.</span>}
                {rule.values.length === 0 && prop && prop.options.length > 0 && (
                  <span className="text-[11.5px] text-[var(--danger)]">Choose at least one value.</span>
                )}
              </div>
            )}
          </div>
        );
      })}
      <div className="flex items-center gap-2">
        <button type="button" className="btn h-[28px]" disabled={rules.length >= 10} onClick={() => set([...rules, blank(rules.some((r) => r.when === "becomes") ? "new" : "becomes")])}>
          <Plus size={12} /> Add rule
        </button>
        <span className="flex-1" />
        <button type="button" className="routine-quiet inline-flex items-center gap-1 text-[11.5px]" disabled={loading} onClick={() => void load()} title="Read the database's properties again">
          <RefreshCw size={11} /> {loading ? "Loading…" : "Reload properties"}
        </button>
      </div>
      {error && <p className="text-[11.5px] text-[var(--danger)]">{error}</p>}
    </div>
  );
}

type WriteTargetProps = PickerProps & { allowDatabase: boolean };

export function NotionWriteTarget(props: WriteTargetProps) {
  const connection = typeof props.siblings.connection === "string" ? props.siblings.connection : "";
  const entry = useConnections((s) => s.list.find((c) => c.name === connection && c.kind === "notion"));
  if (!entry?.notionWriteWorkspace) {
    return <p className="text-[12px] text-muted">Choose a connection with approved Notion writes enabled.</p>;
  }
  return <WriteTarget key={`${props.id}:${entry.id}:${entry.notionWriteWorkspace}`} {...props} connection={connection} workspace={entry.notionWriteWorkspace} account={entry.account ?? connection} />;
}

function WriteTarget({ id, value, siblings, onPatch, allowDatabase, connection, workspace, account }: WriteTargetProps & {
  connection: string;
  workspace: string;
  account: string;
}) {
  const [link, setLink] = useState("");
  const [resolved, setResolved] = useState<Awaited<ReturnType<typeof api.notionResolveWriteTarget>> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const normalize = (id: string) => id.replaceAll("-", "").toLowerCase();
  const matches = typeof siblings.workspace === "string" && normalize(siblings.workspace) === normalize(workspace);
  const targetName = typeof siblings.targetName === "string" ? siblings.targetName : "";
  const find = async (input: string) => {
    setError(null);
    setResolved(null);
    setBusy(true);
    try {
      const target = await api.notionResolveWriteTarget(connection, input.trim(), allowDatabase);
      if (normalize(target.workspace) !== normalize(workspace)) throw new Error("The connection’s workspace changed.");
      setResolved(target);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <span className="text-[12px] text-muted">Workspace · {account}</span>
      {value && (
        <div className="flex flex-wrap items-center gap-2">
          <p className="break-words text-[12px]">
            {matches ? (targetName || `Saved target · ${value}`) : "The saved target belongs to another workspace. Choose a target below."}
          </p>
          {allowDatabase && (
            <button type="button" className="btn" disabled={busy} onClick={() => {
              onPatch({ target: "", targetName: "", workspace: "", targetKind: "page" });
              setResolved(null);
              setLink("");
              setError(null);
            }}>Find at run time</button>
          )}
        </div>
      )}
      {allowDatabase && !value && (
        <p className="text-[12px] text-muted">MiniCoder will find a destination when you run. Set a target here to always use the same page or database.</p>
      )}
      <div className="flex gap-1.5">
        <input id={id} className="field min-w-0 flex-1" type="text" value={link} disabled={busy}
          placeholder={allowDatabase ? "Paste a Notion page or database link" : "Paste a Notion page link"}
          onChange={(e) => { setLink(e.target.value); setResolved(null); setError(null); }}
          onKeyDown={(e) => { if (e.key === "Enter" && link.trim()) { e.preventDefault(); void find(link); } }}
        />
        <button type="button" className="btn" disabled={busy || !link.trim()} onClick={() => void find(link)}>Resolve</button>
      </div>
      {value && matches && !targetName && (
        <button type="button" className="btn self-start" disabled={busy} onClick={() => void find(value)}>Resolve saved target</button>
      )}
      {error && <p role="alert" className="break-words text-[12px] text-[var(--danger)]">{error}</p>}
      {resolved && (
        <div className="flex flex-col gap-1.5 rounded border border-line p-2 text-[12px]">
          <p role="status">{resolved.name} · {resolved.targetKind === "page" ? "Page" : "Database"} · {resolved.workspaceName}</p>
          <button type="button" className="btn self-start" onClick={() => {
            onPatch({ target: resolved.id, targetName: resolved.name, workspace: resolved.workspace, targetKind: resolved.targetKind });
            setResolved(null);
            setLink("");
          }}>Use this target</button>
        </div>
      )}
    </div>
  );
}
