import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AiSettings,
  InboxPage,
  Reviewed,
  PageReviewed,
  DraftView,
  OutboxEmail,
  LabelProposal,
  CaseDraft,
  NewCase,
  TestCase,
  TestReport,
  Connection,
  ConnectionKind,
  ConnectionStatus,
  MailFolders,
  NotionDataSources,
  NotionProperty,
  OutlookSetup,
  GmailSetup,
  SignIn,
  Draft,
  ImportReport,
  Bundle,
  InputSet,
  Template,
  Issue,
  Progress,
  Proposal,
  Suggestion,
  JsonValue,
  McpServer,
  McpServerStatus,
  McpToolInfo,
  OpenWait,
  WaitReply,
  PluginInfo,
  QueueItem,
  RoutineRun,
  RoutineSettings,
  PublishResult,
  RoutineStatus,
  RunnerStatus,
  RunTrigger,
  TriggerPreview,
  TriggerSettings,
  WorkflowTriggers,
  NodeDescriptor,
  ProviderKind,
  ProviderStatus,
  RunEvent,
  RunOptions,
  RunRecord,
  RunSummary,
  Workflow,
  WorkflowSummary,
  MiniApp,
  AppShare,
  LinkTest,
  MiniAppDeleteResult,
  MiniAppDeleteState,
  MiniAppDraft,
  MiniAppSummary,
  MiniAppTemplate,
  MiniAppSettings,
  TemplateList,
  MiniAppOverview,
  SummaryQuery,
  ImportRow,
  RecordImport,
  EventAppCount,
  RecordPage,
  RecordQuery,
  Submitted,
  Event as SignUpEvent,
  CustomerIdFormat,
  ForgetCounts,
  Person,
  PersonDetail,
  PeopleList,
  ListMember,
  MemberChange,
  MemberResult,
  ListRule,
  Who,
  EventDraft,
} from "./types";
import { download, downloadBlob, fileStem } from "./files";

import { httpApi } from "./http";
import { createTriggerHub, type TriggerHubSim } from "./simulate-triggers";

export const inTauri = isTauri();

/** Where the UI's commands go: the desktop app's Rust side over Tauri IPC,
 * a Minicoder server over HTTP (`minicoder-cli serve --http`, see
 * docs/PHASE-7-SERVER.md), or the in-browser simulators.
 *
 * `pnpm dev:ui` starts a server and sets `MINICODER_SERVER`, so Vite
 * proxies `/api` to it. `pnpm dev:ui:sim` (plain Vite, no server) uses the
 * simulators, for screenshots of AI features with no keys or network. A production build outside Tauri is being served by the server
 * itself (`--ui dist`), so it uses `/api` on its own origin. */
export const transport: "tauri" | "server" | "simulator" = inTauri
  ? "tauri"
  : import.meta.env.VITE_MINICODER_SERVER || !import.meta.env.DEV
    ? "server"
    : "simulator";

/** Whether commands reach the real Rust services (keys in a keychain, real
 * runs), not the browser simulators. */
export const realBackend = transport !== "simulator";

/** A new connection, before it has an id. */
export interface ResolvedNotionTarget {
  id: string;
  name: string;
  workspace: string;
  workspaceName: string;
  targetKind: "page" | "data_source";
}

export interface ConnectionDraft {
  name: string;
  kind: ConnectionKind;
  header?: string;
  hostAllowlist: string[];
}

