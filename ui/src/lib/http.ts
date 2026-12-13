// The Api over HTTP, for a UI that isn't inside Tauri but has a real
// backend: `minicoder-cli serve --http` (flow-server). Each command is
// `POST <base>/<command>` with the same arguments the Tauri command takes;
// a failure rejects with the same value Tauri would reject with (a message
// string, or a CopilotError object). Streams are SSE: a run's events from
// `<base>/runs/<id>/events`, the desktop app's window events from
// `<base>/events`, and the copilot's progress from its command's reply.
// See docs/PHASE-7-SERVER.md.
import type { Api } from "./ipc";
import { download, downloadBlob, fileStem, pickText } from "./files";
import type {
  SignIn,
  Bundle,
  Draft,
  ImportReport,
  OpenWait,
  Progress,
  Proposal,
  RunEvent,
  RunSummary,
  WorkflowTriggers,
} from "./types";

/** A token for a server started with `--token`: from `?token=` on the
 * page's URL, kept for the tab. The dev server's proxy adds its own. */
function pageToken(): string | null {
  try {
    const fromUrl = new URLSearchParams(location.search).get("token");
    if (fromUrl) sessionStorage.setItem("minicoder.server-token", fromUrl);
    return fromUrl ?? sessionStorage.getItem("minicoder.server-token");
  } catch {
    return null;
  }
}

/** Reads an SSE response, calling `on` per event with its name, data and
 * id. Resolves when the stream ends. */
