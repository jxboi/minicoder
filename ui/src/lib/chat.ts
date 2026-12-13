export type CreateScope = "app" | "event";
export type ChatTarget = { kind: "app" | "workflow" | "event" | "list"; id: string };
export type ChatCard = ChatTarget & { name: string; detail: string; created: boolean };
export type ChatTurn = { request: string; prompt: string; target?: ChatTarget | null; reply: string; items: ChatCard[] };
export type Conversation = { id: string; title: string; messages: ChatTurn[]; pending: string[] | null };
export type ChatInput =
  | { action: "list" }
  | { action: "delete"; id: string }
  | { action: "rename"; id: string; title: string }
  | { action: "send"; id: string; request: string; prompt: string; zone: string; scope?: CreateScope; target?: ChatTarget }
  | { action: "resolve"; id: string; request: string; accept: boolean; confirmed: boolean };
export type ChatResult<T extends ChatInput> = T extends { action: "list" } ? Conversation[] :
  T extends { action: "delete" } ? null : Conversation;