import type { ChatInput, ChatResult } from "./chat";
export interface Api {
  chat<T extends ChatInput>(input: T): Promise<ChatResult<T>>;
  nodeCatalog(): Promise<NodeDescriptor[]>;
  listWorkflows(): Promise<WorkflowSummary[]>;
  createWorkflow(name: string): Promise<Workflow>;
  duplicateWorkflow(id: string): Promise<Workflow>;
  loadWorkflow(id: string): Promise<Workflow>;
  saveWorkflow(workflow: Workflow): Promise<void>;
  renameWorkflow(id: string, name: string): Promise<void>;
  deleteWorkflow(id: string): Promise<void>;
  // `.minicoder` bundles (docs/PHASE-7-BUNDLES.md). Export asks where to
  // save (a dialog, or a download) and resolves with where it went, or
  // null if cancelled. Import asks for a file and resolves with the
  // report, or null if cancelled.
  exportWorkflow(id: string, name: string): Promise<string | null>;
  importWorkflow(): Promise<ImportReport | null>;
  reviewBundleTests(id: string): Promise<Bundle>;
  saveReviewedBundle(bundle: Bundle): Promise<string | null>;
  /** The templates gallery, built from the docs/ examples. */
  listTemplates(): Promise<Template[]>;
  /** Saves a template as new workflows, like an import. */
  useTemplate(id: string): Promise<ImportReport>;
  /** Starts a run and resolves with its id; events stream to `onEvent`.
   * Rejects with one validation problem per line if it can't run. The run
   * is in the history by the time `runFinished` arrives. */
  runWorkflow(
    workflow: Workflow,
    input: JsonValue,
    onEvent: (e: RunEvent) => void,
    options?: RunOptions,
  ): Promise<string>;
  cancelRun(runId: string): Promise<boolean>;
  /** A workflow's past runs, newest first. */
  listRuns(workflowId: string): Promise<RunSummary[]>;
  loadRun(id: string): Promise<RunRecord>;
  deleteRun(id: string): Promise<void>;
  aiSettings(): Promise<AiSettings>;
  saveAiSettings(settings: AiSettings): Promise<void>;
  /** Which providers have a key. The keys themselves never reach the UI. */
  aiProviders(): Promise<ProviderStatus[]>;
  setAiKey(provider: ProviderKind, key: string): Promise<ProviderStatus[]>;
  clearAiKey(provider: ProviderKind): Promise<ProviderStatus[]>;
  /** Connections and whether each has a value. Values never reach the UI:
   * they go in through create/update and stay in the keychain. */
  listConnections(): Promise<ConnectionStatus[]>;
  createConnection(draft: ConnectionDraft, value: string): Promise<ConnectionStatus[]>;
  /** `value` null keeps the stored value. */
  updateConnection(connection: Connection, value: string | null): Promise<ConnectionStatus[]>;
  deleteConnection(id: string): Promise<ConnectionStatus[]>;
  /** Connect Outlook: the client ID and permissions a sign-in uses. */
  outlookSetup(): Promise<OutlookSetup>;
  /** Starts a sign-in (opening the browser on the desktop); `reconnect`
   * is the id of the connection to sign in again for. `readText` also asks
   * for Mail.Read, so **What needs a reply?** can read message text. */
  /** `sendMail` (**Also send mail**) also asks for Mail.Send, so approved
   * replies can be sent. */
  outlookConnect(clientId: string | null, reconnect: string | null, readText: boolean, sendMail?: boolean): Promise<SignIn>;
  /** Resolves with the connections once the sign-in finishes. */
  outlookConnectWait(id: string): Promise<ConnectionStatus[]>;
  outlookConnectCancel(id: string): Promise<void>;
  /** The folders of an Outlook connection, for the folder picker. */
  outlookFolders(connection: string): Promise<MailFolders>;
  /** Connect Gmail: the OAuth client and scopes a sign-in uses. */
  gmailSetup(): Promise<GmailSetup>;
  /** Starts a Gmail sign-in; wait for it with `outlookConnectWait`, which
   * serves both. `readText` asks for gmail.readonly instead of
   * gmail.metadata. Never a scope that sends or changes mail. */
  gmailConnect(clientId: string | null, clientSecret: string | null, reconnect: string | null, readText: boolean): Promise<SignIn>;
  /** The labels of a Gmail connection, for the label picker. */
  gmailLabels(connection: string): Promise<MailFolders>;
  /** Connect Notion: checks an integration token with Notion and saves it,
   * as a new connection or (`reconnect`) as that connection's new token. */
  notionConnect(token: string, reconnect: string | null, approvedWrites?: boolean): Promise<ConnectionStatus[]>;
  /** The data sources a Notion connection can reach, for the picker. */
  notionDataSources(connection: string): Promise<NotionDataSources>;
  /** A data source's status, select and date properties, with options,
   * for the **Flag when…** rules editor. */
  notionResolveWriteTarget(connection: string, input: string, allowDatabase: boolean): Promise<ResolvedNotionTarget>;
  notionProperties(connection: string, dataSource: string): Promise<NotionProperty[]>;
  // MCP servers. The app starts each on first use and stops it on exit.
  listMcpServers(): Promise<McpServerStatus[]>;
  /** Creates or updates; `previous` is the old name when renamed. */
  saveMcpServer(server: McpServer, previous: string | null): Promise<McpServerStatus[]>;
  deleteMcpServer(name: string): Promise<McpServerStatus[]>;
  /** The server's tools, starting it if need be. */
  mcpTools(name: string): Promise<McpToolInfo[]>;
  // Plugin nodes (WebAssembly components). Installing or removing one
  // changes `nodeCatalog`.
  listPlugins(): Promise<PluginInfo[]>;
  /** Installs a `.wasm` file, sent as base64; rejects with why it can't. */
  installPlugin(data: string): Promise<PluginInfo[]>;
  removePlugin(id: string): Promise<PluginInfo[]>;
  // Copilot. Failures reject with a `CopilotError` (see `copilotError`).
  /** What would stop the workflow from running, nodes named by label. */
  copilotValidate(workflow: Workflow): Promise<Issue[]>;
  /** `request` names the call for `copilotCancel`. */
  copilotDescribe(prompt: string, onProgress: (p: Progress) => void, request?: string): Promise<Draft>;
  copilotEdit(workflow: Workflow, prompt: string, onProgress: (p: Progress) => void, request?: string): Promise<Proposal>;
  copilotFix(workflow: Workflow, onProgress: (p: Progress) => void, request?: string): Promise<Proposal>;
  /** Stops a describe, edit or fix call, model request included; the call
   * rejects with a `cancelled` error. False if it already finished. */
  copilotCancel(request: string): Promise<boolean>;
  copilotSuggest(workflow: Workflow, nodeId: string): Promise<Suggestion[]>;
  copilotExplain(workflow: Workflow, nodeId: string): Promise<string>;
  copilotTestInputs(workflow: Workflow): Promise<InputSet[]>;
  // Triggers (schedule, webhook, file watcher).
  /** Turns a workflow's triggers on; rejects if it can't run or has none. */
  enableTriggers(workflowId: string): Promise<WorkflowTriggers>;
  disableTriggers(workflowId: string): Promise<WorkflowTriggers>;
  /** Every enabled workflow's triggers. */
  triggerStatuses(): Promise<WorkflowTriggers[]>;
  /** Next times, URL or folder for a trigger node's config (enabled or not). */
  triggerPreview(workflowId: string, kind: string, config: JsonValue): Promise<TriggerPreview>;
  triggerSettings(): Promise<TriggerSettings>;
  saveTriggerSettings(settings: TriggerSettings): Promise<void>;
  /** Live updates: status changes and finished trigger runs. */
  /** Every open wait (paused runs), oldest first. */
  listWaits(): Promise<OpenWait[]>;
  /** Answers a wait (an approval's choice, or a Wait for answers node's
   * answers keyed by field); resumes the paused node. */
  answerWait(runId: string, key: string, reply: WaitReply): Promise<void>;
  /** Calls `on` when a run is saved (a checkpoint or its end) or a wait
   * opens or closes. Resolves with an unsubscribe. */
  onRunsChanged(on: () => void): Promise<() => void>;
  onTriggers(on: { status: (s: WorkflowTriggers) => void; run: (r: RunSummary) => void }): Promise<() => void>;
  // Published routines (docs/PUBLISHED-ROUTINES-PLAN.md). The background
  // runner is another process: nothing is pushed, so callers poll.
  /** Publishes the saved draft as the active revision, once its saved
   * tests pass on it (Phase 7): a failed or outdated check comes back with
   * `published: false` and says why. */
  publishRoutine(workflowId: string): Promise<PublishResult>;
  pauseRoutine(workflowId: string): Promise<RoutineStatus>;
  resumeRoutine(workflowId: string): Promise<RoutineStatus>;
  unpublishRoutine(workflowId: string): Promise<RoutineStatus>;
  /** Live: the active revision, unpublished edits, next run, last result,
   * queue and runner, for any workflow (published or not). */
  routineStatus(workflowId: string): Promise<RoutineStatus>;
  /** The runs the background runner admitted, newest first. */
  routineHistory(workflowId: string): Promise<RoutineRun[]>;
  /** The labels a routine's digests suggested, newest first (pending
   * ones past their expiry come back expired). */
  labelProposals(workflowId: string): Promise<LabelProposal[]>;
  /** Approves (adds the label after rechecking the issue) or skips one
   * suggestion. Deciding again changes nothing. */
  decideLabel(id: string, approve: boolean): Promise<LabelProposal>;
  /** Inbox: one page of every routine's pending label suggestions,
   * soonest to expire first, after `after` (a page's `next`), with how
   * many are pending across all pages. Decide them with `decideLabel`. */
  inbox(after?: string, limit?: number): Promise<InboxPage>;
  /** Marks a possible reply reviewed, for the question the person saw
   * (`messageId`). A newer question leaves it open: outcome `newer`. */
  reviewReply(id: string, messageId: string): Promise<Reviewed>;
  /** Marks a flagged Notion page reviewed, for the raise the person saw
   * (`raisedAt`). A later raise leaves it open: outcome `newer`. */
  reviewPage(id: string, raisedAt: string): Promise<PageReviewed>;
  /** A possible reply and its local draft. Drafting never calls Outlook. */
  replyDraft(id: string): Promise<DraftView>;
  /** Saves the draft reply's text. `messageId` is the message the draft
   * answers; naming the item's newer question answers that one instead. */
  saveReplyDraft(id: string, messageId: string, body: string): Promise<DraftView>;
  discardReplyDraft(id: string): Promise<DraftView>;
  /** Proposes sending the item's saved draft reply (Phase 5 of the email
   * plan). Nothing is sent until the proposal is approved. */
  proposeReply(id: string): Promise<OutboxEmail>;
  /** Approves and sends a proposal, naming the approval the person saw.
   * Approving again, or an approval of values that changed since, sends
   * nothing. */
  approveEmail(id: string, approval: string): Promise<OutboxEmail>;
  rejectEmail(id: string): Promise<OutboxEmail>;
  /** Sends a failed or uncertain email again, naming the attempt the
   * person saw. */
  sendEmailAgain(id: string, attempts: number): Promise<OutboxEmail>;
  /** Looks in Sent Items for an uncertain email. */
  checkSentItems(id: string): Promise<OutboxEmail>;
  /** Edits a mini app email waiting for approval (docs/MINI-APPS-PLAN.md,
   * Phase 3b): it needs a new approval. */
  editEmail(id: string, subject: string, body: string): Promise<OutboxEmail>;
  /** Queues an interrupted run again on its revision. */
  rerunRoutine(runId: string): Promise<QueueItem>;
  runnerStatus(): Promise<RunnerStatus>;
  /** Installs, reloads or removes the runner's agent to match. */
  repairRunner(): Promise<RunnerStatus>;
  /** Settings for published routines: published webhooks (on by
   * default), the runner's webhook port, the queue's capacity. */
  routineSettings(): Promise<RoutineSettings>;
  saveRoutineSettings(settings: RoutineSettings): Promise<void>;
  // Saved workflow tests (Phase 6).
  /** Save as test, first step: a History run as a case to review. */
  captureTest(runId: string): Promise<CaseDraft>;
  /** Saves a reviewed case; values at `redact` are replaced first. */
  saveTest(testCase: NewCase): Promise<TestCase>;
  listTests(workflowId: string): Promise<TestCase[]>;
  deleteTest(testId: string): Promise<void>;
  /** Runs saved tests against the saved draft; nothing goes to History. */
  runTests(workflowId: string, testIds?: string[]): Promise<TestReport>;
  // Mini apps (docs/MINI-APPS-PLAN.md, Phase 1).
  listMiniApps(): Promise<MiniAppSummary[]>;
  getMiniApp(id: string): Promise<MiniApp>;
  /** Creates the app (`id` null) or saves it; a new revision only when its
   * fields or settings changed. */
  saveMiniApp(app: MiniAppDraft): Promise<MiniApp>;
  /** Deletes the app with its records; resolves with how many went. */
  miniAppDeleteState(id: string): Promise<MiniAppDeleteState>;
  deleteMiniApp(id: string, confirmed: MiniAppDeleteState): Promise<MiniAppDeleteResult>;
  /** **Try it**: adds a record with source `page` and resolves with what
   * the guest sees next, or rejects with what's wrong, field by field
   * (`Email: Enter an email address`). */
  submitMiniApp(id: string, values: Record<string, JsonValue>): Promise<Submitted>;
  miniAppRecords(id: string, query: RecordQuery): Promise<RecordPage>;
  /** **Export CSV**: saves the records matching `query` (a dialog, or a
   * download); resolves with where they went, or null if cancelled. */
  exportMiniAppRecords(id: string, name: string, query: RecordQuery): Promise<string | null>;
  deleteMiniAppRecord(id: string): Promise<void>;
  // Published pages (Phase 5).
  /** The **Published** switch: the runner serves `/apps/<slug>` while on. */
  publishMiniApp(id: string, published: boolean): Promise<MiniApp>;
  /** Where the page can be reached: this computer, the local network,
   * the user's own public address. */
  miniAppShare(id: string): Promise<AppShare>;
  /** **Test link**: fetches the page at the user's own public address. */
  testMiniAppLink(id: string, eventId?: string): Promise<LinkTest>;
  /** **Test link** for a published workflow's Form trigger: reads the
   * page Live links to, and submits nothing (#259). */
  testFormLink(workflowId: string, url: string): Promise<LinkTest>;
  /** **Download PNG**: saves the QR code (a dialog, or a download);
   * resolves with where it went, or null if cancelled. */
  exportMiniAppQr(name: string, png: Uint8Array): Promise<string | null>;
  // Overview (Phase 1c).
  /** Totals, records per day by source, counts per answer and seats per
   * event, counted by the store. */
  miniAppSummary(id: string, query: SummaryQuery): Promise<MiniAppOverview>;
  /** Adds records that arrived earlier, with source `import`. */
  importMiniAppRecords(id: string, records: ImportRow[]): Promise<RecordImport>;
  /** Overview's **Export CSV**: saves `csv` (a dialog, or a download);
   * resolves with where it went, or null if cancelled. */
  exportMiniAppOverview(name: string, csv: string): Promise<string | null>;
  // Templates (Phase 2).
  /** The built-in templates and the user's own (**Yours**). */
  listMiniAppTemplates(): Promise<TemplateList>;
  /** **Save as template**: keeps the fields and settings, without the
   * linked events. */
  saveMiniAppTemplate(name: string, fields: JsonValue, settings: MiniAppSettings): Promise<MiniAppTemplate>;
  renameMiniAppTemplate(id: string, name: string): Promise<MiniAppTemplate>;
  deleteMiniAppTemplate(id: string): Promise<void>;
  /** An event's records per mini app, for its page in Events. */
  eventApps(eventId: string): Promise<EventAppCount[]>;
  // Events and quotas (Phase 1b).
  /** Every event, soonest first, with its seats as they stand. */
  listEvents(): Promise<SignUpEvent[]>;
  /** Creates (`id` null) or saves an event, including closing it by hand. */
  saveEvent(event: EventDraft): Promise<SignUpEvent>;
  setEventClosed(id: string, closed: boolean): Promise<SignUpEvent>;
  /** Refused while it has records (close it instead) or a mini app links it. */
  deleteEvent(id: string): Promise<void>;
  /** Who's waiting on an event's waitlist, in order (people and lists, Phase 4). */
  eventWaitlist(id: string): Promise<ListMember[]>;
  /** **Promote** by hand: out of order, if their seats fit. */
  promoteFromWaitlist(id: string, personId: string): Promise<SignUpEvent>;
  // People (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1).
  /** People across forms, newest first, matching `search` when given. */
  listPeople(search?: string | null): Promise<Person[]>;
  /** A person, by id or customer ID, with their records across forms. */
  getPerson(id: string): Promise<PersonDetail>;
  /** What **Forget this person** would wipe. */
  forgetPreview(id: string): Promise<ForgetCounts>;
  /** Forgets the person everywhere; can't be undone. */
  forgetPerson(id: string): Promise<ForgetCounts>;
  customerIdFormat(): Promise<CustomerIdFormat>;
  /** Refused once any customer ID has been given out. */
  saveCustomerIdFormat(prefix: string, width: number): Promise<CustomerIdFormat>;
  // Lists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2).
  listLists(): Promise<PeopleList[]>;
  /** Creates (`id` null) or renames a list and sets whether it's ordered. */
  saveList(id: string | null, name: string, ordered: boolean): Promise<PeopleList>;
  /** Refused while a form or event uses it. */
  deleteList(id: string): Promise<void>;
  /** Members from a rule (Phase 6), or by hand again with `null`. */
  saveListRule(id: string, rule: ListRule | null): Promise<PeopleList>;
  /** Active members in order, then (with `all`) everyone who left. */
  listMembers(id: string, all: boolean): Promise<ListMember[]>;
  addToList(id: string, who: Who): Promise<MemberResult>;
  removeFromList(id: string, personId: string): Promise<MemberResult | null>;
  /** Moves a member of an ordered list to `position` (1 is first). */
  moveListMember(id: string, personId: string, position: number): Promise<ListMember[]>;
  /** Newest first; one person's when given. */
  listHistory(id: string, personId?: string | null): Promise<MemberChange[]>;
}

