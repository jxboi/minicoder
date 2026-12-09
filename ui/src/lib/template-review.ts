import type { AiSettings, ImportReport, JsonValue, ProviderStatus } from "./types";
import { MODEL_KINDS, nodeProvider } from "../store/ai";

export interface ReviewNodeLike {
  data: {
    kind: string;
    config: Record<string, JsonValue>;
  };
}

/** Whether a mail node enables AI reply classification and needs message-text consent review. */
export function replyCheckMailService(kind: string, config: Record<string, JsonValue>): "Outlook" | "Gmail" | null {
  if (config.replies !== true) return null;
  if (kind === "data.gmail_mail") return "Gmail";
  if (kind === "data.outlook_mail") return "Outlook";
  return null;
}

/** Whether any node in the workflow needs an AI provider that isn't configured yet. */
export function workflowNeedsProvider(
  nodes: ReviewNodeLike[],
  aiSettings: AiSettings,
  providers: ProviderStatus[],
  loaded: boolean,
): boolean {
  return nodes.some(({ data }) => {
    if (!MODEL_KINDS.has(data.kind) && !replyCheckMailService(data.kind, data.config)) return false;
    if (!loaded) return true;
    const provider = providers.find((p) => p.provider === nodeProvider(data.config, aiSettings));
    return !provider || (provider.needsKey && !provider.hasKey);
  });
}

/** Whether an imported file or template still needs the Import summary checklist (#248). */
export function importNeedsReview({
  report,
  source,
  templateId,
  nodes,
  aiSettings,
  providers,
  loaded,
}: {
  report: ImportReport;
  source: "file" | "template";
  templateId?: string | null;
  nodes: ReviewNodeLike[];
  aiSettings: AiSettings;
  providers: ProviderStatus[];
  loaded: boolean;
}): boolean {
  if (source === "file") return true;
  if (report.imported.length > 1) return true;
  if (templateId === "register-patron") return true;
  if (report.missingConnections.length > 0) return true;
  if (report.missingMcpServers.length > 0) return true;
  if (report.unknownKinds.length > 0) return true;
  if ((report.issues?.length ?? 0) > 0) return true;
  if (nodes.some(({ data }) => replyCheckMailService(data.kind, data.config) !== null)) return true;
  if (workflowNeedsProvider(nodes, aiSettings, providers, loaded)) return true;
  return false;
}
