// Shared types are generated from Rust by ts-rs (`cargo test` refreshes
// ./bindings). Only UI-side helpers live here.
import type { NodeCategory } from "./bindings/NodeCategory";
import type { PortType } from "./bindings/PortType";

export type { AiSettings } from "./bindings/AiSettings";
export type { Connection } from "./bindings/Connection";
export type { ConnectionKind } from "./bindings/ConnectionKind";
export type { ConnectionStatus } from "./bindings/ConnectionStatus";
export type { OutlookSetup } from "./bindings/OutlookSetup";
export type { GmailSetup } from "./bindings/GmailSetup";
export type { SignIn } from "./bindings/SignIn";
export type { MiniApp } from "./bindings/MiniApp";
export type { AppShare } from "./bindings/AppShare";
export type { LinkTest } from "./bindings/LinkTest";
export type { MiniAppDraft } from "./bindings/MiniAppDraft";
export type { MiniAppDeleteResult } from "./bindings/MiniAppDeleteResult";
export type { MiniAppDeleteState } from "./bindings/MiniAppDeleteState";
export type { MiniAppRecord } from "./bindings/MiniAppRecord";
export type { MiniAppSettings } from "./bindings/MiniAppSettings";
export type { MiniAppSummary } from "./bindings/MiniAppSummary";
export type { MiniAppTemplate } from "./bindings/MiniAppTemplate";
export type { TemplateList } from "./bindings/TemplateList";
export type { ConfirmationStyle } from "./bindings/ConfirmationStyle";
export type { RecordColumn } from "./bindings/RecordColumn";
export type { RecordPage } from "./bindings/RecordPage";
export type { RecordQuery } from "./bindings/RecordQuery";
export type { RecordSource } from "./bindings/RecordSource";
export type { Submitted } from "./bindings/Submitted";
export type { Event } from "./bindings/Event";
export type { CustomerIdFormat } from "./bindings/CustomerIdFormat";
export type { ForgetCounts } from "./bindings/ForgetCounts";
export type { MatchBy } from "./bindings/MatchBy";
export type { PeopleSettings } from "./bindings/PeopleSettings";
export type { Person } from "./bindings/Person";
export type { PersonDetail } from "./bindings/PersonDetail";
export type { PersonRecord } from "./bindings/PersonRecord";
export type { PeopleList } from "./bindings/PeopleList";
export type { ListMember } from "./bindings/ListMember";
export type { ListChange } from "./bindings/ListChange";
export type { MemberChange } from "./bindings/MemberChange";
export type { MemberResult } from "./bindings/MemberResult";
export type { MemberSource } from "./bindings/MemberSource";
export type { MemberState } from "./bindings/MemberState";
export type { Who } from "./bindings/Who";
export type { ListRule } from "./bindings/ListRule";
export type { EventDraft } from "./bindings/EventDraft";
export type { EventLink } from "./bindings/EventLink";
export type { EventMode } from "./bindings/EventMode";
export type { FullReason } from "./bindings/FullReason";
export type { RecordStatus } from "./bindings/RecordStatus";
export type { WhenFull } from "./bindings/WhenFull";
export type { MiniAppOverview } from "./bindings/MiniAppOverview";
export type { SummaryQuery } from "./bindings/SummaryQuery";
export type { SummaryTotals } from "./bindings/SummaryTotals";
export type { SummaryBucket } from "./bindings/SummaryBucket";
export type { Breakdown } from "./bindings/Breakdown";
export type { AnswerCount } from "./bindings/AnswerCount";
export type { GroupRow } from "./bindings/GroupRow";
export type { EventSeats } from "./bindings/EventSeats";
export type { EventAppCount } from "./bindings/EventAppCount";
export type { Counted } from "./bindings/Counted";
export type { ChartUnit } from "./bindings/ChartUnit";
export type { ImportRow } from "./bindings/ImportRow";
export type { RecordImport } from "./bindings/RecordImport";

/** A mail folder, as the folder picker lists it. */
export interface MailFolder {
  id: string;
  name: string;
  /** Parent names and this one, e.g. `Inbox / Customer Support`. */
  path: string;
  total: number;
  unread: number;
}

/** A Notion data source the integration can reach, for the picker. */
export interface NotionDataSource {
  id: string;
  name: string;
  /** The database it belongs to, if Notion said. */
  database: string;
  url?: string | null;
}

/** The data sources a Notion connection reaches, and its workspace. */
export interface NotionDataSources {
  workspace: string;
  workspaceName: string;
  dataSources: NotionDataSource[];
}

/** A status, select or date property of a Notion data source, for the
 * **Flag when…** rules editor; a status's or select's options. */
export interface NotionProperty {
  id: string;
  name: string;
  type: "status" | "select" | "date";
  options: string[];
}