const channel = <T,>(fn: (v: T) => void) => {
  const c = new Channel<T>();
  c.onmessage = fn;
  return c;
};

export const DEFAULT_AI_SETTINGS: AiSettings = {
  defaultProvider: "openrouter",
  openrouterModel: "anthropic/claude-sonnet-5.5",
  anthropicModel: "claude-sonnet-5-5",
  openaiModel: "gpt-5",
  ollamaModel: "llama3.2",
  ollamaUrl: "http://localhost:11434",
};

export const PROVIDER_LABELS: Record<ProviderKind, string> = {
  openrouter: "OpenRouter",
  anthropic: "Anthropic",
  openai: "OpenAI",
  ollama: "Ollama",
};

const tauriApi: Api = {
  chat: (input) => invoke("chat", { input }),
  nodeCatalog: () => invoke("node_catalog"),
  listWorkflows: () => invoke("workflow_list"),
  createWorkflow: (name) => invoke("workflow_create", { name }),
  duplicateWorkflow: (id) => invoke("workflow_duplicate", { id }),
  loadWorkflow: (id) => invoke("workflow_load", { id }),
  saveWorkflow: (workflow) => invoke("workflow_save", { workflow }),
  renameWorkflow: (id, name) => invoke("workflow_rename", { id, name }),
  deleteWorkflow: (id) => invoke("workflow_delete", { id }),
  exportWorkflow: (id) => invoke("bundle_export_file", { id, description: null }),
  importWorkflow: () => invoke("bundle_import_file"),
  reviewBundleTests: (id) => invoke("bundle_export", { id, description: null, includeTests: true }),
  saveReviewedBundle: (bundle) => invoke("bundle_save_reviewed", { bundle }),
  listTemplates: () => invoke("template_list"),
  useTemplate: (id) => invoke("template_use", { id }),
  runWorkflow: (workflow, input, onEvent, options) => {
    const onEventChannel = new Channel<RunEvent>();
    onEventChannel.onmessage = onEvent;
    return invoke("run_workflow", { workflow, input, options: options ?? null, onEvent: onEventChannel });
  },
  cancelRun: (runId) => invoke("cancel_run", { runId }),
  listRuns: (workflowId) => invoke("run_list", { workflowId }),
  loadRun: (id) => invoke("run_load", { id }),
  deleteRun: (id) => invoke("run_delete", { id }),
  aiSettings: () => invoke("ai_settings"),
  saveAiSettings: (settings) => invoke("ai_save_settings", { settings }),
  aiProviders: () => invoke("ai_providers"),
  setAiKey: (provider, key) => invoke("ai_set_key", { provider, key }),
  clearAiKey: (provider) => invoke("ai_clear_key", { provider }),
  listConnections: () => invoke("connection_list"),
  createConnection: (draft, value) =>
    invoke("connection_create", {
      name: draft.name,
      kind: draft.kind,
      header: draft.header ?? null,
      hostAllowlist: draft.hostAllowlist,
      value,
    }),
  updateConnection: (connection, value) => invoke("connection_update", { connection, value }),
  deleteConnection: (id) => invoke("connection_delete", { id }),
  outlookSetup: () => invoke("outlook_setup"),
  outlookConnect: (clientId, reconnect, readText, sendMail = false) =>
    invoke("outlook_connect", { clientId, reconnect, readText, sendMail }),
  outlookConnectWait: (id) => invoke("outlook_connect_wait", { id }),
  outlookConnectCancel: (id) => invoke("outlook_connect_cancel", { id }),
  outlookFolders: (connection) => invoke("outlook_folders", { connection }),
  gmailSetup: () => invoke("gmail_setup"),
  gmailConnect: (clientId, clientSecret, reconnect, readText) => invoke("gmail_connect", { clientId, clientSecret, reconnect, readText }),
  gmailLabels: (connection) => invoke("gmail_labels", { connection }),
  notionConnect: (token, reconnect, approvedWrites) => invoke("notion_connect", { token, reconnect, approvedWrites }),
  notionDataSources: (connection) => invoke("notion_data_sources", { connection }),
  notionResolveWriteTarget: (connection, input, allowDatabase) => invoke("notion_resolve_write_target", { connection, input, allowDatabase }),
  notionProperties: (connection, dataSource) => invoke("notion_properties", { connection, dataSource }),
  listMcpServers: () => invoke("mcp_list"),
  saveMcpServer: (server, previous) => invoke("mcp_save", { server, previous }),
  deleteMcpServer: (name) => invoke("mcp_delete", { name }),
  mcpTools: (name) => invoke("mcp_tools", { name }),
  listPlugins: () => invoke("plugin_list"),
  installPlugin: (data) => invoke("plugin_install", { data }),
  removePlugin: (id) => invoke("plugin_remove", { id }),
  copilotValidate: (workflow) => invoke("copilot_validate", { workflow }),
  copilotDescribe: (prompt, onProgress, request) =>
    invoke("copilot_describe", { prompt, onProgress: channel(onProgress), request }),
  copilotEdit: (workflow, prompt, onProgress, request) =>
    invoke("copilot_edit", { workflow, prompt, onProgress: channel(onProgress), request }),
  copilotFix: (workflow, onProgress, request) => invoke("copilot_fix", { workflow, onProgress: channel(onProgress), request }),
  copilotCancel: (request) => invoke("copilot_cancel", { request }),
  copilotSuggest: (workflow, nodeId) => invoke("copilot_suggest", { workflow, nodeId }),
  copilotExplain: (workflow, nodeId) => invoke("copilot_explain", { workflow, nodeId }),
  copilotTestInputs: (workflow) => invoke("copilot_test_inputs", { workflow }),
  enableTriggers: (workflowId) => invoke("triggers_enable", { workflowId }),
  disableTriggers: (workflowId) => invoke("triggers_disable", { workflowId }),
  triggerStatuses: () => invoke("triggers_status"),
  triggerPreview: (workflowId, kind, config) => invoke("trigger_preview", { workflowId, kind, config }),
  triggerSettings: () => invoke("trigger_settings"),
  saveTriggerSettings: (settings) => invoke("trigger_save_settings", { settings }),
  listWaits: () => invoke("waits_list"),
  answerWait: (runId, key, reply) =>
    invoke("run_answer", { runId, key, choice: reply.choice ?? null, comment: reply.comment ?? null, data: reply.data ?? null }),
  onRunsChanged: async (on) => {
    const stops = await Promise.all([listen("run-saved", () => on()), listen("waits-changed", () => on())]);
    return () => stops.forEach((stop) => stop());
  },
  onTriggers: async (on) => {
    const stops = await Promise.all([
      listen<WorkflowTriggers>("trigger-status", (e) => on.status(e.payload)),
      listen<RunSummary>("trigger-run", (e) => on.run(e.payload)),
    ]);
    return () => stops.forEach((stop) => stop());
  },
  publishRoutine: (workflowId) => invoke("routine_publish", { workflowId }),
  pauseRoutine: (workflowId) => invoke("routine_pause", { workflowId }),
  resumeRoutine: (workflowId) => invoke("routine_resume", { workflowId }),
  unpublishRoutine: (workflowId) => invoke("routine_unpublish", { workflowId }),
  routineStatus: (workflowId) => invoke("routine_status", { workflowId }),
  routineHistory: (workflowId) => invoke("routine_history", { workflowId }),
  labelProposals: (workflowId) => invoke("label_proposals", { workflowId }),
  decideLabel: (id, approve) => invoke("label_decide", { id, approve }),
  inbox: (after, limit) => invoke("inbox", { after: after ?? null, limit: limit ?? null }),
  reviewReply: (id, messageId) => invoke("reply_review", { id, messageId }),
  reviewPage: (id, raisedAt) => invoke("page_review", { id, raisedAt }),
  replyDraft: (id) => invoke("reply_draft", { id }),
  saveReplyDraft: (id, messageId, body) => invoke("reply_draft_save", { id, messageId, body }),
  discardReplyDraft: (id) => invoke("reply_draft_discard", { id }),
  proposeReply: (id) => invoke("reply_propose", { id }),
  approveEmail: (id, approval) => invoke("email_approve", { id, approval }),
  rejectEmail: (id) => invoke("email_reject", { id }),
  sendEmailAgain: (id, attempts) => invoke("email_send_again", { id, attempts }),
  checkSentItems: (id) => invoke("email_check_sent", { id }),
  editEmail: (id, subject, body) => invoke("email_edit", { id, subject, body }),
  rerunRoutine: (runId) => invoke("routine_rerun", { runId }),
  runnerStatus: () => invoke("runner_status"),
  repairRunner: () => invoke("runner_repair"),
  routineSettings: () => invoke("routine_settings"),
  saveRoutineSettings: (settings) => invoke("routine_save_settings", { settings }),
  captureTest: (runId) => invoke("test_capture", { runId }),
  saveTest: (testCase) => invoke("test_save", { case: testCase }),
  listTests: (workflowId) => invoke("test_list", { workflowId }),
  deleteTest: (testId) => invoke("test_delete", { testId }),
  runTests: (workflowId, testIds) => invoke("test_run", { workflowId, testIds: testIds ?? null }),
  listMiniApps: () => invoke("mini_app_list"),
  getMiniApp: (id) => invoke("mini_app_get", { id }),
  saveMiniApp: (app) => invoke("mini_app_save", { app }),
  miniAppDeleteState: (id) => invoke("mini_app_delete_state", { id }),
  deleteMiniApp: (id, confirmed) => invoke("mini_app_delete", { id, confirmed }),
  submitMiniApp: (id, values) => invoke("mini_app_submit", { id, values }),
  miniAppRecords: (id, query) => invoke("mini_app_records", { id, query }),
  exportMiniAppRecords: (id, _name, query) => invoke("mini_app_records_csv_file", { id, query }),
  deleteMiniAppRecord: (id) => invoke("mini_app_record_delete", { id }),
  publishMiniApp: (id, published) => invoke("mini_app_publish", { id, published }),
  miniAppShare: (id) => invoke("mini_app_share", { id }),
  testMiniAppLink: (id, eventId) => invoke("mini_app_test_link", { id, eventId }),
  testFormLink: (workflowId, url) => invoke("routine_test_form_link", { workflowId, url }),
  exportMiniAppQr: (name, png) => invoke("mini_app_qr_png_file", { name, png: Array.from(png) }),
  miniAppSummary: (id, query) => invoke("mini_app_summary", { id, query }),
  importMiniAppRecords: (id, records) => invoke("mini_app_import", { id, records }),
  exportMiniAppOverview: (name, csv) => invoke("mini_app_overview_csv_file", { name, csv }),
  listMiniAppTemplates: () => invoke("mini_app_template_list"),
  saveMiniAppTemplate: (name, fields, settings) => invoke("mini_app_template_save", { name, fields, settings }),
  renameMiniAppTemplate: (id, name) => invoke("mini_app_template_rename", { id, name }),
  deleteMiniAppTemplate: (id) => invoke("mini_app_template_delete", { id }),
  eventApps: (id) => invoke("event_apps", { id }),
  listEvents: () => invoke("event_list"),
  saveEvent: (event) => invoke("event_save", { event }),
  setEventClosed: (id, closed) => invoke("event_set_closed", { id, closed }),
  deleteEvent: (id) => invoke("event_delete", { id }),
  eventWaitlist: (id) => invoke("event_waitlist", { id }),
  promoteFromWaitlist: (id, personId) => invoke("event_promote", { id, personId }),
  listPeople: (search) => invoke("people_list", { search: search ?? null }),
  getPerson: (id) => invoke("person_get", { id }),
  forgetPreview: (id) => invoke("person_forget_preview", { id }),
  forgetPerson: (id) => invoke("person_forget", { id }),
  customerIdFormat: () => invoke("customer_id_format"),
  saveCustomerIdFormat: (prefix, width) => invoke("customer_id_format_save", { prefix, width }),
  listLists: () => invoke("lists_list"),
  saveList: (id, name, ordered) => invoke("list_save", { id, name, ordered }),
  deleteList: (id) => invoke("list_delete", { id }),
  saveListRule: (id, rule) => invoke("list_rule_save", { id, rule }),
  listMembers: (id, all) => invoke("list_members", { id, all }),
  addToList: (id, who) => invoke("list_add", { id, who }),
  removeFromList: (id, personId) => invoke("list_remove", { id, personId }),
  moveListMember: (id, personId, position) => invoke("list_move", { id, personId, position }),
  listHistory: (id, personId) => invoke("list_history", { id, personId: personId ?? null }),
};

