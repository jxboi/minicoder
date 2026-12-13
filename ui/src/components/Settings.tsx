import { Fragment, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { AlertTriangle, Check, ChevronDown, ChevronRight, CloudUpload, KeyRound, Link2, Mail, Monitor, Moon, Plug, Plus, Puzzle, Sparkles, Sun, Users, X, Zap } from "lucide-react";
import clsx from "clsx";
import { api, realBackend, transport, PROVIDER_LABELS } from "../lib/ipc";
import { handleDialogKey } from "../lib/modal";
import { toast } from "../store/toast";
import type {
  AiSettings,
  CustomerIdFormat,
  ConnectionKind,
  ConnectionStatus,
  McpServerStatus,
  McpTransport,
  ProviderKind,
  ProviderStatus,
  RoutineSettings,
} from "../lib/types";
import { useAi, type SettingsSection } from "../store/ai";
import { useBundles } from "../store/bundles";
import { useConnections } from "../store/connections";
import { useMcp } from "../store/mcp";
import { useApp, type ThemePref } from "../store/app";
import { PluginsSection } from "./PluginsSection";
import { OutlookCard, OutlookConnect } from "./Outlook";
import { GmailCard, GmailConnect } from "./Gmail";
import { NotionCard, NotionConnect, NotionMark } from "./Notion";
import { Switch } from "./Triggers";

type Section = SettingsSection;
const TITLES: Record<Section, string> = {
  ai: "AI providers",
  connections: "Connections",
  mcp: "MCP servers",
  plugins: "Plugins",
  triggers: "Triggers",
  routines: "Routines",
  people: "People",
  appearance: "Appearance",
};

const PROVIDERS: {
  kind: ProviderKind;
  blurb: string;
  keyHint: string;
  keyUrl: string;
  keyUrlLabel: string;
  modelField: keyof AiSettings;
  models: string[];
}[] = [
  {
    kind: "openrouter",
    blurb: "One key for models from Anthropic, OpenAI, Google and more.",
    keyHint: "sk-or-…",
    keyUrl: "https://openrouter.ai/keys",
    keyUrlLabel: "openrouter.ai/keys",
    modelField: "openrouterModel",
    models: ["anthropic/claude-sonnet-5.5", "anthropic/claude-opus-5.5", "anthropic/claude-haiku-5.5"],
  },
  {
    kind: "anthropic",
    blurb: "Claude models, direct from Anthropic.",
    keyHint: "sk-ant-…",
    keyUrl: "https://console.anthropic.com/settings/keys",
    keyUrlLabel: "console.anthropic.com",
    modelField: "anthropicModel",
    models: ["claude-sonnet-5-5", "claude-opus-5-5", "claude-haiku-5-5"],
  },
  {
    kind: "openai",
    blurb: "GPT models through the Chat Completions API.",
    keyHint: "sk-…",
    keyUrl: "https://platform.openai.com/api-keys",
    keyUrlLabel: "platform.openai.com/api-keys",
    modelField: "openaiModel",
    models: ["gpt-5", "gpt-5-mini"],
  },
  {
    kind: "ollama",
    blurb: "Models running locally. No key needed.",
    keyHint: "",
    keyUrl: "https://ollama.com",
    keyUrlLabel: "ollama.com",
    modelField: "ollamaModel",
    models: ["llama3.2", "qwen3", "mistral"],
  },
];

/** App settings: AI providers (keys, default models, Ollama URL) and
 * appearance. Opens from the sidebar, ⌘, or ⌘K. */
export function Settings() {
  const open = useAi((s) => s.open);
  return open ? <SettingsDialog /> : null;
}

function SettingsDialog() {
  const section = useAi((s) => s.section);
  const setSection = (section: Section) => useAi.setState({ section, prefill: null, focus: null });
  const dialog = useRef<HTMLDialogElement>(null);
  const close = () => useAi.getState().setOpen(false);

  useLayoutEffect(() => {
    const element = dialog.current;
    if (!element) return;
    element.showModal();
    return () => element.close();
  }, []);

  return (
    <dialog
      ref={dialog}
      aria-label="Settings"
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
      onKeyDown={handleDialogKey}
      onMouseDown={(e) => {
        if (e.target !== e.currentTarget) return;
        e.preventDefault();
        close();
      }}
      className="pop-in m-auto h-[min(620px,calc(100vh-48px))] w-[760px] max-w-[calc(100vw-48px)] overflow-hidden rounded-xl border border-line bg-surface text-text shadow-pop open:flex backdrop:bg-[var(--overlay)]"
    >
      <nav className="flex w-[188px] shrink-0 flex-col gap-px border-r border-line bg-bg p-2">
        <div className="px-2 pb-2 pt-1.5 text-[11px] font-medium text-subtle">Settings</div>
        <NavItem active={section === "ai"} onClick={() => setSection("ai")} icon={<Sparkles size={14} />}>
          AI providers
        </NavItem>
        <NavItem active={section === "connections"} onClick={() => setSection("connections")} icon={<Link2 size={14} />}>
          Connections
        </NavItem>
        <NavItem active={section === "mcp"} onClick={() => setSection("mcp")} icon={<Plug size={14} />}>
          MCP servers
        </NavItem>
        <NavItem active={section === "plugins"} onClick={() => setSection("plugins")} icon={<Puzzle size={14} />}>
          Plugins
        </NavItem>
        <NavItem active={section === "triggers"} onClick={() => setSection("triggers")} icon={<Zap size={14} />}>
          Triggers
        </NavItem>
        <NavItem active={section === "routines"} onClick={() => setSection("routines")} icon={<CloudUpload size={14} />}>
          Routines
        </NavItem>
        <NavItem active={section === "people"} onClick={() => setSection("people")} icon={<Users size={14} />}>
          People
        </NavItem>
        <NavItem active={section === "appearance"} onClick={() => setSection("appearance")} icon={<Sun size={14} />}>
          Appearance
        </NavItem>
      </nav>
      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-12 shrink-0 items-center justify-between border-b border-line pl-6 pr-3">
          <h2 className="text-[14px] font-medium">{TITLES[section]}</h2>
          <button
            onClick={close}
            title="Close (Esc)"
            className="grid size-7 place-items-center rounded-md text-subtle transition-colors hover:bg-hover hover:text-text"
          >
            <X size={15} />
          </button>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
          {section === "ai" ? (
            <AiSection />
          ) : section === "connections" ? (
            <ConnectionsSection />
          ) : section === "mcp" ? (
            <McpSection />
          ) : section === "plugins" ? (
            <PluginsSection />
          ) : section === "triggers" ? (
            <TriggersSection />
          ) : section === "routines" ? (
            <RoutinesSection />
          ) : section === "people" ? (
            <PeopleSection />
          ) : (
            <AppearanceSection />
          )}
        </div>
      </div>
    </dialog>
  );
}

function NavItem({ active, onClick, icon, children }: { active: boolean; onClick: () => void; icon: ReactNode; children: ReactNode }) {
  return (
    <button
      onClick={onClick}
      className={clsx(
        "flex h-7 items-center gap-2 rounded-md px-2 text-left transition-colors",
        active ? "bg-active text-text" : "text-muted hover:bg-hover hover:text-text",
      )}
    >
      <span className="text-subtle">{icon}</span>
      {children}
    </button>
  );
}

function AiSection() {
  const settings = useAi((s) => s.settings);
  const providers = useAi((s) => s.providers);
  const loaded = useAi((s) => s.loaded);
  const update = useAi((s) => s.update);
  if (!loaded) return <div className="h-40" />;
  return (
    <AiSectionView
      settings={settings}
      providers={providers}
      update={update}
      onTryExample={() => {
        useAi.getState().setOpen(false);
        void useBundles.getState().openGallery();
      }}
    />
  );
}

/** Exported for SSR testing of beginner AI onboarding copy and key setup links (#214). */
export function AiSectionView({
  settings,
  providers,
  update,
  onTryExample,
}: {
  settings: AiSettings;
  providers: ProviderStatus[];
  update: (patch: Partial<AiSettings>) => void;
  onTryExample?: () => void;
}) {
  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-line bg-bg px-3.5 py-2.5 text-[12px]" data-ai-optional-callout>
        <div className="min-w-0 flex-1 leading-relaxed text-muted">
          <span className="font-medium text-text">AI providers are optional.</span>{" "}
          A provider key is a secret API token from an AI service (like OpenRouter) used for the copilot and AI nodes. Standard
          workflows and templates run with no key.
        </div>
        {onTryExample && (
          <button type="button" className="btn h-7 shrink-0" data-try-example-no-ai onClick={onTryExample}>
            Try an example without AI
          </button>
        )}
      </div>

      <p className="text-[12.5px] leading-relaxed text-muted">
        {realBackend
          ? transport === "server"
            ? "API keys are stored on the Minicoder server, in its system keychain. They never come back to this page: it only knows whether a key is set."
            : "API keys are stored in your system keychain. They stay on the Rust side of the app: this window only knows whether a key is set."
          : "Browser preview: keys aren't stored here, and AI nodes stream simulated replies. Use the desktop app for real models."}
      </p>

      <div>
        <h3 className="section-title">Default provider</h3>
        <Segmented
          value={settings.defaultProvider}
          options={PROVIDERS.map((p) => ({ value: p.kind, label: PROVIDER_LABELS[p.kind] }))}
          onChange={(v) => update({ defaultProvider: v as ProviderKind })}
        />
        <p className="mt-2 text-[12px] text-subtle">
          Used by AI nodes set to “default” whose model name doesn't already name a provider.
          The copilot also uses this provider and model. With Claude Sonnet 5.5 selected, next-node suggestions use Claude Haiku 5.5.
        </p>
      </div>

      <div className="flex flex-col gap-3">
        {/* The selected provider's setup sits right under the selector; the
            others fold into a quieter list below it (#278). */}
        {orderedProviders(settings.defaultProvider).map((p, i) => (
          <Fragment key={p.kind}>
            {i === 1 && <h3 className="section-title !mb-0 mt-3" data-other-providers>Other providers</h3>}
            <ProviderCard
              spec={p}
              status={providers.find((s) => s.provider === p.kind)}
              collapsed={i > 0}
              settings={settings}
              update={update}
            />
          </Fragment>
        ))}
      </div>
    </div>
  );
}