async function readSse(
  response: Response,
  on: (name: string, data: unknown, id: string | null) => void,
): Promise<void> {
  if (!response.body) return;
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buf = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return;
    buf += value.replace(/\r/g, "");
    let end: number;
    while ((end = buf.indexOf("\n\n")) >= 0) {
      const block = buf.slice(0, end);
      buf = buf.slice(end + 2);
      let name = "message";
      let id: string | null = null;
      const data: string[] = [];
      for (const line of block.split("\n")) {
        if (line.startsWith("event:")) name = line.slice(6).trim();
        else if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /, ""));
        else if (line.startsWith("id:")) id = line.slice(3).trim();
      }
      if (!data.length) continue;
      on(name, JSON.parse(data.join("\n")), id);
    }
  }
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export function httpApi(base: string): Api {
  const token = pageToken();
  const headers = (extra: Record<string, string> = {}) =>
    token ? { ...extra, Authorization: `Bearer ${token}` } : extra;

  async function post(command: string, args: object = {}): Promise<Response> {
    let response: Response;
    try {
      response = await fetch(`${base}/${command}`, {
        method: "POST",
        headers: headers({ "Content-Type": "application/json" }),
        body: JSON.stringify(args),
      });
    } catch {
      throw `Can't reach the Minicoder server at ${base}. Is \`minicoder-cli serve --http\` running?`;
    }
    if (!response.ok) {
      const text = await response.text();
      let error: unknown = text;
      try {
        error = JSON.parse(text);
      } catch {
        // Not JSON (a proxy error page): reject with the text.
      }
      throw error;
    }
    return response;
  }

  const call = async <T,>(command: string, args: object = {}): Promise<T> =>
    (await (await post(command, args)).json()) as T;

  /** A copilot command that reports progress: SSE, then a result. */
  async function streamed<T>(command: string, args: object, onProgress: (p: Progress) => void): Promise<T> {
    const response = await post(command, args);
    type Outcome = { ok: true; value: T } | { ok: false; error: unknown };
    const outcome: { last: Outcome | null } = { last: null };
    await readSse(response, (name, data) => {
      if (name === "progress") onProgress(data as Progress);
      else if (name === "result") outcome.last = { ok: true, value: data as T };
      else if (name === "error") outcome.last = { ok: false, error: data };
    });
    const r = outcome.last;
    if (!r) throw "The server stopped before the copilot finished.";
    if (!r.ok) throw r.error;
    return r.value;
  }

  /** Follows a run's events until `runFinished`, picking up where it left
   * off if the connection drops. */
  async function follow(runId: string, onEvent: (e: RunEvent) => void) {
    let last: string | null = null;
    let finished = false;
    for (let attempt = 0; !finished && attempt < 20; attempt++) {
      try {
        const response = await fetch(`${base}/runs/${encodeURIComponent(runId)}/events`, {
          headers: headers(last === null ? {} : { "Last-Event-ID": last }),
        });
        if (response.status === 404) return;
        await readSse(response, (_, data, id) => {
          if (id !== null) last = id;
          const event = data as RunEvent;
          if (event.type === "runFinished") finished = true;
          onEvent(event);
        });
      } catch {
        // Dropped: try again below.
      }
      if (!finished) await sleep(Math.min(250 * 2 ** attempt, 3000));
    }
  }

  // One shared stream of the desktop app's window events.
  type Listener = (name: string, payload: unknown) => void;
  const listeners = new Set<Listener>();
  let open = false;
  async function appEvents() {
    if (open) return;
    open = true;
    for (let attempt = 0; listeners.size; attempt++) {
      try {
        const response = await fetch(`${base}/events`, { headers: headers() });
        if (response.ok) {
          attempt = 0;
          // Missed events while away: tell everyone to look again.
          listeners.forEach((l) => l("reconnected", null));
          await readSse(response, (name, data) => listeners.forEach((l) => l(name, data)));
        }
      } catch {
        // The server went away; try again.
      }
      await sleep(Math.min(500 * 2 ** attempt, 5000));
    }
    open = false;
  }
  const listen = (l: Listener) => {
    listeners.add(l);
    void appEvents();
    return () => {
      listeners.delete(l);
    };
  };

  return {
    nodeCatalog: () => call("node_catalog"),
    listWorkflows: () => call("workflow_list"),
    createWorkflow: (name) => call("workflow_create", { name }),
    duplicateWorkflow: (id) => call("workflow_duplicate", { id }),
    loadWorkflow: (id) => call("workflow_load", { id }),
    saveWorkflow: (workflow) => call("workflow_save", { workflow }),
    renameWorkflow: (id, name) => call("workflow_rename", { id, name }),
    deleteWorkflow: (id) => call("workflow_delete", { id }),
    exportWorkflow: async (id, name) => {
      const bundle = await call<Bundle>("bundle_export", { id, description: null });
      const file = `${fileStem(name)}.minicoder`;
      download(file, JSON.stringify(bundle, null, 2) + "\n");
      return file;
    },
    reviewBundleTests: (id) => call("bundle_export", { id, description: null, includeTests: true }),
    saveReviewedBundle: async (bundle) => {
      const file = `${fileStem(bundle.name)}.minicoder`;
      download(file, JSON.stringify(bundle, null, 2) + "\n");
      return file;
    },
    importWorkflow: async () => {
      const text = await pickText(".minicoder,.json,application/json");
      if (text === null) return null;
      let bundle: unknown;
      try {
        bundle = JSON.parse(text);
      } catch {
        throw "This isn't a Minicoder bundle (not JSON).";
      }
      return call<ImportReport>("bundle_import", { bundle });
    },
    listTemplates: () => call("template_list"),
    useTemplate: (id) => call("template_use", { id }),
    runWorkflow: async (workflow, input, onEvent, options) => {
      const runId = await call<string>("run_workflow", { workflow, input, options: options ?? null });
      void follow(runId, onEvent);
      return runId;
    },
    cancelRun: (runId) => call("cancel_run", { runId }),
    listRuns: (workflowId) => call("run_list", { workflowId }),
    loadRun: (id) => call("run_load", { id }),
    deleteRun: (id) => call("run_delete", { id }),
    aiSettings: () => call("ai_settings"),
    saveAiSettings: (settings) => call("ai_save_settings", { settings }),
    aiProviders: () => call("ai_providers"),
    setAiKey: (provider, key) => call("ai_set_key", { provider, key }),
    clearAiKey: (provider) => call("ai_clear_key", { provider }),
    listConnections: () => call("connection_list"),
    createConnection: (draft, value) =>
      call("connection_create", {
        name: draft.name,
        kind: draft.kind,
        header: draft.header ?? null,
        hostAllowlist: draft.hostAllowlist,
        value,
      }),
    updateConnection: (connection, value) => call("connection_update", { connection, value }),
    deleteConnection: (id) => call("connection_delete", { id }),
    listMcpServers: () => call("mcp_list"),
    saveMcpServer: (server, previous) => call("mcp_save", { server, previous }),
    deleteMcpServer: (name) => call("mcp_delete", { name }),
    mcpTools: (name) => call("mcp_tools", { name }),
    listPlugins: () => call("plugin_list"),
    installPlugin: (data) => call("plugin_install", { data }),
    removePlugin: (id) => call("plugin_remove", { id }),
    chat: (input) => call("chat", { input }),
    copilotValidate: (workflow) => call("copilot_validate", { workflow }),
    copilotDescribe: (prompt, onProgress, request) => streamed<Draft>("copilot_describe", { prompt, request }, onProgress),
    copilotEdit: (workflow, prompt, onProgress, request) =>
      streamed<Proposal>("copilot_edit", { workflow, prompt, request }, onProgress),
    copilotFix: (workflow, onProgress, request) => streamed<Proposal>("copilot_fix", { workflow, request }, onProgress),
    copilotCancel: (request) => call<boolean>("copilot_cancel", { request }),
    copilotSuggest: (workflow, nodeId) => call("copilot_suggest", { workflow, nodeId }),
    copilotExplain: (workflow, nodeId) => call("copilot_explain", { workflow, nodeId }),
    copilotTestInputs: (workflow) => call("copilot_test_inputs", { workflow }),
    enableTriggers: (workflowId) => call("triggers_enable", { workflowId }),
    disableTriggers: (workflowId) => call("triggers_disable", { workflowId }),
    triggerStatuses: () => call("triggers_status"),
    triggerPreview: (workflowId, kind, config) => call("trigger_preview", { workflowId, kind, config }),
    triggerSettings: () => call("trigger_settings"),
    saveTriggerSettings: (settings) => call("trigger_save_settings", { settings }),
    listWaits: () => call<OpenWait[]>("waits_list"),
    answerWait: (runId, key, reply) =>
      call("run_answer", { runId, key, choice: reply.choice ?? null, comment: reply.comment ?? null, data: reply.data ?? null }),
    onRunsChanged: async (on) =>
      listen((name) => {
        if (name === "run-saved" || name === "waits-changed" || name === "reconnected") on();
      }),
    onTriggers: async (on) =>
      listen((name, payload) => {
        if (name === "trigger-status") on.status(payload as WorkflowTriggers);
        else if (name === "trigger-run") on.run(payload as RunSummary);
      }),
    publishRoutine: (workflowId) => call("routine_publish", { workflowId }),
    pauseRoutine: (workflowId) => call("routine_pause", { workflowId }),
    resumeRoutine: (workflowId) => call("routine_resume", { workflowId }),
    unpublishRoutine: (workflowId) => call("routine_unpublish", { workflowId }),
    routineStatus: (workflowId) => call("routine_status", { workflowId }),
    routineHistory: (workflowId) => call("routine_history", { workflowId }),
    labelProposals: (workflowId) => call("label_proposals", { workflowId }),
    decideLabel: (id, approve) => call("label_decide", { id, approve }),
    inbox: (after, limit) => call("inbox", { after: after ?? null, limit: limit ?? null }),
    reviewReply: (id, messageId) => call("reply_review", { id, messageId }),
    reviewPage: (id, raisedAt) => call("page_review", { id, raisedAt }),
    replyDraft: (id) => call("reply_draft", { id }),
    saveReplyDraft: (id, messageId, body) => call("reply_draft_save", { id, messageId, body }),
    discardReplyDraft: (id) => call("reply_draft_discard", { id }),
    proposeReply: (id) => call("reply_propose", { id }),
    approveEmail: (id, approval) => call("email_approve", { id, approval }),
    rejectEmail: (id) => call("email_reject", { id }),
    sendEmailAgain: (id, attempts) => call("email_send_again", { id, attempts }),
    checkSentItems: (id) => call("email_check_sent", { id }),
    editEmail: (id, subject, body) => call("email_edit", { id, subject, body }),
    rerunRoutine: (runId) => call("routine_rerun", { runId }),
    runnerStatus: () => call("runner_status"),
    repairRunner: () => call("runner_repair"),
    routineSettings: () => call("routine_settings"),
    saveRoutineSettings: (settings) => call("routine_save_settings", { settings }),
    captureTest: (runId) => call("test_capture", { runId }),
    saveTest: (testCase) => call("test_save", { case: testCase }),
    listTests: (workflowId) => call("test_list", { workflowId }),
    deleteTest: (testId) => call("test_delete", { testId }),
    outlookSetup: () => call("outlook_setup"),
    outlookConnect: async (clientId, reconnect, readText, sendMail = false) => {
      const signIn = await call<SignIn>("outlook_connect", { clientId, reconnect, readText, sendMail });
      // The server runs on this machine: sign in in a new tab here.
      window.open(signIn.url, "_blank", "noopener");
      return signIn;
    },
    outlookConnectWait: (id) => call("outlook_connect_wait", { id }),
    outlookConnectCancel: (id) => call("outlook_connect_cancel", { id }),
    outlookFolders: (connection) => call("outlook_folders", { connection }),
    gmailSetup: () => call("gmail_setup"),
    gmailConnect: async (clientId, clientSecret, reconnect, readText) => {
      const signIn = await call<SignIn>("gmail_connect", { clientId, clientSecret, reconnect, readText });
      window.open(signIn.url, "_blank", "noopener");
      return signIn;
    },
    gmailLabels: (connection) => call("gmail_labels", { connection }),
    notionConnect: (token, reconnect, approvedWrites) => call("notion_connect", { token, reconnect, approvedWrites }),
    notionDataSources: (connection) => call("notion_data_sources", { connection }),
    notionResolveWriteTarget: (connection, input, allowDatabase) => call("notion_resolve_write_target", { connection, input, allowDatabase }),
    notionProperties: (connection, dataSource) => call("notion_properties", { connection, dataSource }),
    runTests: (workflowId, testIds) => call("test_run", { workflowId, testIds: testIds ?? null }),
    listMiniApps: () => call("mini_app_list"),
    getMiniApp: (id) => call("mini_app_get", { id }),
    saveMiniApp: (app) => call("mini_app_save", { app }),
    miniAppDeleteState: (id) => call("mini_app_delete_state", { id }),
    deleteMiniApp: (id, confirmed) => call("mini_app_delete", { id, confirmed }),
    submitMiniApp: (id, values) => call("mini_app_submit", { id, values }),
    miniAppRecords: (id, query) => call("mini_app_records", { id, query }),
    exportMiniAppRecords: async (id, name, query) => {
      const file = `${fileStem(name)}.csv`;
      download(file, await call<string>("mini_app_records_csv", { id, query }), "text/csv");
      return file;
    },
    deleteMiniAppRecord: (id) => call("mini_app_record_delete", { id }),
    publishMiniApp: (id, published) => call("mini_app_publish", { id, published }),
    miniAppShare: (id) => call("mini_app_share", { id }),
    testMiniAppLink: (id, eventId) => call("mini_app_test_link", { id, eventId }),
    testFormLink: (workflowId, url) => call("routine_test_form_link", { workflowId, url }),
    exportMiniAppQr: async (name, png) => {
      const file = `${fileStem(name)} QR code.png`;
      downloadBlob(file, new Blob([png as BlobPart], { type: "image/png" }));
      return file;
    },
    miniAppSummary: (id, query) => call("mini_app_summary", { id, query }),
    importMiniAppRecords: (id, records) => call("mini_app_import", { id, records }),
    exportMiniAppOverview: async (name, csv) => {
      const file = `${fileStem(name)} overview.csv`;
      download(file, csv, "text/csv");
      return file;
    },
    listMiniAppTemplates: () => call("mini_app_template_list"),
    saveMiniAppTemplate: (name, fields, settings) => call("mini_app_template_save", { name, fields, settings }),
    renameMiniAppTemplate: (id, name) => call("mini_app_template_rename", { id, name }),
    deleteMiniAppTemplate: (id) => call("mini_app_template_delete", { id }),
    eventApps: (id) => call("event_apps", { id }),
    listEvents: () => call("event_list"),
    saveEvent: (event) => call("event_save", { event }),
    setEventClosed: (id, closed) => call("event_set_closed", { id, closed }),
    deleteEvent: (id) => call("event_delete", { id }),
    eventWaitlist: (id) => call("event_waitlist", { id }),
    promoteFromWaitlist: (id, personId) => call("event_promote", { id, personId }),
    listPeople: (search) => call("people_list", { search: search ?? null }),
    getPerson: (id) => call("person_get", { id }),
    forgetPreview: (id) => call("person_forget_preview", { id }),
    forgetPerson: (id) => call("person_forget", { id }),
    customerIdFormat: () => call("customer_id_format"),
    saveCustomerIdFormat: (prefix, width) => call("customer_id_format_save", { prefix, width }),
    listLists: () => call("lists_list"),
    saveList: (id, name, ordered) => call("list_save", { id, name, ordered }),
    deleteList: (id) => call("list_delete", { id }),
    saveListRule: (id, rule) => call("list_rule_save", { id, rule }),
    listMembers: (id, all) => call("list_members", { id, all }),
    addToList: (id, who) => call("list_add", { id, who }),
    removeFromList: (id, personId) => call("list_remove", { id, personId }),
    moveListMember: (id, personId, position) => call("list_move", { id, personId, position }),
    listHistory: (id, personId) => call("list_history", { id, personId: personId ?? null }),
  };
}