/** The simulators have no background runner: Live says so, and the
 * controls ask for the real backend. */
function browserRoutines(): Pick<
  Api,
  | "publishRoutine"
  | "pauseRoutine"
  | "resumeRoutine"
  | "unpublishRoutine"
  | "routineStatus"
  | "routineHistory"
  | "labelProposals"
  | "decideLabel"
  | "inbox"
  | "reviewReply"
  | "reviewPage"
  | "replyDraft"
  | "saveReplyDraft"
  | "discardReplyDraft"
  | "proposeReply"
  | "approveEmail"
  | "rejectEmail"
  | "sendEmailAgain"
  | "checkSentItems"
  | "editEmail"
  | "rerunRoutine"
  | "runnerStatus"
  | "repairRunner"
  | "routineSettings"
  | "saveRoutineSettings"
  | "captureTest"
  | "saveTest"
  | "listTests"
  | "deleteTest"
  | "runTests"
> {
  const why = "Publishing needs the background runner: run `pnpm dev:ui`, or the desktop app.";
  const runner: RunnerStatus = {
    online: false,
    agent: { state: "unsupported", repairable: false, detail: why },
  };
  const refuse = async (): Promise<never> => {
    throw why;
  };
  return {
    publishRoutine: refuse,
    pauseRoutine: refuse,
    resumeRoutine: refuse,
    unpublishRoutine: refuse,
    rerunRoutine: refuse,
    routineStatus: async (workflowId) => ({
      workflowId,
      unpublishedEdits: false,
      problems: [why],
      draftBindings: [],
      queue: [],
      runner,
      forms: [],
      webhooks: [],
    }),
    routineHistory: async () => [],
    labelProposals: async () => [],
    decideLabel: refuse,
    inbox: async () => ({ failures: [], replies: [], pages: [], emails: [], items: [], total: 0 }),
    reviewReply: refuse,
    reviewPage: refuse,
    replyDraft: refuse,
    saveReplyDraft: refuse,
    discardReplyDraft: refuse,
    proposeReply: refuse,
    approveEmail: refuse,
    rejectEmail: refuse,
    sendEmailAgain: refuse,
    checkSentItems: refuse,
    editEmail: refuse,
    runnerStatus: async () => runner,
    repairRunner: async () => runner,
    routineSettings: async () => {
      const defaults: RoutineSettings = { publishedWebhooks: true, webhookPort: 8788, queueCapacity: 32, localNetwork: false, publicUrl: "" };
      try {
        return { ...defaults, ...JSON.parse(localStorage.getItem(ROUTINE_SETTINGS) ?? "{}") };
      } catch {
        return defaults;
      }
    },
    saveRoutineSettings: async (settings) => localStorage.setItem(ROUTINE_SETTINGS, JSON.stringify(settings)),
    // Saved tests replay runs in the backend's runtime.
    captureTest: async () => {
      throw "Saved tests need the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    saveTest: refuse,
    listTests: async () => [],
    deleteTest: refuse,
    runTests: refuse,
  };
}

const ROUTINE_SETTINGS = "minicoder.dev.routine-settings";

/** Browser dev build: settings in localStorage. Keys are never stored, only
 * whether one was "set", so the simulator can act on missing keys. */
function browserAi(): Pick<Api, "aiSettings" | "saveAiSettings" | "aiProviders" | "setAiKey" | "clearAiKey"> {
  const SETTINGS = "minicoder.dev.ai-settings";
  const KEYS = "minicoder.dev.ai-keys";
  const keys = (): Partial<Record<ProviderKind, boolean>> => {
    try {
      // A fresh dev build pretends OpenRouter is set up, so AI nodes stream.
      return JSON.parse(localStorage.getItem(KEYS) ?? '{"openrouter":true}');
    } catch {
      return {};
    }
  };
  const status = (): ProviderStatus[] =>
    (["openrouter", "anthropic", "openai", "ollama"] as const).map((p) => ({
      provider: p,
      label: PROVIDER_LABELS[p],
      needsKey: p !== "ollama",
      hasKey: p === "ollama" || !!keys()[p],
    }));
  const setFlag = (p: ProviderKind, on: boolean) => localStorage.setItem(KEYS, JSON.stringify({ ...keys(), [p]: on }));
  return {
    aiSettings: async () => {
      try {
        return { ...DEFAULT_AI_SETTINGS, ...JSON.parse(localStorage.getItem(SETTINGS) ?? "{}") };
      } catch {
        return DEFAULT_AI_SETTINGS;
      }
    },
    saveAiSettings: async (s) => localStorage.setItem(SETTINGS, JSON.stringify(s)),
    aiProviders: async () => status(),
    setAiKey: async (p, key) => {
      setFlag(p, key.trim().length > 0);
      return status();
    },
    clearAiKey: async (p) => {
      setFlag(p, false);
      return status();
    },
  };
}

/** Browser dev build: connection metadata in localStorage. Values are never
 * stored, only whether one was "set" — the same contract as the keychain. */
function browserConnections(): Pick<Api, "listConnections" | "createConnection" | "updateConnection" | "deleteConnection"> {
  const KEY = "minicoder.dev.connections";
  const read = (): ConnectionStatus[] => {
    try {
      return JSON.parse(localStorage.getItem(KEY) ?? "[]");
    } catch {
      return [];
    }
  };
  const write = (rows: ConnectionStatus[]) => {
    rows.sort((a, b) => a.name.localeCompare(b.name));
    localStorage.setItem(KEY, JSON.stringify(rows));
    return rows;
  };
  const tidy = <T extends ConnectionDraft>(c: T): T => {
    const name = c.name.trim();
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name))
      throw new Error(`\`${name}\` can't be a connection name: use letters, digits and \`_\`, starting with a letter`);
    const hostAllowlist = c.hostAllowlist.map((h) => h.trim().toLowerCase()).filter(Boolean);
    if (!hostAllowlist.length) throw new Error("list at least one host this connection may be sent to");
    const bad = hostAllowlist.find((h) => !/^(\*\.)?[a-z0-9.-]+$/.test(h));
    if (bad) throw new Error(`\`${bad}\` isn't a host: write \`api.example.com\`, or \`*.example.com\` for its subdomains`);
    if (c.kind === "header" && !/^[A-Za-z0-9_-]+$/.test(c.header?.trim() ?? "")) throw new Error("a header connection needs a valid header name");
    return { ...c, name, hostAllowlist, header: c.kind === "header" ? c.header?.trim() : undefined };
  };
  const taken = (rows: ConnectionStatus[], name: string, id: string) => {
    if (rows.some((r) => r.name === name && r.id !== id)) throw new Error(`there's already a connection named \`${name}\``);
  };
  return {
    listConnections: async () => read(),
    createConnection: async (draft, value) => {
      const c = tidy(draft);
      if (!value) throw new Error("enter the connection's value");
      const rows = read();
      taken(rows, c.name, "");
      return write([...rows, { ...c, id: crypto.randomUUID(), hasValue: true }]);
    },
    updateConnection: async (connection, value) => {
      const c = tidy(connection);
      const rows = read();
      const old = rows.find((r) => r.id === c.id);
      if (!old) throw new Error(`connection \`${c.id}\` not found`);
      taken(rows, c.name, c.id);
      return write(rows.map((r) => (r.id === c.id ? { ...c, hasValue: old.hasValue || !!value } : r)));
    },
    deleteConnection: async (id) => write(read().filter((r) => r.id !== id)),
  };
}