/** Providers with the selected default first, the rest in their usual order (#278). */
export function orderedProviders(selected: ProviderKind): (typeof PROVIDERS)[number][] {
  return [...PROVIDERS.filter((p) => p.kind === selected), ...PROVIDERS.filter((p) => p.kind !== selected)];
}

function ProviderCard({
  spec,
  status,
  collapsed = false,
  settings,
  update,
}: {
  spec: (typeof PROVIDERS)[number];
  status: ProviderStatus | undefined;
  collapsed?: boolean;
  settings: AiSettings;
  update: (patch: Partial<AiSettings>) => void;
}) {
  const ready = status?.hasKey ?? false;
  const listId = `models-${spec.kind}`;
  const header = (
    <>
      <ProviderMark kind={spec.kind} />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2 font-medium">
          {PROVIDER_LABELS[spec.kind]}
        </div>
        <div className="truncate text-[12px] text-muted">{spec.blurb}</div>
      </div>
      <span className="key-status" data-ready={ready}>
        <span className="key-status-dot" />
        {!status?.needsKey ? "Local" : ready ? "Key saved" : "No key"}
      </span>
    </>
  );
  const body = (
      <div className="flex flex-col gap-3 border-t border-line px-4 py-3">
        {status?.needsKey && <KeyField kind={spec.kind} hint={spec.keyHint} hasKey={ready} keyUrl={spec.keyUrl} keyUrlLabel={spec.keyUrlLabel} />}
        {spec.kind === "ollama" && (
          <>
            <Row label="Base URL">
              <input
                value={settings.ollamaUrl}
                onChange={(e) => update({ ollamaUrl: e.target.value })}
                spellCheck={false}
                className="field font-mono text-[12px]"
              />
            </Row>
            <div className="grid grid-cols-[112px_1fr] gap-3">
              <span />
              <p className="text-[11.5px] text-subtle">
                Runs locally with no API key. Download from{" "}
                <a href={spec.keyUrl} target="_blank" rel="noreferrer noopener" className="underline underline-offset-2 hover:text-text">
                  {spec.keyUrlLabel}
                </a>
                .
              </p>
            </div>
          </>
        )}
        <Row label="Default model">
          <input
            value={String(settings[spec.modelField])}
            onChange={(e) => update({ [spec.modelField]: e.target.value })}
            list={listId}
            spellCheck={false}
            className="field font-mono text-[12px]"
          />
          <datalist id={listId}>
            {spec.models.map((m) => (
              <option key={m} value={m} />
            ))}
          </datalist>
        </Row>
      </div>
  );
  if (collapsed) {
    return (
      <details className="provider-card is-other rounded-lg border border-line" data-provider={spec.kind}>
        <summary className="flex cursor-pointer list-none items-center gap-3 px-4 py-2.5">
          {header}
          <ChevronDown size={14} className="provider-card-chevron shrink-0 text-subtle" aria-hidden />
        </summary>
        {body}
      </details>
    );
  }
  return (
    <section className="provider-card rounded-lg border border-line-strong" data-provider={spec.kind} data-selected-provider>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">{header}</div>
      {body}
    </section>
  );
}

