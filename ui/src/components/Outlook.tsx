import { useEffect, useRef, useState } from "react";
import { FolderOpen, Mail, RefreshCw } from "lucide-react";
import clsx from "clsx";
import { api, realBackend, transport } from "../lib/ipc";
import { toast } from "../store/toast";
import { useConnections } from "../store/connections";
import type { ConnectionStatus, MailFolders, OutlookSetup } from "../lib/types";

/** Whether a connection's grant includes Mail.Send (sending replies the
 * user approves). */
export function sendsMail(scope: string | undefined): boolean {
  return (scope ?? "").split(/\s+/).some((s) => s.toLowerCase() === "mail.send" || s.toLowerCase().endsWith("/mail.send"));
}

/** Whether a connection's grant includes Mail.Read (message text). */
export function readsText(scope: string | undefined): boolean {
  return (scope ?? "").split(/\s+/).some((s) => s.toLowerCase() === "mail.read" || s.toLowerCase().endsWith("/mail.read"));
}

/** What a sign-in lets MiniCoder do, said before the user signs in. */
export function OutlookPermissions({ scopes, readText, sendMail }: { scopes?: string; readText?: boolean; sendMail?: boolean }) {
  return (
    <ul className="flex list-disc flex-col gap-1 pl-4 text-[12px] leading-relaxed text-muted" data-outlook-permissions>
      {readText ? (
        <li>
          Microsoft grants MiniCoder <b className="font-medium text-text">read access to your mailbox's messages, including their text</b>{" "}
          (Mail.Read). Routines that use <b className="font-medium text-text">What needs a reply?</b> read the text of the messages they
          show, never attachments, and <b className="font-medium text-text">send it to the AI model</b> the routine names. History keeps
          only which conversations may need a reply and a short quote.
        </li>
      ) : (
        <li>
          Microsoft grants MiniCoder <b className="font-medium text-text">read access to your mailbox's message details</b>: sender,
          subject, time, conversation and a link to each message. Not message bodies or attachments.
        </li>
      )}
      <li>
        MiniCoder reads <b className="font-medium text-text">only the folder each routine is bound to</b>; the folder is fixed when the
        routine is published.
      </li>
      {sendMail ? (
        <li>
          Microsoft also lets MiniCoder <b className="font-medium text-text">send mail as this account</b> (Mail.Send). MiniCoder sends
          only a reply you approve, one at a time, after showing you its recipient, subject and text. It never moves or deletes mail.
        </li>
      ) : (
        <li>MiniCoder never sends, moves or deletes mail with this connection.</li>
      )}
      <li>Remove its access any time in your Microsoft account.</li>
      {scopes && <li className="font-mono text-[11px] text-subtle">Permissions: {scopes}</li>}
    </ul>
  );
}

/** Signs in to Microsoft (or, with `connect`, Google), for a new
 * connection or (`reconnect`) an existing one. Waits for the browser to
 * hand the answer back. */
export function useSignIn(
  onDone: (list: ConnectionStatus[]) => void,
  service = "Outlook",
  connect: (
    clientId: string | null,
    reconnect: string | null,
    readText: boolean,
    secret: string | null,
    sendMail: boolean,
  ) => Promise<{ id: string; url: string }> = (clientId, reconnect, readText, _secret, sendMail) =>
    api.outlookConnect(clientId, reconnect, readText, sendMail),
) {
  const [pending, setPending] = useState<{ id: string; url: string } | null>(null);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  const start = async (
    clientId: string | null,
    reconnect: string | null,
    readText: boolean,
    secret: string | null = null,
    sendMail = false,
  ) => {
    try {
      const signIn = await connect(clientId, reconnect, readText, secret, sendMail);
      setPending(signIn);
      const list = await api.outlookConnectWait(signIn.id);
      if (!live.current) return;
      setPending(null);
      onDone(list);
    } catch (e) {
      if (!live.current) return;
      setPending(null);
      toast(`Couldn't connect ${service}: ${String(e)}`);
    }
  };
  const cancel = () => {
    if (pending) void api.outlookConnectCancel(pending.id);
  };
  return { pending, start, cancel };
}

export function Waiting({ url, onCancel }: { url: string; onCancel: () => void }) {
  return (
    <div className="flex items-center gap-3 rounded-md bg-[var(--surface-2,transparent)] px-3 py-2 text-[12.5px]" data-outlook-waiting>
      <RefreshCw size={13} className="animate-spin text-muted" />
      <span className="flex-1 text-muted">
        Finish signing in in your browser.{" "}
        <a href={url} target="_blank" rel="noreferrer noopener" className="underline underline-offset-2 hover:text-text">
          Open the sign-in page again
        </a>
      </span>
      <button onClick={onCancel} className="btn h-[28px] text-muted">
        Cancel
      </button>
    </div>
  );
}

/** **Connect Outlook**: explains the access, takes the app registration's
 * client ID if none is set, and signs in. */