const RUNS_KEPT = 100;

/** Browser dev build: run history in localStorage. */
const history = {
  KEY: "minicoder.dev.runs",
  read(): RunRecord[] {
    try {
      return JSON.parse(localStorage.getItem(this.KEY) ?? "[]");
    } catch {
      return [];
    }
  },
  write(rows: RunRecord[]) {
    try {
      localStorage.setItem(this.KEY, JSON.stringify(rows));
    } catch {
      // Over quota: keep the newer half.
      localStorage.setItem(this.KEY, JSON.stringify(rows.slice(0, Math.ceil(rows.length / 2))));
    }
  },
};

/** Runs in the simulator and records like the desktop app does: saved
 * before `runFinished` lands. */
async function record(
  wf: Workflow,
  input: JsonValue,
  onEvent: (e: RunEvent) => void,
  options?: RunOptions,
  trigger?: RunTrigger,
): Promise<string> {
  const { Recorder, summarize } = await import("./trace");
  const recorder = new Recorder(wf, input, options?.from ?? null, trigger);
  const apply = (e: RunEvent) => {
    recorder.apply(e);
    // Like the runtime's checkpoints: a paused run shows in history.
    if (e.type === "nodeWaiting" || e.type === "nodeResumed") {
      const rec = recorder.checkpoint();
      history.write([rec, ...history.read().filter((r) => r.id !== rec.id)]);
      void import("./simulate-waits").then((w) => w.changed());
    }
    if (e.type === "runFinished") {
      const rec = recorder.finish();
      const rest = history.read().filter((r) => r.id !== rec.id);
      const mine = rest.filter((r) => r.workflowId === rec.workflowId).slice(0, RUNS_KEPT - 1);
      const others = rest.filter((r) => r.workflowId !== rec.workflowId);
      history.write([rec, ...mine, ...others]);
      if (trigger && !trigger.parent) triggers.finished(summarize(rec));
    }
    onEvent(e);
  };
  return (await import("./simulate")).simulateRun(wf, input, apply, options, trigger?.parent?.depth ?? 0);
}