function KeyField({ kind, hint, hasKey, keyUrl, keyUrlLabel }: { kind: ProviderKind; hint: string; hasKey: boolean; keyUrl: string; keyUrlLabel: string }) {
  const { setKey, clearKey } = useAi.getState();
  return (
    <div className="flex flex-col gap-1.5">
      <Row label="API key">
        <SecretField
          hasValue={hasKey}
          placeholder={`Paste your key (${hint})`}
          onSave={(v) => setKey(kind, v)}
          onClear={() => void clearKey(kind)}
        />
      </Row>
      {!hasKey && (
        <div className="grid grid-cols-[112px_1fr] gap-3">
          <span />
          <p className="text-[11.5px] text-subtle">
            Need a key? Create one at{" "}
            <a href={keyUrl} target="_blank" rel="noreferrer noopener" className="underline underline-offset-2 hover:text-text">
              {keyUrlLabel}
            </a>{" "}
            and paste it above.
          </p>
        </div>
      )}
    </div>
  );
}

/** A write-only secret: paste, save, and the field empties again. The value
 * goes straight to the keychain; nothing here keeps a copy. */
function SecretField({
  hasValue,
  placeholder,
  onSave,
  onClear,
}: {
  hasValue: boolean;
  placeholder: string;
  onSave: (value: string) => Promise<boolean>;
  onClear?: () => void;
}) {
  const [value, setValue] = useState("");
  const [saved, setSaved] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const save = async () => {
    if (!value.trim()) return;
    if (await onSave(value)) {
      setValue("");
      setSaved(true);
      setTimeout(() => setSaved(false), 1600);
    }
  };
  return (
    <div className="flex gap-2">
      <div className="relative flex-1">
        <KeyRound size={13} className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-subtle" />
        <input
          ref={input}
          type="password"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && void save()}
          placeholder={hasValue ? "•••••••••••••••• (saved — paste to replace)" : placeholder}
          autoComplete="off"
          spellCheck={false}
          style={{ paddingLeft: 28 }}
          className="field font-mono text-[12px] placeholder:font-sans placeholder:text-subtle"
        />
      </div>
      {value.trim() ? (
        <button onClick={() => void save()} className="btn-primary">
          Save
        </button>
      ) : saved ? (
        <span className="flex h-[30px] items-center gap-1 px-2 text-[12px] text-[var(--ok)]">
          <Check size={13} /> Saved
        </span>
      ) : hasValue && onClear ? (
        <button onClick={onClear} className="btn h-[30px] text-muted">
          Remove
        </button>
      ) : null}
    </div>
  );
}

const CONNECTION_KINDS: { value: ConnectionKind; label: string; hint: string }[] = [
  { value: "bearer", label: "Bearer token", hint: "Sent as Authorization: Bearer <value>" },
  { value: "basic", label: "Basic auth", hint: "Value is user:password, sent as Authorization: Basic …" },
  { value: "header", label: "API key header", hint: "Sent in a header you name, e.g. X-Api-Key" },
];

function ConnectionsSection() {
  const list = useConnections((s) => s.list);
  const loaded = useConnections((s) => s.loaded);
  const prefill = useAi((s) => s.prefill);
  const [adding, setAdding] = useState(prefill !== null && prefill.kind !== "microsoft" && prefill.kind !== "google");
  const [connectingOutlook, setConnectingOutlook] = useState(prefill?.kind === "microsoft");
  const [connectingGmail, setConnectingGmail] = useState(prefill?.kind === "google");
  const [connectingNotion, setConnectingNotion] = useState(false);
  useEffect(() => {
    void useConnections.getState().load();
  }, []);
  if (!loaded) return <div className="h-40" />;
  return (
    <div className="flex flex-col gap-6">
      <p className="text-[12.5px] leading-relaxed text-muted">
        {realBackend
          ? "Connect the apps your workflows read from and write to. Sign-ins and tokens go to your system keychain and never come back to this window; workflows only store the connection's name."
          : "Browser preview: connection values aren't stored here, so steps that use a connection won't run. Use the desktop app to connect for real."}
      </p>
      <div className="flex flex-col gap-3">
        {list.map((c) =>
          c.kind === "microsoft" ? (
            <OutlookCard key={c.id} status={c} />
          ) : c.kind === "google" ? (
            <GmailCard key={c.id} status={c} />
          ) : c.kind === "notion" ? (
            <NotionCard key={c.id} status={c} />
          ) : (
            <ConnectionCard key={c.id} status={c} />
          ),
        )}
        {connectingOutlook && (
          <OutlookConnect
            onDone={() => {
              setConnectingOutlook(false);
              useAi.setState({ prefill: null });
            }}
          />
        )}
        {connectingGmail && (
          <GmailConnect onDone={() => {
            setConnectingGmail(false);
            useAi.setState({ prefill: null });
          }} />
        )}
        {connectingNotion && <NotionConnect onDone={() => setConnectingNotion(false)} />}
      </div>
      <section className="flex flex-col gap-2" data-connect-apps>
        <h4 className="text-[12.5px] font-medium text-text">Connect an app</h4>
        <p className="text-[12px] text-muted">Sign in to a mail account or add a Notion integration. MiniCoder sets up the access for you.</p>
        <div className="grid grid-cols-3 gap-2">
          <button
            onClick={() => setConnectingOutlook(true)}
            disabled={connectingOutlook}
            className="btn h-9 justify-center gap-1.5 disabled:opacity-50"
          >
            <Mail size={14} /> Connect Outlook
          </button>
          <button
            onClick={() => setConnectingGmail(true)}
            disabled={connectingGmail}
            className="btn h-9 justify-center gap-1.5 disabled:opacity-50"
          >
            <Mail size={14} /> Connect Gmail
          </button>
          <button
            onClick={() => setConnectingNotion(true)}
            disabled={connectingNotion}
            className="btn h-9 justify-center gap-1.5 disabled:opacity-50"
            data-connect-notion
          >
            <NotionMark size={14} /> Connect Notion
          </button>
        </div>
      </section>
      <section className="flex flex-col gap-2 border-t border-line pt-4" data-connect-custom>
        <h4 className="text-[12.5px] font-medium text-muted">Custom API connection (advanced)</h4>
        {/* The HTTP credential details live with the custom connection (#406). */}
        <p className="text-[12px] leading-relaxed text-subtle" data-custom-help>
          For HTTP requests to another service: pick a credential type and the hosts the value may be sent to. Use it from an
          HTTP node's Auth field, or write <code className="font-mono text-[11.5px]">{"{{ secrets.name }}"}</code> in its URL,
          headers or body. A value is only ever sent to the hosts you list, and is masked in run traces.
        </p>
        {adding ? (
          <ConnectionCard
            initialName={prefill?.name ?? ""}
            onDone={() => {
              setAdding(false);
              useAi.setState({ prefill: null });
            }}
          />
        ) : (
          <button onClick={() => setAdding(true)} className="btn h-9 self-start gap-1.5 border-dashed text-muted">
            <Plus size={14} /> Add custom API connection
          </button>
        )}
      </section>
    </div>
  );
}

