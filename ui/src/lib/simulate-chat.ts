// Deterministic examples for Vite-only development. Production planning is in flow-app.
import type { Api } from "./ipc";
import type { ChatCard, ChatInput, ChatResult, Conversation } from "./chat";
import { DEFAULT_SETTINGS } from "./mini-app-templates";
import { blankEventDraft, draftOf } from "../store/events";

const key = "minicoder.dev.chats";

export async function simulateChat<T extends ChatInput>(input: T, api: Api): Promise<ChatResult<T>> {
  const list: Conversation[] = JSON.parse(localStorage.getItem(key) ?? "[]");
  if (input.action === "list") return list as ChatResult<T>;
  const chat: Conversation = list.find((t) => t.id === input.id) ?? { id: input.id, title: "", messages: [], pending: null };
  const rest = list.filter((c) => c.id !== input.id);
  if (input.action === "delete") {
    localStorage.setItem(key, JSON.stringify(rest));
    return null as ChatResult<T>;
  }
  if (input.action === "rename") chat.title = input.title;
  if (input.action === "send" && !chat.messages.some((m) => m.request === input.request)) {
    const { prompt, request, target } = input;
    const items: ChatCard[] = [];
    const previous = chat.messages.flatMap((m) => m.items);
    function add(kind: ChatCard["kind"], name: string) {
      const before = previous.slice().reverse().find((item) => item.kind === kind);
      const id = target?.kind === kind ? target.id : before?.id ?? "";
      items.push({ kind, name: before?.name ?? name, id, created: !id, detail: prompt });
    }
    if (input.scope) {
      if (target) throw new Error("Creation cannot target an existing item.");
      const connected = /workflow|send (an? )?email/i.test(prompt) ||
        (input.scope === "event" && /form|mini app/i.test(prompt));
      if (!connected) {
        const existing = input.scope === "app" ? await api.listMiniApps() : await api.listEvents();
        const base = input.scope === "app" ? "Feedback" : "Coding workshop";
        let name = base;
        for (let n = 2; existing.some((item) => item.name === name); n++) name = base + " " + n;
        items.push({ kind: input.scope, id: "", created: true, detail: prompt, name });
      }
    } else {
      if (target?.kind === "event" || /workshop|event|seats|capacity/i.test(prompt)) add("event", /christmas/i.test(prompt) ? "Christmas event" : "Coding workshop");
      if (target?.kind === "app" || /registration form|feedback|mini app|dietary/i.test(prompt)) add("app", /feedback/i.test(prompt) ? "Feedback" : /christmas/i.test(prompt) ? "Christmas registration" : "Workshop registration");
      if (target?.kind === "workflow" || /workflow|email|summarize/i.test(prompt) || !items.length) add("workflow", /email/i.test(prompt) ? "Registration confirmation" : "Daily summary");
    }
    chat.title ||= prompt.slice(0, 54);
    chat.pending = !items.length ? null : items.some((i) => !i.created) ? ["Review the simulated changes."] : [];
    let reply = items.length ? "Saved in the browser simulator." : "Continue in Chat to build connected items.";
    // Like flow-app's planner: there is no waitlist yet, so sign-ups past the quota are saved as Full.
    if (items.some((i) => i.kind === "app") && /wait ?list/i.test(prompt)) {
      reply += " There's no waitlist yet, so people past the quota are saved as Full, with no waitlist.";
    }
    chat.messages.push({ request, prompt, target, items, reply });
  }
  if (input.action === "resolve" && chat.pending) {
    const turn = chat.messages.at(-1)!;
    if (!input.accept) {
      turn.items = [];
      turn.reply = "Discarded. Nothing changed.";
    }
    let eventId: string | undefined;
    let slug: string | undefined;
    for (const item of turn.items) {
      if (item.kind === "event") {
        const previous = (await api.listEvents()).find((e) => e.id === item.id);
        const draft = previous ? draftOf(previous) : { ...blankEventDraft(), name: item.name };
        const places = turn.prompt.match(/(\d+)\s*(?:places|seats|spots|guests)/i) ?? turn.prompt.match(/\d{2,}/);
        draft.quota = Number(places?.[1] ?? places?.[0] ?? draft.quota);
        const event = await api.saveEvent(draft);
        item.name = event.name;
        eventId = item.id = event.id;
      } else if (item.kind === "app") {
        const settings = structuredClone(DEFAULT_SETTINGS);
        if (eventId) settings.event = { ...settings.event, mode: "one", eventId };
        const draft = item.id ? await api.getMiniApp(item.id) : {
          name: item.name, settings, slug: "", id: null, fields: [
            { name: "name", label: "Name", type: "text", required: true },
            { name: "email", label: "Email", type: "email", required: true },
          ],
        };
        if (!item.id && /rating/i.test(turn.prompt)) {
          draft.fields = [
            { name: "name", label: "Name", type: "text", required: true },
            { name: "rating", label: "Rating", type: "rating", required: true },
            { name: "comment", label: "Comment", type: "long_text", required: false },
          ];
        }
        if (Array.isArray(draft.fields) && /dietary/i.test(turn.prompt)) draft.fields.push({ name: "dietary", label: "Dietary preferences", type: "text", required: false });
        const app = await api.saveMiniApp(draft);
        item.name = app.name;
        item.id = app.id;
        slug = app.slug;
      } else {
        const wf = item.id ? await api.loadWorkflow(item.id) : await api.createWorkflow(item.name);
        if (slug) {
          wf.nodes = [
            { id: "start", kind: "trigger.mini_app", config: { miniApp: slug, fields: ["name", "email"] }, position: { x: 0, y: 0 } },
            { id: "email", kind: "output.mini_app_email", config: { miniApp: slug, to: "email", subject: "Registration", body: "Thanks for registering!" }, position: { x: 320, y: 0 } },
          ];
          wf.edges = [{ id: "edge", source: "start", sourcePort: "record", target: "email", targetPort: "record" }];
        } else if (!wf.nodes.length) {
          const draft = await api.copilotDescribe(turn.prompt, () => {}, turn.request);
          wf.nodes = draft.nodes.map((n, i) => ({ ...n, position: { x: 300 * i, y: 0 } }));
          wf.edges = draft.edges;
        } else {
          const edit = await api.copilotEdit(wf, turn.prompt, () => {}, turn.request);
          wf.nodes = wf.nodes.filter((n) => !edit.removedNodes.includes(n.id)).map((n) => edit.updatedNodes.find((u) => u.node.id === n.id)?.node ?? n).concat(edit.addedNodes);
          wf.edges = wf.edges.filter((e) => !edit.removedEdges.includes(e.id)).concat(edit.addedEdges);
        }
        await api.saveWorkflow(wf);
        item.id = wf.id;
        item.name = wf.name;
      }
    }
    chat.pending = null;
  }
  localStorage.setItem(key, JSON.stringify([chat, ...rest]));
  return chat as ChatResult<T>;
}
