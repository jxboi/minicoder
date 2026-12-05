import { useEffect, useState } from "react";
import { Mail, RefreshCw } from "lucide-react";
import clsx from "clsx";
import { api, realBackend, transport } from "../lib/ipc";
import { toast } from "../store/toast";
import { useConnections } from "../store/connections";
import type { ConnectionStatus, GmailSetup } from "../lib/types";
import { ReadTextToggle, Waiting, useSignIn } from "./Outlook";

/** Whether a Gmail grant may read message text (`gmail.readonly`). */
export function gmailReadsText(scope: string | undefined): boolean {
  return (scope ?? "").split(/\s+/).some((s) => s.endsWith("/gmail.readonly"));
}

const connectGmail = (clientId: string | null, reconnect: string | null, readText: boolean, secret: string | null) =>
  api.gmailConnect(clientId, secret, reconnect, readText);

/** What a Gmail sign-in lets MiniCoder do, said before the user signs in. */
export function GmailPermissions({ scopes, readText }: { scopes?: string; readText?: boolean }) {
  return (
    <ul className="flex list-disc flex-col gap-1 pl-4 text-[12px] leading-relaxed text-muted" data-gmail-permissions>
      {readText ? (
        <li>
          Google grants MiniCoder <b className="font-medium text-text">read-only access to your mailbox's messages, including their text</b>{" "}
          (gmail.readonly). Routines that use <b className="font-medium text-text">What needs a reply?</b> read the text of the messages they
          show, never attachments, and <b className="font-medium text-text">send it to the AI model</b> the routine names. History keeps only
          which threads may need a reply and a short quote.
        </li>
      ) : (
        <li>
          Google grants MiniCoder <b className="font-medium text-text">read access to your messages' metadata</b> (gmail.metadata): labels,
          sender, subject, time and thread. Not message bodies or attachments.
        </li>
      )}
      <li>
        Google's permission covers the whole mailbox. MiniCoder reads <b className="font-medium text-text">only the label each routine is bound to</b>
        ; the label is fixed when the routine is published.
      </li>
      <li>MiniCoder never asks to send, change or delete mail. Remove its access any time in your Google account.</li>
      {scopes && <li className="font-mono text-[11px] text-subtle">Scopes: {scopes}</li>}
    </ul>
  );
}

/** **Connect Gmail**: explains the access, takes the OAuth client if none
 * is set, and signs in. */
export function GmailConnect({ onDone }: { onDone: () => void }) {
  const [setup, setSetup] = useState<GmailSetup | null>(null);
  const [clientId, setClientId] = useState("");
  const [secret, setSecret] = useState("");
  const [readText, setReadText] = useState(false);
  useEffect(() => {
    void api.gmailSetup().then((s) => {
      setSetup(s);
      setClientId(s.clientId);
    });
  }, []);
  const { pending, start, cancel } = useSignIn(
    (list) => {
      useConnections.setState({ list, loaded: true });
      const added = list.find((c) => c.kind === "google");
      toast(added?.account ? `Gmail connected as ${added.account}` : "Gmail connected");
      onDone();
    },
    "Gmail",
    connectGmail,
  );
  return (
    <section className="rounded-lg border border-line" data-gmail-connect>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">
          <Mail size={13} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="text-[13px] font-medium">Connect Gmail</div>
          <div className="text-[12px] text-muted">Sign in with a Google account. Read only.</div>
        </div>
      </div>
      <div className="flex flex-col gap-3 border-t border-line px-4 py-3">
        <ReadTextToggle checked={readText} onChange={setReadText} asks="asks Google for gmail.readonly" />
        <GmailPermissions scopes={readText ? setup?.textScopes : setup?.scopes} readText={readText} />
        {setup && !setup.fromEnv && (
          <>
            <label className="grid grid-cols-[112px_1fr] items-center gap-3">
              <span className="text-[12.5px] text-muted">Client ID</span>
              <input
                value={clientId}
                onChange={(e) => setClientId(e.target.value)}
                placeholder="OAuth client ID of a Google Cloud Desktop app"
                spellCheck={false}
                className="field font-mono text-[12px] placeholder:font-sans"
              />
            </label>
            <label className="grid grid-cols-[112px_1fr] items-center gap-3">
              <span className="text-[12.5px] text-muted">Client secret</span>
              <input
                value={secret}
                onChange={(e) => setSecret(e.target.value)}
                placeholder={setup.hasClientSecret ? "Saved" : "The Desktop app client's secret"}
                spellCheck={false}
                type="password"
                className="field font-mono text-[12px] placeholder:font-sans"
              />
            </label>
          </>
        )}
        {pending && <Waiting url={pending.url} onCancel={cancel} />}
        <div className="flex justify-end gap-2 pt-1">
          <button onClick={onDone} className="btn h-[30px] text-muted">
            Cancel
          </button>
          <button
            onClick={() => void start(setup?.fromEnv ? null : clientId.trim(), null, readText, secret.trim() || null)}
            disabled={!realBackend || !!pending || (!setup?.fromEnv && !clientId.trim())}
            className="btn-primary disabled:opacity-50"
            title={realBackend ? undefined : "Connecting Gmail needs the real backend"}
          >
            Sign in with Google
          </button>
        </div>
        {transport === "server" && (
          <p className="text-[11.5px] text-subtle">The sign-in page opens in a new tab; MiniCoder listens on this machine for its answer.</p>
        )}
      </div>
    </section>
  );
}

/** A Gmail connection: its account, a rename, **Reconnect** and Delete. */
export function GmailCard({ status }: { status: ConnectionStatus }) {
  const { update, remove } = useConnections.getState();
  const [name, setName] = useState(status.name);
  const [confirming, setConfirming] = useState(false);
  const text = gmailReadsText(status.scope);
  const [readText, setReadText] = useState(text);
  useEffect(() => setReadText(text), [text]);
  const { pending, start, cancel } = useSignIn(
    (list) => {
      useConnections.setState({ list, loaded: true });
      toast(`Reconnected ${status.account ?? status.name}`);
    },
    "Gmail",
    connectGmail,
  );
  const signedIn = status.hasValue && !!status.account;
  return (
    <section className="rounded-lg border border-line" data-connection={status.name}>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">
          <Mail size={13} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate font-mono text-[13px] font-medium">{status.name}</div>
          <div className="truncate text-[12px] text-muted">Gmail · {status.account ?? "not signed in"}</div>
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
          <span className="text-[12px] leading-relaxed text-muted" data-gmail-access>
            {text
              ? "Read only: message details and text (labels, sender, subject, time, thread, and text for What needs a reply?). "
              : "Read only: message details (labels, sender, subject, time, thread); not message text. "}
            Each routine reads only the label it's bound to. Sent only to <span className="font-mono">{status.hostAllowlist.join(", ")}</span>.
          </span>
        </div>
        <div className="grid grid-cols-[112px_1fr] items-start gap-3">
          <span className="text-[12.5px] text-muted">Reconnect</span>
          <ReadTextToggle checked={readText} onChange={setReadText} asks="asks Google for gmail.readonly" />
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
          <button onClick={() => void start(null, status.id, readText)} disabled={!!pending} className="btn h-[30px] disabled:opacity-50">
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