/** One connection, or (without `status`) the form for a new one. */
function ConnectionCard({ status, onDone, initialName = "" }: { status?: ConnectionStatus; onDone?: () => void; initialName?: string }) {
  const { create, update, remove } = useConnections.getState();
  const [name, setName] = useState(status?.name ?? initialName);
  const [kind, setKind] = useState<ConnectionKind>(status?.kind ?? "bearer");
  const [header, setHeader] = useState(status?.header ?? "X-Api-Key");
  const [hosts, setHosts] = useState((status?.hostAllowlist ?? []).join(", "));
  const [value, setValue] = useState("");
  const [confirming, setConfirming] = useState(false);
  const hostList = hosts.split(/[\s,]+/).filter(Boolean);
  const draft = { name, kind, header: kind === "header" ? header : undefined, hostAllowlist: hostList };
  const dirty =
    !status ||
    name !== status.name ||
    kind !== status.kind ||
    (kind === "header" && header !== (status.header ?? "")) ||
    hostList.join(",") !== status.hostAllowlist.join(",");
  const kindSpec = CONNECTION_KINDS.find((k) => k.value === kind)!;

  const save = async () => {
    if (status) await update({ ...draft, id: status.id }, null);
    else if (await create(draft, value)) onDone?.();
  };

  return (
    <section className="rounded-lg border border-line" data-connection={status?.name ?? "new"}>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">
          <Link2 size={13} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate font-mono text-[13px] font-medium">{status?.name ?? "New connection"}</div>
          <div className="truncate text-[12px] text-muted">{kindSpec.hint}</div>
        </div>
        {status && (
          <span className="key-status" data-ready={status.hasValue}>
            <span className="key-status-dot" />
            {status.hasValue ? "Value saved" : "No value"}
          </span>
        )}
      </div>
      <div className="flex flex-col gap-3 border-t border-line px-4 py-3">
        <Row label="Name">
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="github"
            spellCheck={false}
            className="field font-mono text-[12px]"
          />
        </Row>
        <Row label="Type">
          <select value={kind} onChange={(e) => setKind(e.target.value as ConnectionKind)} className="field">
            {CONNECTION_KINDS.map((k) => (
              <option key={k.value} value={k.value}>
                {k.label}
              </option>
            ))}
          </select>
        </Row>
        {kind === "header" && (
          <Row label="Header">
            <input value={header} onChange={(e) => setHeader(e.target.value)} spellCheck={false} className="field font-mono text-[12px]" />
          </Row>
        )}
        <Row label="Allowed hosts">
          <input
            value={hosts}
            onChange={(e) => setHosts(e.target.value)}
            placeholder="api.github.com, *.example.com"
            spellCheck={false}
            className="field font-mono text-[12px]"
          />
        </Row>
        <Row label="Value">
          {status ? (
            <SecretField
              hasValue={status.hasValue}
              placeholder={kind === "basic" ? "user:password" : "Paste the secret"}
              onSave={(v) => {
                const { hasValue: _, ...connection } = status;
                return update(connection, v);
              }}
            />
          ) : (
            <div className="relative">
              <KeyRound size={13} className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-subtle" />
              <input
                type="password"
                value={value}
                onChange={(e) => setValue(e.target.value)}
                placeholder={kind === "basic" ? "user:password" : "Paste the secret"}
                autoComplete="off"
                spellCheck={false}
                style={{ paddingLeft: 28 }}
                className="field font-mono text-[12px] placeholder:font-sans placeholder:text-subtle"
              />
            </div>
          )}
        </Row>
        <div className="flex justify-end gap-2 pt-1">
          {status ? (
            <button
              onClick={() => (confirming ? void remove(status.id) : setConfirming(true))}
              onBlur={() => setConfirming(false)}
              className={clsx("btn h-[30px]", confirming ? "text-[var(--danger)]" : "text-muted")}
            >
              {confirming ? "Click again to delete" : "Delete"}
            </button>
          ) : (
            <button onClick={onDone} className="btn h-[30px] text-muted">
              Cancel
            </button>
          )}
          <button
            onClick={() => void save()}
            disabled={!dirty || !name.trim() || !hostList.length || (!status && !value)}
            className="btn-primary disabled:opacity-50"
          >
            {status ? "Save" : "Add"}
          </button>
        </div>
      </div>
    </section>
  );
}

function McpSection() {
  const list = useMcp((s) => s.list);
  const loaded = useMcp((s) => s.loaded);
  const prefill = useAi((s) => s.prefill);
  const [adding, setAdding] = useState(prefill !== null);
  useEffect(() => {
    void useMcp.getState().load();
    void useConnections.getState().load();
  }, []);
  if (!loaded) return <div className="h-40" />;
  return (
    <div className="flex flex-col gap-6">
      <p className="text-[12.5px] leading-relaxed text-muted">
        {realBackend
          ? "Servers that give agents more tools. Minicoder starts each one the first time a run needs it, shares it across runs, and stops it when you quit. Wire an MCP tools node to an agent's Tools port, or call one tool with an MCP call node. Environment values may use {{ secrets.name }}; an HTTP server authenticates with a connection."
          : "Browser preview: servers are saved here but never started. Each offers sample tools so you can wire workflows; use the desktop app to run real servers."}
      </p>
      <div className="flex flex-col gap-3">
        {list.map((s) => (
          <McpServerCard key={s.name} status={s} />
        ))}
        {adding ? (
          <McpServerCard
            initialName={prefill?.name ?? ""}
            onDone={() => {
              setAdding(false);
              useAi.setState({ prefill: null });
            }}
          />
        ) : (
          <button onClick={() => setAdding(true)} className="btn h-9 justify-center gap-1.5 border-dashed text-muted">
            <Plus size={14} /> Add MCP server
          </button>
        )}
      </div>
    </div>
  );
}