export function OutlookConnect({ onDone }: { onDone: () => void }) {
  const [setup, setSetup] = useState<OutlookSetup | null>(null);
  const [clientId, setClientId] = useState("");
  const [readText, setReadText] = useState(false);
  const [sendMail, setSendMail] = useState(false);
  useEffect(() => {
    void api.outlookSetup().then((s) => {
      setSetup(s);
      setClientId(s.clientId);
    });
  }, []);
  const { pending, start, cancel } = useSignIn((list) => {
    useConnections.setState({ list, loaded: true });
    const added = list.find((c) => c.kind === "microsoft");
    toast(added?.account ? `Outlook connected as ${added.account}` : "Outlook connected");
    onDone();
  });
  return (
    <section className="rounded-lg border border-line" data-outlook-connect>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">
          <Mail size={13} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="text-[13px] font-medium">Connect Outlook</div>
          <div className="text-[12px] text-muted">Sign in with a Microsoft work, school or personal account.</div>
        </div>
      </div>
      <div className="flex flex-col gap-3 border-t border-line px-4 py-3">
        <ReadTextToggle checked={readText} onChange={setReadText} />
        <SendMailToggle checked={sendMail} onChange={setSendMail} />
        <OutlookPermissions
          scopes={withSend(readText ? setup?.textScopes : setup?.scopes, sendMail ? setup?.sendScope : undefined)}
          readText={readText}
          sendMail={sendMail}
        />
        {setup && !setup.fromEnv && (
          <label className="grid grid-cols-[112px_1fr] items-center gap-3">
            <span className="text-[12.5px] text-muted">Client ID</span>
            <input
              value={clientId}
              onChange={(e) => setClientId(e.target.value)}
              placeholder="Application (client) ID of your Azure app registration"
              spellCheck={false}
              className="field font-mono text-[12px] placeholder:font-sans"
            />
          </label>
        )}
        {pending && <Waiting url={pending.url} onCancel={cancel} />}
        <div className="flex justify-end gap-2 pt-1">
          <button onClick={onDone} className="btn h-[30px] text-muted">
            Cancel
          </button>
          <button
            onClick={() => void start(setup?.fromEnv ? null : clientId.trim(), null, readText, null, sendMail)}
            disabled={!realBackend || !!pending || (!setup?.fromEnv && !clientId.trim())}
            className="btn-primary disabled:opacity-50"
            title={realBackend ? undefined : "Connecting Outlook needs the real backend"}
          >
            Sign in with Microsoft
          </button>
        </div>
        {transport === "server" && (
          <p className="text-[11.5px] text-subtle">The sign-in page opens in a new tab; MiniCoder listens on this machine for its answer.</p>
        )}
      </div>
    </section>
  );
}

function withSend(scopes: string | undefined, send: string | undefined) {
  return scopes && send ? `${scopes} ${send}` : scopes;
}

/** The opt-in to sending (docs/EMAIL-CONNECTOR-PLAN.md, Phase 5): off by
 * default, and only then is Mail.Send asked for. */
export function SendMailToggle({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <label className="flex items-start gap-2 text-[12.5px]" data-outlook-send-mail>
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} className="mt-[3px]" />
      <span>
        Also send mail
        <span className="block text-[11.5px] text-subtle">
          For replies you approve in Inbox: asks Microsoft for Mail.Send, so MiniCoder can send as this account. Leave it off to copy
          replies into Outlook yourself.
        </span>
      </span>
    </label>
  );
}

/** The opt-in to message text, for **What needs a reply?**. */
export function ReadTextToggle({
  checked,
  onChange,
  asks = "asks Microsoft for Mail.Read",
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  asks?: string;
}) {
  return (
    <label className="flex items-start gap-2 text-[12.5px]" data-outlook-read-text>
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} className="mt-[3px]" />
      <span>
        Also read message text
        <span className="block text-[11.5px] text-subtle">
          For What needs a reply?: {asks}. Leave it off to share message details only.
        </span>
      </span>
    </label>
  );
}