/** Call workflow nodes in the simulator run saved workflows as recorded
 * child runs, like `flow_runtime::SubRuns`. */
async function childRunner(load: (ref: string) => Workflow | undefined) {
  (await import("./simulate")).setChildRunner({
    load,
    run: (wf, input, parent) =>
      new Promise((resolve, reject) => {
        const trigger: RunTrigger = {
          kind: "logic.call_workflow",
          node: parent.nodeId,
          detail: `called by run ${parent.runId.slice(0, 8)}`,
          parent,
        };
        const done = (e: RunEvent) => {
          if (e.type !== "runFinished") return;
          const rec = history.read().find((r) => r.id === e.runId);
          if (rec) resolve(rec);
          else reject(new Error("the sub-workflow's run wasn't saved"));
        };
        record(wf, input, done, undefined, trigger).catch(reject);
      }),
  });
}

/** `pnpm dev:ui:sim` in a plain browser with no server: the catalog snapshot
 * plus localStorage, and runs in the simulators. */
function browserApi(): Api {
  const KEY = "minicoder.dev.workflows";
  type Row = Workflow & { updatedAt: number };
  const read = (): Row[] => {
    try {
      return JSON.parse(localStorage.getItem(KEY) ?? "[]");
    } catch {
      return [];
    }
  };
  const write = (rows: Row[]) => localStorage.setItem(KEY, JSON.stringify(rows));
  const find = (id: string) => {
    const row = read().find((r) => r.id === id);
    if (!row) throw new Error(`workflow \`${id}\` not found`);
    return row;
  };
  void childRunner((ref) => {
    const row = read().find((r) => r.id === ref) ?? read().find((r) => r.name === ref);
    if (!row) return undefined;
    const { updatedAt: _, ...wf } = row;
    return wf;
  });
  const update = (id: string, patch: Partial<Row>) => {
    find(id);
    write(read().map((r) => (r.id === id ? { ...r, ...patch, updatedAt: Date.now() } : r)));
  };
  return {
    chat: async (input) => (await import("./simulate-chat")).simulateChat(input, api),
    nodeCatalog: async () => (await import("./bindings/catalog.json")).default as unknown as NodeDescriptor[],
    listWorkflows: async () =>
      read()
        .sort((a, b) => b.updatedAt - a.updatedAt)
        .map((r) => ({
          id: r.id,
          name: r.name,
          updatedAt: r.updatedAt,
          nodeCount: r.nodes.length,
          triggersEnabled: triggers.isEnabled(r.id),
        })),
    createWorkflow: async (name) => {
      const wf: Workflow = { id: crypto.randomUUID(), name, nodes: [], edges: [] };
      write([...read(), { ...wf, updatedAt: Date.now() }]);
      return wf;
    },
    duplicateWorkflow: async (id) => {
      const { updatedAt: _, ...original } = find(id);
      const catalog = (await import("./bindings/catalog.json")).default;
      const taken = read();
      const base = `${original.name} (copy)`;
      let name = base;
      for (let suffix = 2; taken.some((workflow) => workflow.name === name); suffix++) name = `${base} (${suffix})`;
      const nodes = original.nodes.map((node) => {
        const fields = catalog.find((descriptor) => descriptor.kind === node.kind)?.configSchema.properties;
        const config = node.config;
        if (!config || Array.isArray(config) || typeof config !== "object") return node;
        const secretFields = new Set(Object.entries(fields ?? {}).filter(([, field]) => "x-widget" in field && field["x-widget"] === "secret").map(([key]) => key));
        return { ...node, config: Object.fromEntries(Object.entries(config).filter(([key]) => !secretFields.has(key))) };
      });
      const copy = { ...original, id: crypto.randomUUID(), name, nodes };
      write([...taken, { ...copy, updatedAt: Date.now() }]);
      return copy;
    },
    loadWorkflow: async (id) => {
      const { updatedAt: _, ...wf } = find(id);
      return wf;
    },
    saveWorkflow: async (wf) => {
      update(wf.id, wf);
      triggers.update(wf);
    },
    renameWorkflow: async (id, name) => update(id, { name }),
    deleteWorkflow: async (id) => {
      find(id);
      await triggers.disable(id);
      write(read().filter((r) => r.id !== id));
      history.write(history.read().filter((r) => r.workflowId !== id));
    },
    reviewBundleTests: async () => {
      throw "Export needs the server or the desktop app: run `pnpm dev:ui`.";
    },
    saveReviewedBundle: async () => {
      throw "Export needs the server or the desktop app: run `pnpm dev:ui`.";
    },
    // Bundles are built by flow-app in Rust; the simulators have no copy.
    exportWorkflow: async () => {
      throw "Export needs the server or the desktop app: run `pnpm dev:ui`.";
    },
    importWorkflow: async () => {
      throw "Import needs the server or the desktop app: run `pnpm dev:ui`.";
    },
    listTemplates: async () => [],
    useTemplate: async () => {
      throw "Templates need the server or the desktop app: run `pnpm dev:ui`.";
    },
    runWorkflow: (wf, input, onEvent, options) => record(wf, input, onEvent, options),
    cancelRun: async (runId) => (await import("./simulate")).cancelSimulatedRun(runId),
    listRuns: async (workflowId) => {
      const { summarize } = await import("./trace");
      return history
        .read()
        .filter((r) => r.workflowId === workflowId)
        .sort((a, b) => b.startedAt - a.startedAt)
        .map(summarize);
    },
    loadRun: async (id) => {
      const rec = history.read().find((r) => r.id === id);
      if (!rec) throw new Error(`run \`${id}\` not found`);
      return rec;
    },
    deleteRun: async (id) => history.write(history.read().filter((r) => r.id !== id)),
    ...browserAi(),
    ...browserConnections(),
    outlookSetup: async () => ({
      clientId: "",
      fromEnv: false,
      scopes: "offline_access User.Read Mail.ReadBasic",
      textScopes: "offline_access User.Read Mail.ReadBasic Mail.Read",
      sendScope: "Mail.Send",
    }),
    outlookConnect: async () => {
      throw "Connecting Outlook needs the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    outlookConnectWait: async () => [],
    outlookConnectCancel: async () => {},
    outlookFolders: async () => {
      throw "Outlook folders need the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    gmailSetup: async () => ({
      clientId: "",
      hasClientSecret: false,
      fromEnv: false,
      scopes: "https://www.googleapis.com/auth/gmail.metadata",
      textScopes: "https://www.googleapis.com/auth/gmail.readonly",
    }),
    gmailConnect: async () => {
      throw "Connecting Gmail needs the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    gmailLabels: async () => {
      throw "Gmail labels need the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    notionConnect: async () => {
      throw "Connecting Notion needs the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    notionDataSources: async () => {
      throw "Notion databases need the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    notionResolveWriteTarget: async () => { throw new Error("Connect to the real backend to resolve a Notion target"); },
    notionProperties: async () => {
      throw "Notion properties need the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    listMcpServers: async () => (await import("./simulate-mcp")).browserMcp.list(),
    saveMcpServer: async (server, previous) => (await import("./simulate-mcp")).browserMcp.save(server, previous),
    deleteMcpServer: async (name) => (await import("./simulate-mcp")).browserMcp.remove(name),
    mcpTools: async (name) => (await import("./simulate-mcp")).browserMcp.tools(name),
    // Plugins run on wasmtime, which the simulators can't stand in for.
    listPlugins: async () => [],
    installPlugin: async () => {
      throw new Error("plugins need the real backend: run pnpm dev:ui, or the desktop app");
    },
    removePlugin: async () => [],
    ...browserCopilot(),
    enableTriggers: (id) => triggers.enable(id),
    disableTriggers: (id) => triggers.disable(id),
    triggerStatuses: () => triggers.statuses(),
    triggerPreview: (id, kind, config) => triggers.preview(id, kind, (config ?? {}) as Record<string, JsonValue>),
    triggerSettings: () => triggers.settings(),
    saveTriggerSettings: (s) => triggers.saveSettings(s),
    onTriggers: async (on) => triggers.listen(on),
    listWaits: async () => (await import("./simulate-waits")).list(),
    answerWait: async (runId, key, reply) => (await import("./simulate-waits")).answer(runId, key, reply),
    onRunsChanged: async (on) => (await import("./simulate-waits")).onChange(on),
    ...browserRoutines(),
    ...browserMiniApps(),
  };
}

/** Browser dev build: mini apps in localStorage (`minicoder.dev.miniApps`),
 * events in `minicoder.dev.events`. */
function browserMiniApps(): Pick<
  Api,
  | "listMiniApps"
  | "getMiniApp"
  | "saveMiniApp"
  | "miniAppDeleteState"
  | "deleteMiniApp"
  | "submitMiniApp"
  | "miniAppRecords"
  | "exportMiniAppRecords"
  | "deleteMiniAppRecord"
  | "publishMiniApp"
  | "miniAppShare"
  | "testMiniAppLink"
  | "testFormLink"
  | "exportMiniAppQr"
  | "miniAppSummary"
  | "importMiniAppRecords"
  | "exportMiniAppOverview"
  | "listMiniAppTemplates"
  | "saveMiniAppTemplate"
  | "renameMiniAppTemplate"
  | "deleteMiniAppTemplate"
  | "eventApps"
  | "listEvents"
  | "saveEvent"
  | "setEventClosed"
  | "deleteEvent"
  | "eventWaitlist"
  | "promoteFromWaitlist"
  | "listPeople"
  | "getPerson"
  | "forgetPreview"
  | "forgetPerson"
  | "customerIdFormat"
  | "saveCustomerIdFormat"
  | "listLists"
  | "saveList"
  | "deleteList"
  | "saveListRule"
  | "listMembers"
  | "addToList"
  | "removeFromList"
  | "moveListMember"
  | "listHistory"
> {
  const sim = () => import("./simulate-mini-apps");
  const events = () => import("./simulate-events");
  const templates = () => import("./simulate-mini-app-templates");
  return {
    listMiniApps: async () => (await sim()).list(),
    getMiniApp: async (id) => (await sim()).get(id),
    saveMiniApp: async (app) => (await sim()).save(app),
    miniAppDeleteState: async (id) => (await sim()).deleteState(id),
    deleteMiniApp: async (id, confirmed) => (await sim()).remove(id, confirmed),
    submitMiniApp: async (id, values) => (await sim()).submit(id, values),
    miniAppRecords: async (id, query) => (await sim()).records(id, query),
    exportMiniAppRecords: async (id, name, query) => {
      const file = `${fileStem(name)}.csv`;
      download(file, await (await sim()).csv(id, query), "text/csv");
      return file;
    },
    deleteMiniAppRecord: async (id) => (await sim()).removeRecord(id),
    publishMiniApp: async (id, published) => (await sim()).setPublished(id, published),
    miniAppShare: async (id) => {
      const app = await (await sim()).get(id);
      let settings: Partial<RoutineSettings> = {};
      try {
        settings = JSON.parse(localStorage.getItem(ROUTINE_SETTINGS) ?? "{}");
      } catch {
        // defaults
      }
      return (await sim()).share(app, settings);
    },
    testMiniAppLink: async () => {
      throw "Test link needs the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    testFormLink: async () => {
      throw "Test link needs the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    exportMiniAppQr: async (name, png) => {
      const file = `${fileStem(name)} QR code.png`;
      downloadBlob(file, new Blob([png as BlobPart], { type: "image/png" }));
      return file;
    },
    miniAppSummary: async (id, query) => (await sim()).summary(id, query),
    importMiniAppRecords: async (id, records) => (await sim()).importRecords(id, records),
    exportMiniAppOverview: async (name, csv) => {
      const file = `${fileStem(name)} overview.csv`;
      download(file, csv, "text/csv");
      return file;
    },
    listMiniAppTemplates: async () => (await templates()).list(),
    saveMiniAppTemplate: async (name, fields, settings) => (await templates()).save(name, fields, settings),
    renameMiniAppTemplate: async (id, name) => (await templates()).rename(id, name),
    deleteMiniAppTemplate: async (id) => (await templates()).remove(id),
    eventApps: async (id) => (await sim()).eventApps(id),
    listEvents: async () => (await events()).list(),
    saveEvent: async (event) => (await events()).save(event),
    setEventClosed: async (id, closed) => (await events()).setClosed(id, closed),
    deleteEvent: async (id) => (await events()).remove(id, (await sim()).linkedApp),
    eventWaitlist: async (id) => (await sim()).eventWaitlist(id),
    promoteFromWaitlist: async (id, personId) => (await sim()).promoteFromWaitlist(id, personId),
    listPeople: async (search) => (await sim()).listPeople(search),
    getPerson: async (id) => (await sim()).getPerson(id),
    forgetPreview: async (id) => (await sim()).forgetPreview(id),
    forgetPerson: async (id) => (await sim()).forgetPerson(id),
    customerIdFormat: async () => (await import("./simulate-people")).format(),
    saveCustomerIdFormat: async (prefix, width) => (await import("./simulate-people")).saveFormat(prefix, width),
    listLists: async () => (await import("./simulate-lists")).all(),
    saveList: async (id, name, ordered) => (await import("./simulate-lists")).save(id, name, ordered),
    deleteList: async (id) => (await import("./simulate-lists")).remove(id),
    saveListRule: async () => {
      throw "Rule lists need the real backend: run `pnpm dev:ui`, or the desktop app.";
    },
    listMembers: async (id, all) => (await import("./simulate-lists")).members(id, all),
    addToList: async (id, who) => (await import("./simulate-lists")).add(id, who),
    removeFromList: async (id, personId) => (await import("./simulate-lists")).leave(id, personId),
    moveListMember: async (id, personId, position) => (await import("./simulate-lists")).move(id, personId, position),
    listHistory: async (id, personId) => (await import("./simulate-lists")).history(id, personId),
  };
}

/** Browser dev build: canned copilot replies (no keys, no network). */
function browserCopilot(): Pick<
  Api,
  | "copilotValidate"
  | "copilotDescribe"
  | "copilotEdit"
  | "copilotFix"
  | "copilotCancel"
  | "copilotSuggest"
  | "copilotExplain"
  | "copilotTestInputs"
> {
  const sim = () => import("./simulate-copilot");
  return {
    copilotValidate: async (wf) => (await sim()).validate(wf),
    copilotDescribe: async (prompt, onProgress, request) => (await sim()).describe(prompt, onProgress, request),
    copilotEdit: async (wf, prompt, onProgress, request) => (await sim()).edit(wf, prompt, onProgress, request),
    copilotFix: async (wf, onProgress, request) => (await sim()).fix(wf, onProgress, request),
    copilotCancel: async (request) => (await sim()).cancel(request),
    copilotSuggest: async (wf, nodeId) => (await sim()).suggest(wf, nodeId),
    copilotExplain: async (wf, nodeId) => (await sim()).explain(wf, nodeId),
    copilotTestInputs: async (wf) => (await sim()).testInputs(wf),
  };
}

// The browser dev build's stand-in trigger hub (simulator only).
let triggers: TriggerHubSim;
export const api: Api =
  transport === "tauri"
    ? tauriApi
    : transport === "server"
      ? httpApi(import.meta.env.VITE_MINICODER_SERVER || "/api")
      : browserApi();
if (transport === "simulator") {
  triggers = createTriggerHub({
    loadWorkflow: (id) => api.loadWorkflow(id),
    runWorkflow: (wf, input, trigger) =>
      record(wf, input, () => {}, { reuse: {}, trigger: trigger.node }, trigger),
  });
  if (import.meta.env.DEV) Object.assign(window, { mcTriggers: triggers });
}