const lines = (text: string) => text.split("\n").map((l) => l.trim()).filter(Boolean);

/** One MCP server, or (without `status`) the form for a new one. */
function McpServerCard({ status, onDone, initialName = "" }: { status?: McpServerStatus; onDone?: () => void; initialName?: string }) {
  const { save, remove, loadTools } = useMcp.getState();
  const tools = useMcp((s) => (status ? s.tools[status.name] : undefined));
  const connections = useConnections((s) => s.list);
  const t = status?.transport;
  const [name, setName] = useState(status?.name ?? initialName);
  const [type, setType] = useState<McpTransport["type"]>(t?.type ?? "stdio");
  const [command, setCommand] = useState(t?.type === "stdio" ? t.command : "");
  const [args, setArgs] = useState(t?.type === "stdio" ? t.args.join("\n") : "");
  const [env, setEnv] = useState(t?.type === "stdio" ? Object.entries(t.env).map(([k, v]) => `${k}=${v}`).join("\n") : "");
  const [url, setUrl] = useState(t?.type === "http" ? t.url : "");
  const [connection, setConnection] = useState(t?.type === "http" ? (t.connection ?? "") : "");
  const [confirming, setConfirming] = useState(false);
  const [testing, setTesting] = useState(false);

  const transport: McpTransport =
    type === "stdio"
      ? {
          type: "stdio",
          command: command.trim(),
          args: lines(args),
          env: Object.fromEntries(
            lines(env).map((l) => {
              const i = l.indexOf("=");
              return i < 0 ? [l, ""] : [l.slice(0, i).trim(), l.slice(i + 1).trim()];
            }),
          ),
        }
      : { type: "http", url: url.trim(), ...(connection ? { connection } : {}) };
  const server = { name: name.trim(), transport };
  const dirty = !status || JSON.stringify(server) !== JSON.stringify({ name: status.name, transport: status.transport });
  const ready = !!server.name && (type === "stdio" ? !!command.trim() : !!url.trim());

  const submit = async () => {
    if ((await save(server, status?.name ?? null)) && !status) onDone?.();
  };
  const test = async () => {
    setTesting(true);
    await loadTools(status!.name, true);
    setTesting(false);
  };

  return (
    <section className="rounded-lg border border-line" data-mcp-server={status?.name ?? "new"}>
      <div className="flex items-center gap-3 px-4 pb-3 pt-3.5">
        <span className="provider-mark">
          <Plug size={13} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate font-mono text-[13px] font-medium">{status?.name ?? "New MCP server"}</div>
          <div className="truncate text-[12px] text-muted">
            {type === "stdio" ? "Runs a local command and talks over stdin/stdout" : "Connects to a streamable HTTP endpoint"}
          </div>
        </div>
        {status && (
          <span className="key-status" data-ready={status.running}>
            <span className="key-status-dot" />
            {status.running ? "Running" : "Starts when used"}
          </span>
        )}
      </div>
      <div className="flex flex-col gap-3 border-t border-line px-4 py-3">
        <Row label="Name">
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="github" spellCheck={false} className="field font-mono text-[12px]" />
        </Row>
        <Row label="Transport">
          <Segmented
            value={type}
            onChange={(v) => setType(v as McpTransport["type"])}
            options={[
              { value: "stdio", label: "Command" },
              { value: "http", label: "URL" },
            ]}
          />
        </Row>
        {type === "stdio" ? (
          <>
            <Row label="Command">
              <input value={command} onChange={(e) => setCommand(e.target.value)} placeholder="npx" spellCheck={false} className="field font-mono text-[12px]" />
            </Row>
            <Row label="Arguments">
              <textarea
                value={args}
                onChange={(e) => setArgs(e.target.value)}
                placeholder={"One per line, e.g.\n-y\n@modelcontextprotocol/server-filesystem"}
                rows={2}
                spellCheck={false}
                className="field resize-y py-1.5 font-mono text-[12px] placeholder:font-sans placeholder:text-subtle"
              />
            </Row>
            <Row label="Environment">
              <textarea
                value={env}
                onChange={(e) => setEnv(e.target.value)}
                placeholder={"NAME=value, one per line; values may use {{ secrets.name }}"}
                rows={2}
                spellCheck={false}
                className="field resize-y py-1.5 font-mono text-[12px] placeholder:font-sans placeholder:text-subtle"
              />
            </Row>
          </>
        ) : (
          <>
            <Row label="URL">
              <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://mcp.example.com/mcp" spellCheck={false} className="field font-mono text-[12px]" />
            </Row>
            <Row label="Auth">
              <select value={connection} onChange={(e) => setConnection(e.target.value)} className="field">
                <option value="">None</option>
                {connections.map((c) => (
                  <option key={c.id} value={c.name}>
                    {c.name} — {c.hostAllowlist.join(", ")}
                  </option>
                ))}
                {connection && !connections.some((c) => c.name === connection) && <option value={connection}>{connection} (missing)</option>}
              </select>
            </Row>
          </>
        )}
        {tools && (
          <div className="rounded-md bg-hover px-3 py-2 text-[12px]" data-mcp-tools>
            {"error" in tools ? (
              <span className="text-[var(--danger)]">{tools.error}</span>
            ) : tools.length ? (
              <ul className="flex flex-col gap-1">
                {tools.map((tool) => (
                  <li key={tool.name}>
                    <span className="font-mono">{tool.name}</span>
                    {tool.description && <span className="text-muted"> — {tool.description}</span>}
                  </li>
                ))}
              </ul>
            ) : (
              <span className="text-muted">The server offers no tools.</span>
            )}
          </div>
        )}
        <div className="flex justify-end gap-2 pt-1">
          {status ? (
            <>
              <button
                onClick={() => (confirming ? void remove(status.name) : setConfirming(true))}
                onBlur={() => setConfirming(false)}
                className={clsx("btn h-[30px]", confirming ? "text-[var(--danger)]" : "text-muted")}
              >
                {confirming ? "Click again to delete" : "Delete"}
              </button>
              <button onClick={() => void test()} disabled={dirty || testing} className="btn h-[30px] disabled:opacity-50" title={dirty ? "Save first" : "Start it and list its tools"}>
                {testing ? "Starting…" : "Test"}
              </button>
            </>
          ) : (
            <button onClick={onDone} className="btn h-[30px] text-muted">
              Cancel
            </button>
          )}
          <button onClick={() => void submit()} disabled={!dirty || !ready} className="btn-primary disabled:opacity-50">
            {status ? "Save" : "Add"}
          </button>
        </div>
      </div>
    </section>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="grid grid-cols-[112px_1fr] items-center gap-3">
      <span className="text-[12.5px] text-muted">{label}</span>
      <div className="min-w-0">{children}</div>
    </label>
  );
}