/** An Outlook connection: its account, a rename, **Reconnect** and Delete. */
export function OutlookCard({ status }: { status: ConnectionStatus }) {
  const { update, remove } = useConnections.getState();
  const [name, setName] = useState(status.name);
  const [confirming, setConfirming] = useState(false);
  const text = readsText(status.scope);
  const sends = sendsMail(status.scope);
  const [readText, setReadText] = useState(text);
  const [sendMail, setSendMail] = useState(sends);
  useEffect(() => setReadText(text), [text]);
  useEffect(() => setSendMail(sends), [sends]);
  const { pending, start, cancel } = useSignIn((list) => {
    useConnections.setState({ list, loaded: true });
    toast(`Reconnected ${status.account ?? status.name}`);
  });
  const signedIn = status.hasValue && !!status.account;
  return (
    <section className="rounded-lg border border-line" data-connection={status.name}>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">
          <Mail size={13} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate font-mono text-[13px] font-medium">{status.name}</div>
          <div className="truncate text-[12px] text-muted">Outlook · {status.account ?? "not signed in"}</div>
        </div>
        <span className="key-status" data-ready={signedIn}>
          <span className="key-status-dot" />
          {signedIn ? "Signed in" : "Sign in again"}
        </span>
      </div>
      <div className="flex flex-col gap-3 border-t border-line px-4 py-3">
        <label className="grid grid-cols-[112px_1fr] items-center gap-3">
          <span className="text-[12.5px] text-muted">Name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} spellCheck={false} className="field font-mono text-[12px]" />
        </label>
        <div className="grid grid-cols-[112px_1fr] items-start gap-3">
          <span className="text-[12.5px] text-muted">Access</span>
          <span className="text-[12px] leading-relaxed text-muted" data-outlook-access>
            {text
              ? "Message details and text (sender, subject, time, link, and text for What needs a reply?). "
              : "Message details (sender, subject, time, link); not message text. "}
            Each routine reads only the folder it's bound to.{" "}
            {sends ? "May send replies you approve, one at a time. " : "Can't send mail. "}
            Sent only to{" "}
            <span className="font-mono">{status.hostAllowlist.join(", ")}</span>.
          </span>
        </div>
        <div className="grid grid-cols-[112px_1fr] items-start gap-3">
          <span className="text-[12.5px] text-muted">Reconnect</span>
          <div className="flex flex-col gap-2">
            <ReadTextToggle checked={readText} onChange={setReadText} />
            <SendMailToggle checked={sendMail} onChange={setSendMail} />
          </div>
        </div>
        {pending && <Waiting url={pending.url} onCancel={cancel} />}
        <div className="flex justify-end gap-2 pt-1">
          <button
            onClick={() => (confirming ? void remove(status.id) : setConfirming(true))}
            onBlur={() => setConfirming(false)}
            className={clsx("btn h-[30px]", confirming ? "text-[var(--danger)]" : "text-muted")}
          >
            {confirming ? "Click again to delete" : "Delete"}
          </button>
          <button
            onClick={() => void start(null, status.id, readText, null, sendMail)}
            disabled={!!pending}
            className="btn h-[30px] disabled:opacity-50"
          >
            <RefreshCw size={12} /> Reconnect
          </button>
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

/** Picks an Outlook folder (or, for `gmail`, a Gmail label) of the node's
 * connection. Sets the folder's id, its name and the account together, so
 * a run reads exactly that folder or label. */
export function MailFolderPicker({
  id,
  value,
  siblings,
  onPatch,
  service = "outlook",
}: {
  id: string;
  value: string;
  siblings: Record<string, unknown>;
  onPatch: (patch: Record<string, string>) => void;
  service?: "outlook" | "gmail";
}) {
  const gmail = service === "gmail";
  const noun = gmail ? "label" : "folder";
  const nameKey = gmail ? "labelName" : "folderName";
  const connection = typeof siblings.connection === "string" ? siblings.connection : "";
  const name = typeof siblings[nameKey] === "string" ? (siblings[nameKey] as string) : "";
  const account = typeof siblings.account === "string" ? siblings.account : "";
  const [folders, setFolders] = useState<MailFolders | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = async () => {
    if (!connection) return;
    setLoading(true);
    setError(null);
    try {
      setFolders(await (gmail ? api.gmailLabels(connection) : api.outlookFolders(connection)));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };
  useEffect(() => {
    setFolders(null);
    setError(null);
  }, [connection]);
  if (!connection) return <p className="text-[12px] text-subtle">Choose {gmail ? "a Gmail" : "an Outlook"} connection first.</p>;
  if (!folders) {
    return (
      <div className="flex flex-col gap-1.5" data-folder-picker>
        <div className="flex items-center gap-2">
          <div className="field flex min-w-0 flex-1 items-center gap-1.5 truncate text-[12.5px]" id={id}>
            <FolderOpen size={13} className="shrink-0 text-subtle" />
            {value ? (
              <span className="truncate">
                {name || value}
                {account && <span className="text-subtle"> · {account}</span>}
              </span>
            ) : (
              <span className="text-subtle">No {noun} picked</span>
            )}
          </div>
          <button type="button" onClick={() => void load()} disabled={loading} className="btn h-[30px] shrink-0 disabled:opacity-50">
            {loading ? "Loading…" : value ? "Change" : `Pick ${noun}`}
          </button>
        </div>
        {error && <p className="text-[11.5px] text-[var(--danger)]">{error}</p>}
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-1" data-folder-picker>
      <select
        id={id}
        value={account.toLowerCase() === folders.account.toLowerCase() ? value : ""}
        onChange={(e) => {
          const f = folders.folders.find((x) => x.id === e.target.value);
          if (f) onPatch(gmail ? { label: f.id, labelName: f.name, account: folders.account } : { folder: f.id, folderName: f.name, account: folders.account });
        }}
        className="field"
      >
        <option value="">Pick a {noun}…</option>
        {folders.folders.map((f) => (
          <option key={f.id} value={f.id}>
            {f.path} ({f.total})
          </option>
        ))}
        {value && !folders.folders.some((f) => f.id === value) && <option value={value}>{name || value} (not found)</option>}
      </select>
      <span className="text-[11.5px] text-subtle">In {folders.account}</span>
    </div>
  );
}
