import { create } from "zustand";
import { useListSelection } from "./lists";
import type { ChatCard, ChatTarget, Conversation } from "../lib/chat";
import { api } from "../lib/ipc";
import { useApp } from "./app";
import { useEvents } from "./events";
import { useGraph } from "./graph";
import { isDirty, useMiniApps } from "./miniApps";
import { useWorkflows } from "./workflows";

type Focus = ChatTarget & { name: string };
type Job = { id: string; request: string; prompt: string; saving: boolean };
interface ChatState {
  list: Conversation[];
  id: string;
  target?: Focus;
  job?: Job;
  draft: string;
  error?: string;
  load: () => Promise<void>;
  select: (id?: string, target?: Focus) => void;
  rename: (title: string) => Promise<void>;
  remove: () => Promise<void>;
  send: () => Promise<void>;
  resolve: (accept: boolean, confirmed: boolean) => Promise<void>;
}

function problem(e: unknown) {
  return e && typeof e === "object" && "message" in e ? String(e.message) : String(e);
}

function checkDrafts(items: ChatCard[]) {
  const apps = useMiniApps.getState();
  const events = useEvents.getState();
  const workflows = useWorkflows.getState();
  for (const item of items) {
    if (item.created) continue;
    if ((item.kind === "app" && item.id === apps.currentId && (apps.saving || isDirty(apps.draft, apps.saved))) ||
        (item.kind === "event" && (events.drafts[item.id] || events.saving === item.id)) ||
        (item.kind === "workflow" && workflows.currentId === item.id && workflows.saveState !== "saved")) {
      throw new Error(`Save or discard your edits to “${item.name}” in its editor before applying this change.`);
    }
  }
}

async function refresh(items: ChatCard[]) {
  await Promise.all([useWorkflows.getState().refresh(), useEvents.getState().refresh(), useMiniApps.getState().refresh(false)]);
  for (const item of items) {
    if (item.kind === "workflow" && item.id === useWorkflows.getState().currentId) {
      const workflow = await api.loadWorkflow(item.id);
      if (item.id === useWorkflows.getState().currentId && useWorkflows.getState().saveState === "saved") useGraph.getState().load(workflow);
    }
    if (item.kind === "app" && item.id === useMiniApps.getState().currentId) {
      const saved = await api.getMiniApp(item.id);
      const apps = useMiniApps.getState();
      if (apps.currentId === item.id && !isDirty(apps.draft, apps.saved)) {
        const { id, name, slug, fields, settings } = saved;
        const history = { ...apps.history };
        delete history[id];
        useMiniApps.setState({ saved, draft: { id, name, slug, fields, settings }, history });
      }
    }
  }
}

export async function openCard(item: ChatCard) {
  const app = useApp.getState();
  if (item.kind === "workflow") {
    app.setMode("editor");
    await useWorkflows.getState().open(item.id);
  } else if (item.kind === "event") {
    await useEvents.getState().refresh();
    useEvents.getState().open(item.id);
    app.setEvents(true);
  } else if (item.kind === "list") {
    useListSelection.setState({ id: item.id });
    app.setLists(true);
  } else if (await useMiniApps.getState().open(item.id)) app.setMiniApps(true);
}

export const useChat = create<ChatState>()((set, get) => {
  const put = (chat: Conversation) => set((s) => ({ list: [chat, ...s.list.filter((t) => t.id !== chat.id)] }));
  return {
    id: crypto.randomUUID(), list: [], draft: "",
    load: async () => {
      const before = get().list;
      try {
        const list = await api.chat({ action: "list" });
        if (get().list === before) set({ list, error: undefined });
      } catch (e) { set({ error: problem(e) }); }
    },
    select: (id = crypto.randomUUID(), target) => {
      if (!get().job) set({ id, target, draft: "", error: undefined });
      useApp.getState().showChat();
    },
    rename: async (title) => {
      try { put(await api.chat({ action: "rename", id: get().id, title })); }
      catch (e) { set({ error: problem(e) }); }
    },
    remove: async () => {
      const { id } = get();
      try {
        await api.chat({ action: "delete", id });
        set((s) => ({ list: s.list.filter((c) => c.id !== id) }));
        if (id === get().id) get().select();
      } catch (e) { set({ error: problem(e) }); }
    },
    send: async () => {
      const { id, draft, target, job } = get();
      const prompt = draft.trim();
      if (!prompt || job) return;
      const request = crypto.randomUUID();
      set({ job: { id, request, prompt, saving: false }, error: undefined, draft: "" });
      try {
        if (!(await useWorkflows.getState().flush())) throw new Error("Save the open workflow first.");
        const chat = await api.chat({ action: "send", id, request, prompt, target, zone: Intl.DateTimeFormat().resolvedOptions().timeZone });
        put(chat);
        set({ target: undefined });
        if (chat.pending?.length === 0) await get().resolve(true, false);
      } catch (e) { set({ error: problem(e), draft }); }
      finally { set({ job: undefined }); }
    },
    resolve: async (accept, confirmed) => {
      const { id, list } = get();
      const turn = list.find((c) => c.id === id)?.messages.at(-1);
      if (!turn) return;
      set({ job: { id, request: turn.request, prompt: "", saving: true }, error: undefined });
      try {
        if (accept) checkDrafts(turn.items);
        const chat = await api.chat({ action: "resolve", request: turn.request, id, accept, confirmed });
        put(chat);
        if (accept) await refresh(chat.messages.at(-1)!.items);
      } catch (e) { set({ error: problem(e) }); }
      finally { set({ job: undefined }); }
    },
  };
});