function ProviderMark({ kind }: { kind: ProviderKind }) {
  const letter = { openrouter: "R", anthropic: "A", openai: "O", ollama: "L" }[kind];
  return (
    <span className="provider-mark" data-provider={kind}>
      {letter}
    </span>
  );
}

function Segmented({
  value,
  options,
  onChange,
}: {
  value: string;
  options: { value: string; label: string; icon?: ReactNode }[];
  onChange: (v: string) => void;
}) {
  return (
    <div className="inline-flex rounded-md bg-hover p-0.5">
      {options.map((o) => (
        <button
          key={o.value}
          onClick={() => onChange(o.value)}
          className={clsx(
            "flex h-7 items-center gap-1.5 rounded-[5px] px-3 text-[12.5px] transition-colors",
            value === o.value ? "bg-surface text-text shadow-[0_0_0_1px_var(--line)]" : "text-muted hover:text-text",
          )}
        >
          {o.icon}
          {o.label}
        </button>
      ))}
    </div>
  );
}

function TriggersSection() {
  const [port, setPort] = useState<string | null>(null);
  const [saved, setSaved] = useState<number | null>(null);
  useEffect(() => {
    void api.triggerSettings().then((s) => {
      setPort(String(s.webhookPort));
      setSaved(s.webhookPort);
    });
  }, []);
  if (port === null) return <div className="h-40" />;
  const value = Number(port);
  const valid = Number.isInteger(value) && value >= 1024 && value <= 65535;
  const save = async () => {
    if (!valid || value === saved) return;
    try {
      await api.saveTriggerSettings({ webhookPort: value });
      setSaved(value);
      toast(`Webhooks now listen on port ${value}`);
    } catch (e) {
      toast(`Couldn't save: ${e}`);
    }
  };
  return (
    <div className="flex flex-col gap-6">
      <p className="text-[12.5px] leading-relaxed text-muted">
        Workflows with triggers turned on run on their schedule, when their webhook is called, or when watched files change, for
        as long as Minicoder is open. Turn them on with the switch in the top bar.
      </p>
      <div>
        <h3 className="section-title">Webhook port</h3>
        <div className="flex items-center gap-2">
          <span className="font-mono text-[12px] text-subtle">http://127.0.0.1:</span>
          <input
            value={port}
            onChange={(e) => setPort(e.target.value.replace(/\D/g, "").slice(0, 5))}
            onBlur={() => void save()}
            onKeyDown={(e) => e.key === "Enter" && void save()}
            inputMode="numeric"
            className="field w-24 font-mono text-[12px]"
          />
          <span className="font-mono text-[12px] text-subtle">/hooks/…</span>
        </div>
        <p className={clsx("mt-2 text-[12px]", valid ? "text-subtle" : "text-[var(--danger)]")}>
          {valid
            ? "Only this computer can reach it. Enabled workflows move to the new port right away."
            : "Use a port between 1024 and 65535."}
        </p>
        {transport === "simulator" && <p className="mt-1 text-[12px] text-subtle">Browser preview: webhooks arrive through the dev server instead.</p>}
      </div>
    </div>
  );
}

/** Exported for SSR testing of Local network focus and exposure explanation (#250). */
export function LocalNetworkSettingView({
  enabled,
  publishedWebhooks,
  focused,
  containerRef,
  switchRef,
  onToggle,
}: {
  enabled: boolean;
  publishedWebhooks: boolean;
  focused: boolean;
  containerRef?: React.Ref<HTMLDivElement>;
  switchRef?: React.Ref<HTMLButtonElement>;
  onToggle: () => void;
}) {
  return (
    <div
      ref={containerRef}
      className={clsx(
        !publishedWebhooks && "opacity-60",
        focused && "rounded-lg border border-[var(--accent)]/60 bg-bg/50 p-3 -m-3",
      )}
      data-local-network
      data-focused-setting={focused ? "true" : undefined}
    >
      <div className="flex items-center justify-between gap-4">
        <h3 id="setting-local-network" className="section-title !mb-0">
          Local network
        </h3>
        <Switch
          id="setting-local-network-switch"
          buttonRef={switchRef}
          ariaLabelledBy="setting-local-network"
          on={enabled}
          title={enabled ? "Stop serving mini apps on the local network" : "Serve mini apps on the local network"}
          onClick={onToggle}
        />
      </div>
      <p className="mt-2 text-[12px] leading-relaxed text-subtle">
        Lets phones on the same Wi-Fi open published mini apps at this computer's network address, on the same port. Only{" "}
        <span className="font-mono">/apps/…</span> pages are served there; webhooks and the editor stay on this computer.
      </p>
      <p
        className={clsx(
          "mt-2 flex items-start gap-1.5 text-[12px] leading-relaxed",
          enabled ? "text-[var(--danger)]" : "text-muted",
        )}
        data-local-network-exposure
      >
        <AlertTriangle size={12} className="mt-0.5 shrink-0" />
        Anyone on this network can open the pages, and the traffic isn't encrypted. Give each mini app an access code (its
        Settings tab) to keep strangers out.
      </p>
    </div>
  );
}

/** The runner's defaults, as `flow-app` saves them. */
export const RUNNER_DEFAULTS = { webhookPort: 8788, queueCapacity: 32 } as const;

/** Advanced runner settings' folded summary: what differs from the
 * defaults, or that both are in use. */
export function runnerAdvancedSummary(webhookPort: number, queueCapacity: number): string {
  const parts: string[] = [];
  if (webhookPort !== RUNNER_DEFAULTS.webhookPort) parts.push(`Port ${webhookPort}`);
  if (queueCapacity !== RUNNER_DEFAULTS.queueCapacity) parts.push(`Queue of ${queueCapacity} run${queueCapacity === 1 ? "" : "s"} per routine`);
  return parts.length ? parts.join(" · ") : "Port and queue size use their defaults";
}

export const runnerPortValid = (port: string) => {
  const n = Number(port);
  return port !== "" && Number.isInteger(n) && n >= 1024 && n <= 65535;
};
export const runnerCapacityValid = (capacity: string) => {
  const n = Number(capacity);
  return capacity !== "" && Number.isInteger(n) && n >= 1 && n <= 10000;
};
/** True when the typed port or queue size can't be saved. Before the
 * settings load both are empty, which isn't a problem. */
export function runnerAdvancedProblem(port: string, capacity: string): boolean {
  return (port !== "" && !runnerPortValid(port)) || (capacity !== "" && !runnerCapacityValid(capacity));
}