/** A signed-in mailbox's folders. */
export interface MailFolders {
  account: string;
  folders: MailFolder[];
}
export type { Edge as WireEdge } from "./bindings/Edge";
export type { JsonValue } from "./bindings/serde_json/JsonValue";
export type { McpServer } from "./bindings/McpServer";
export type { McpServerStatus } from "./bindings/McpServerStatus";
export type { McpToolInfo } from "./bindings/McpToolInfo";
export type { McpTransport } from "./bindings/McpTransport";
export type { Node as WireNode } from "./bindings/Node";
export type { NodeCategory } from "./bindings/NodeCategory";
export type { NodeDescriptor } from "./bindings/NodeDescriptor";
export type { NodeStatus } from "./bindings/NodeStatus";
export type { NodeTrace } from "./bindings/NodeTrace";
export type { Origin } from "./bindings/Origin";
export type { RunOptions } from "./bindings/RunOptions";
export type { RunRecord } from "./bindings/RunRecord";
export type { RunSummary } from "./bindings/RunSummary";
export type { TokenUsage } from "./bindings/TokenUsage";
export type { RunEvent } from "./bindings/RunEvent";
export type { RunStatus } from "./bindings/RunStatus";
export type { PortSpec } from "./bindings/PortSpec";
export type { PortType } from "./bindings/PortType";
export type { ProviderKind } from "./bindings/ProviderKind";
export type { ProviderStatus } from "./bindings/ProviderStatus";
export type { Workflow } from "./bindings/Workflow";
export type { WorkflowSummary } from "./bindings/WorkflowSummary";
export type { ChangeItem } from "./bindings/ChangeItem";
export type { ChangeKind } from "./bindings/ChangeKind";
export type { CopilotError } from "./bindings/CopilotError";
export type { Draft } from "./bindings/Draft";
export type { InputSet } from "./bindings/InputSet";
export type { Issue } from "./bindings/Issue";
export type { NodeChange } from "./bindings/NodeChange";
export type { Progress } from "./bindings/Progress";
export type { Proposal } from "./bindings/Proposal";
export type { Suggestion } from "./bindings/Suggestion";
export type { Frame as WireFrame } from "./bindings/Frame";
export type { RunTrigger } from "./bindings/RunTrigger";
export type { RunParent } from "./bindings/RunParent";
export type { TriggerPreview } from "./bindings/TriggerPreview";
export type { TriggerSettings } from "./bindings/TriggerSettings";
export type { TriggerState } from "./bindings/TriggerState";
export type { TriggerStatus } from "./bindings/TriggerStatus";
export type { WorkflowTriggers } from "./bindings/WorkflowTriggers";
export type { Answer } from "./bindings/Answer";
export type { OpenWait } from "./bindings/OpenWait";

/** How a wait is answered from the app: an approval's `choice` (and
 * `comment`), or a Wait for answers node's answers in `data`, keyed by
 * field. */
export interface WaitReply {
  choice?: string;
  comment?: string;
  data?: import("./bindings/serde_json/JsonValue").JsonValue;
}
export type { PluginInfo } from "./bindings/PluginInfo";
export type { Wait } from "./bindings/Wait";
export type { WaitKind } from "./bindings/WaitKind";
export type { Bundle } from "./bindings/Bundle";
export type { ImportReport } from "./bindings/ImportReport";
export type { NeededConnection } from "./bindings/NeededConnection";
export type { NeededMcpServer } from "./bindings/NeededMcpServer";
export type { Template } from "./bindings/Template";
export type { AgentState } from "./bindings/AgentState";
export type { AgentStatus } from "./bindings/AgentStatus";
export type { QueueItem } from "./bindings/QueueItem";
export type { RevisionInfo } from "./bindings/RevisionInfo";
export type { RoutineRun } from "./bindings/RoutineRun";
export type { LabelProposal } from "./bindings/LabelProposal";
export type { InboxLabel } from "./bindings/InboxLabel";
export type { InboxPage } from "./bindings/InboxPage";
export type { FailureGroup } from "./bindings/FailureGroup";
export type { ReplyItem } from "./bindings/ReplyItem";
export type { Reviewed } from "./bindings/Reviewed";
export type { PageItem } from "./bindings/PageItem";
export type { PageRaise } from "./bindings/PageRaise";
export type { PageReviewed } from "./bindings/PageReviewed";
export type { DraftView } from "./bindings/DraftView";
export type { OutboxEmail } from "./bindings/OutboxEmail";
export type { Recipient } from "./bindings/Recipient";
export type { ReplyDraft } from "./bindings/ReplyDraft";
export type { Fault } from "./bindings/Fault";
export type { RoutineSettings } from "./bindings/RoutineSettings";
export type { RoutineStatus } from "./bindings/RoutineStatus";
export type { PublishedWebhook } from "./bindings/PublishedWebhook";
export type { RevisionChange } from "./bindings/RevisionChange";
export type { RevisionChanges } from "./bindings/RevisionChanges";
export type { Binding } from "./bindings/Binding";
export type { RunnerStatus } from "./bindings/RunnerStatus";
export type { ShownOutput } from "./bindings/ShownOutput";
export type { AssertionResult } from "./bindings/AssertionResult";
export type { CaseDraft } from "./bindings/CaseDraft";
export type { CaseResult } from "./bindings/CaseResult";
export type { Expectation } from "./bindings/Expectation";
export type { InputField } from "./bindings/InputField";
export type { NewCase } from "./bindings/NewCase";
export type { TestCase } from "./bindings/TestCase";
export type { TestReport } from "./bindings/TestReport";
export type { CheckOutcome } from "./bindings/CheckOutcome";
export type { PublishCheck } from "./bindings/PublishCheck";
export type { PublishResult } from "./bindings/PublishResult";

/** Trigger kinds that run in the background once a workflow is enabled. */
export const BACKGROUND_TRIGGERS = new Set(["trigger.schedule", "trigger.webhook", "trigger.form", "trigger.file_watch"]);

export const CATEGORY_LABELS: Record<NodeCategory, string> = {
  trigger: "Triggers",
  ai: "AI",
  logic: "Logic",
  data: "Data",
  output: "Output",
};

export const CATEGORY_ORDER: NodeCategory[] = ["trigger", "ai", "logic", "data", "output"];

/** Mirrors `flow_core::PortType::accepts`. */
export function accepts(target: PortType, source: PortType): boolean {
  return target === source || target === "any" || source === "any" || target === "text";
}

export const PORT_TYPE_LABELS: Record<PortType, string> = {
  any: "Any",
  text: "Text",
  number: "Number",
  boolean: "Boolean",
  object: "Object",
  list: "List",
};
