import { useEffect, useState } from "react";
import { Database, KeyRound } from "lucide-react";
import clsx from "clsx";
import { api, realBackend } from "../lib/ipc";
import { toast } from "../store/toast";
import { useConnections } from "../store/connections";
import type { ConnectionStatus, NotionDataSources } from "../lib/types";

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
export function NotionAccess() {
  return (
    <ul className="flex list-disc flex-col gap-1 pl-4 text-[12px] leading-relaxed text-muted" data-notion-access>
      <li>
        The token reaches <b className="font-medium text-text">only the pages and databases you share with the integration</b>, from
        each page's <b className="font-medium text-text">••• → Connections</b> menu in Notion.
      </li>
      <li>
        MiniCoder reads <b className="font-medium text-text">only the database each routine is bound to</b>: titles, properties, edit
        times and links. Not page bodies, and it never writes to Notion.
      </li>
      <li>The token is kept in your system keychain and sent only to Notion's API. Remove the integration any time in Notion.</li>
    </ul>
  );
}

/** **Connect Notion**: how to make an internal integration and share a
 * database with it, then a token check that names the workspace. */
export function NotionConnect({ onDone }: { onDone: () => void }) {
  const [token, setToken] = useState("");
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const connect = async () => {
    setChecking(true);
    setError(null);
    try {
      const list = await api.notionConnect(token.trim(), null);
      useConnections.setState({ list, loaded: true });
      const added = list.find((c) => c.kind === "notion");
      toast(added?.account ? `Notion connected: ${added.account}` : "Notion connected");
      onDone();
    } catch (e) {
      setError(String(e));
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
          <div className="text-[12px] text-muted">Read a database you share with a Notion integration.</div>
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
            and create an <b className="font-medium">internal</b> integration with <b className="font-medium">Read content</b>.
          </li>
          <li>Copy its Internal Integration Secret from the Configuration tab.</li>
          <li>
            Open the database to read, then <b className="font-medium">••• → Connections</b> and add the integration.
          </li>
        </ol>
        <NotionAccess />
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
        {error && (
          <p className="text-[11.5px] text-[var(--danger)]" data-notion-error>
            {error}
          </p>
        )}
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
  const [checking, setChecking] = useState(false);
  const ready = status.hasValue;
  const replace = async () => {
    setChecking(true);
    try {
      const list = await api.notionConnect(token.trim(), status.id);
      useConnections.setState({ list, loaded: true });
      toast(`New token saved for ${status.name}`);
      setReplacing(false);
      setToken("");
    } catch (e) {
      toast(`Couldn't save the token: ${String(e)}`);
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
            Databases shared with the integration; each routine reads only the one it's bound to, never page bodies. Sent only to{" "}
            <span className="font-mono">{status.hostAllowlist.join(", ")}</span>.
          </span>
        </div>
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
export function NotionDataSourcePicker({
  id,
  value,
  siblings,
  onPatch,
}: {
  id: string;
  value: string;
  siblings: Record<string, unknown>;
  onPatch: (patch: Record<string, string>) => void;
}) {
  const connection = typeof siblings.connection === "string" ? siblings.connection : "";
  const name = typeof siblings.dataSourceName === "string" ? siblings.dataSourceName : "";
  const workspace = typeof siblings.workspaceName === "string" ? siblings.workspaceName : "";
  const [sources, setSources] = useState<NotionDataSources | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = async () => {
    if (!connection) return;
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
    setSources(null);
    setError(null);
  }, [connection]);
  if (!connection) return <p className="text-[12px] text-subtle">Choose a Notion connection first.</p>;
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
      <select
        id={id}
        value={value}
        onChange={(e) => {
          const d = sources.dataSources.find((x) => x.id === e.target.value);
          if (d) onPatch({ dataSource: d.id, dataSourceName: d.name, workspace: sources.workspace, workspaceName: sources.workspaceName });
        }}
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
      <span className="text-[11.5px] text-subtle">
        {sources.dataSources.length === 0
          ? "No databases are shared with this integration yet: in Notion, open one and add it under ••• → Connections."
          : `In ${sources.workspaceName || "this workspace"}; only databases shared with the integration are listed.`}
      </span>
    </div>
  );
}