/** What the folded summary says while a typed value can't be saved. */
export function runnerAdvancedProblemText(port: string, capacity: string): string {
  const parts: string[] = [];
  if (port !== "" && !runnerPortValid(port)) parts.push("the port must be between 1024 and 65535");
  if (capacity !== "" && !runnerCapacityValid(capacity)) parts.push("the queue size must be from 1 to 10000");
  const text = `Not saved: ${parts.join(", and ")}.`;
  return text;
}

/** Settings for published routines (docs/PUBLISHED-ROUTINES-PLAN.md,
 * Phases 4 and 5). The background runner reads them within a few seconds. */
function RoutinesSection() {
  const focus = useAi((s) => s.focus);
  const [settings, setSettings] = useState<RoutineSettings | null>(null);
  const [port, setPort] = useState("");
  const [capacity, setCapacity] = useState("");
  const [publicUrl, setPublicUrl] = useState("");
  const localNetworkRef = useRef<HTMLDivElement>(null);
  const localNetworkSwitchRef = useRef<HTMLButtonElement>(null);
  const didFocus = useRef<string | null>(null);
  const publishedRef = useRef<HTMLDivElement>(null);
  const publishedSwitchRef = useRef<HTMLButtonElement>(null);
  const advancedRef = useRef<HTMLDetailsElement>(null);
  // A port or queue size that can't be saved keeps Advanced runner settings
  // open so its error shows (and stays open once fixed).
  const advancedProblem = runnerAdvancedProblem(port, capacity);
  // Open, each error shows beside its field; folded, the summary carries it (#387).
  const [advancedOpen, setAdvancedOpen] = useState(false);
  useEffect(() => {
    if (advancedProblem && advancedRef.current) advancedRef.current.open = true;
  }, [advancedProblem]);
  useEffect(() => {
    void api.routineSettings().then((s) => {
      setSettings(s);
      setPublicUrl(s.publicUrl);
      setPort(String(s.webhookPort));
      setCapacity(String(s.queueCapacity));
    });
  }, []);
  useEffect(() => {
    if (!settings || !focus) {
      if (!focus) didFocus.current = null;
      return;
    }
    if (didFocus.current === focus) return;
    didFocus.current = focus;
    const [box, button] = focus === "localNetwork" ? [localNetworkRef, localNetworkSwitchRef] : [publishedRef, publishedSwitchRef];
    box.current?.scrollIntoView({ block: "center", behavior: "instant" });
    button.current?.focus({ preventScroll: true });
  }, [settings, focus]);
  if (!settings) return <div className="h-40" />;
  const portValue = Number(port);
  const portValid = runnerPortValid(port);
  const capacityValue = Number(capacity);
  const capacityValid = runnerCapacityValid(capacity);
  const publicUrlValue = publicUrl.trim().replace(/\/+$/, "");
  const publicUrlValid = !publicUrlValue || /^https?:\/\/[^\s/]+/i.test(publicUrlValue);
  const save = async (next: RoutineSettings, message: string) => {
    try {
      await api.saveRoutineSettings(next);
      setSettings(next);
      toast(message);
    } catch (e) {
      toast(`Couldn't save: ${e}`);
    }
  };
  const savePort = () => {
    if (portValid && portValue !== settings.webhookPort)
      void save({ ...settings, webhookPort: portValue }, `Published webhooks now use port ${portValue}`);
  };
  const savePublicUrl = () => {
    if (publicUrlValid && publicUrlValue !== settings.publicUrl)
      void save(
        { ...settings, publicUrl: publicUrlValue },
        publicUrlValue ? `Share links now use ${publicUrlValue}` : "Share links no longer use a public address",
      );
  };
  const saveCapacity = () => {
    if (capacityValid && capacityValue !== settings.queueCapacity)
      void save({ ...settings, queueCapacity: capacityValue }, `Routines now queue at most ${capacityValue} runs`);
  };
  return (
    <div className="flex flex-col gap-6">
      <p className="text-[12.5px] leading-relaxed text-muted">
        How the background runner serves published routines. It reads these within a few seconds.
      </p>
      <div ref={publishedRef} data-setting-published-webhooks>
        <div className="flex items-center justify-between gap-4">
          <h3 className="section-title !mb-0">Published webhooks</h3>
          <Switch
            buttonRef={publishedSwitchRef}
            on={settings.publishedWebhooks}
            title={settings.publishedWebhooks ? "Turn published webhooks off" : "Turn published webhooks on"}
            onClick={() =>
              void save(
                { ...settings, publishedWebhooks: !settings.publishedWebhooks },
                settings.publishedWebhooks ? "Published webhooks are off" : "Published webhooks are on",
              )
            }
          />
        </div>
        <p className="mt-2 text-[12px] leading-relaxed text-subtle">
          Lets the runner serve published pages: workflow webhooks, workflow forms and published Mini App forms. Off, none of
          their links open. Lets a workflow with a Webhook trigger be published. The runner saves each request before answering it, so it runs even if
          the runner stops first, and answers 429 when the routine's queue is full. Give the Webhook a{" "}
          <span className="font-medium text-muted">Delivery ID header</span> (such as X-Delivery-Id) and a retried request is answered
          with its first run instead of running again, for 7 days.
        </p>
      </div>
      <LocalNetworkSettingView
        enabled={settings.localNetwork}
        publishedWebhooks={settings.publishedWebhooks}
        focused={focus === "localNetwork"}
        containerRef={localNetworkRef}
        switchRef={localNetworkSwitchRef}
        onToggle={() =>
          void save(
            { ...settings, localNetwork: !settings.localNetwork },
            settings.localNetwork ? "Mini apps are on this computer only" : "Mini apps are on the local network",
          )
        }
      />
      <div className={clsx(!settings.publishedWebhooks && "opacity-60")}>
        <h3 className="section-title">Your own public address</h3>
        <input
          value={publicUrl}
          onChange={(e) => setPublicUrl(e.target.value)}
          onBlur={savePublicUrl}
          onKeyDown={(e) => e.key === "Enter" && savePublicUrl()}
          placeholder="https://forms.example.com"
          aria-label="Your own public address"
          className="field w-80 font-mono text-[12px]"
        />
        <p className={clsx("mt-2 text-[12px]", publicUrlValid ? "text-subtle" : "text-[var(--danger)]")}>
          {publicUrlValid
            ? "The base URL of a tunnel you set up to the runner's port (Cloudflare Tunnel, ngrok, Tailscale Funnel…). Share links and QR codes use it; Minicoder doesn't open the tunnel."
            : "Start it with https:// or http://."}
        </p>
      </div>
      <details
        className="runner-advanced rounded-lg border border-line"
        data-runner-advanced
        ref={advancedRef}
        onToggle={(e) => setAdvancedOpen((e.currentTarget as HTMLDetailsElement).open)}
      >
        <summary className="runner-advanced-summary flex cursor-pointer list-none items-start gap-2 px-3 py-2.5">
          <ChevronRight size={14} className="runner-advanced-chevron mt-[2px] shrink-0 text-subtle" aria-hidden />
          <span className="flex min-w-0 flex-col gap-0.5">
            <span className="text-[12.5px] font-medium text-text">Advanced runner settings</span>
            {advancedProblem && !advancedOpen ? (
              <span className="text-[11.5px] text-[var(--danger)]" role="alert" data-runner-advanced-summary="problem">
                {runnerAdvancedProblemText(port, capacity)}
              </span>
            ) : (
              <span className="text-[11.5px] text-subtle" data-runner-advanced-summary>
                {runnerAdvancedSummary(settings.webhookPort, settings.queueCapacity)}
              </span>
            )}
          </span>
        </summary>
        <div className="flex flex-col gap-6 border-t border-line px-3 py-4">
          <div className={clsx(!settings.publishedWebhooks && "opacity-60")}>
            <h3 className="section-title">Runner's webhook port</h3>
            <div className="flex items-center gap-2">
              <span className="font-mono text-[12px] text-subtle">http://127.0.0.1:</span>
              <input
                value={port}
                onChange={(e) => setPort(e.target.value.replace(/\D/g, "").slice(0, 5))}
                onBlur={savePort}
                onKeyDown={(e) => e.key === "Enter" && savePort()}
                inputMode="numeric"
                aria-label="Runner's webhook port"
                className="field w-24 font-mono text-[12px]"
              />
              <span className="font-mono text-[12px] text-subtle">/hooks/…</span>
            </div>
            <p className={clsx("mt-2 text-[12px]", portValid ? "text-subtle" : "text-[var(--danger)]")} role={portValid ? undefined : "alert"}>
              {portValid
                ? "Not the editor's webhook port (Triggers): the app and the runner can listen at the same time."
                : "Use a port between 1024 and 65535."}
            </p>
          </div>
          <div className={clsx(!settings.publishedWebhooks && "opacity-60")}>
            <h3 className="section-title">Queue per routine</h3>
            <div className="flex items-center gap-2">
              <input
                value={capacity}
                onChange={(e) => setCapacity(e.target.value.replace(/\D/g, "").slice(0, 5))}
                onBlur={saveCapacity}
                onKeyDown={(e) => e.key === "Enter" && saveCapacity()}
                inputMode="numeric"
                aria-label="Queue per routine"
                className="field w-20 font-mono text-[12px]"
              />
              <span className="text-[12px] text-subtle">runs waiting or going</span>
            </div>
            <p className={clsx("mt-2 text-[12px]", capacityValid ? "text-subtle" : "text-[var(--danger)]")} role={capacityValid ? undefined : "alert"}>
              {capacityValid ? "Requests beyond this are refused with 429 and Retry-After, and not saved." : "Use a number from 1 to 10000."}
            </p>
          </div>
        </div>
      </details>
      {transport === "simulator" && (
        <p className="text-[12px] text-subtle">Browser preview: there's no background runner here, so these are only remembered.</p>
      )}
    </div>
  );
}

/** How customer IDs look: one sequence for the whole workspace, set once
 * before the first is given out (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1). */
function PeopleSection() {
  const [format, setFormat] = useState<CustomerIdFormat | null>(null);
  const [prefix, setPrefix] = useState("");
  const [width, setWidth] = useState(4);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.customerIdFormat().then((f) => {
      setFormat(f);
      setPrefix(f.prefix);
      setWidth(f.width);
    }, (e) => setError(String(e)));
  }, []);
  if (!format) return <p className="text-muted">{error ?? "Loading…"}</p>;
  const changed = prefix !== format.prefix || width !== format.width;
  const example = `${prefix}${"42".padStart(width, "0").slice(-width)}`;
  const save = async () => {
    try {
      const f = await api.saveCustomerIdFormat(prefix, width);
      setFormat(f);
      setError(null);
      toast("Customer ID format saved");
    } catch (e) {
      setError(String(e));
    }
  };
  return (
    <div className="flex flex-col gap-3" data-people-settings>
      <h3 className="section-title">Customer IDs</h3>
      <p className="text-[12.5px] text-muted">
        Each person gets one customer ID for the whole workspace, the same on every form, and it's never given to anyone else.
        Turn on <b>Customer ID</b> in a form's Settings to add it to its records and use <code>{"{{customer_id}}"}</code> in
        thank-you messages and emails.
      </p>
      <div className="flex flex-wrap items-end gap-3">
        <label className="flex flex-col gap-1">
          <span className="text-[11.5px] font-medium text-muted">Prefix</span>
          <input className="field w-[120px]" aria-label="Prefix" value={prefix} disabled={format.locked} onChange={(e) => setPrefix(e.target.value)} />
        </label>
        <label className="flex flex-col gap-1">
          <span className="text-[11.5px] font-medium text-muted">Digits</span>
          <input
            className="field w-[80px]"
            aria-label="Digits"
            type="number"
            min={1}
            max={9}
            value={width}
            disabled={format.locked}
            onChange={(e) => setWidth(Number(e.target.value) || 1)}
          />
        </label>
        {!format.locked && (
          <button className="btn" disabled={!changed} onClick={() => void save()}>
            Save
          </button>
        )}
      </div>
      <p className="text-[12.5px] text-muted" data-customer-id-example>
        {format.locked
          ? `Customer IDs have been given out, so the format stays as it is. The next is ${format.next}.`
          : `They'll look like ${example}. The format can't change once the first one is given out.`}
      </p>
      {error && <p role="alert" className="text-[12.5px] text-danger">{error}</p>}
    </div>
  );
}

function AppearanceSection() {
  const theme = useApp((s) => s.theme);
  const setTheme = useApp((s) => s.setTheme);
  return (
    <div>
      <h3 className="section-title">Theme</h3>
      <Segmented
        value={theme}
        onChange={(v) => setTheme(v as ThemePref)}
        options={[
          { value: "light", label: "Light", icon: <Sun size={13} /> },
          { value: "dark", label: "Dark", icon: <Moon size={13} /> },
          { value: "system", label: "System", icon: <Monitor size={13} /> },
        ]}
      />
    </div>
  );
}
