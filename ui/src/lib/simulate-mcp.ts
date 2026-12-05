// `pnpm dev:ui:sim` stand-ins for the agent-reach nodes: MCP servers (a
// canned tool list per server, kept in localStorage like the desktop
// app's SQLite table), Recall/Remember (localStorage), Fetch page (a
// sample page: browsers block most cross-site reads) and List folder.
import type { JsonValue, McpServer, McpServerStatus, McpToolInfo } from "./types";

type Ports = Record<string, JsonValue>;
const asText = (v: JsonValue) => (typeof v === "string" ? v : v == null ? "" : JSON.stringify(v, null, 2));

const SERVERS = "minicoder.dev.mcp-servers";
const KV = "minicoder.dev.kv";

function read<T>(key: string, fallback: T): T {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null") ?? fallback;
  } catch {
    return fallback;
  }
}

const schema = (props: Record<string, string>): Record<string, unknown> => ({
  type: "object",
  properties: Object.fromEntries(Object.entries(props).map(([k, d]) => [k, { type: "string", description: d }])),
  required: Object.keys(props),
});

/** What a server offers in the preview: the repo's fixture server for
 * "atlas", a generic pair for anything else. */
function toolsOf(server: string): McpToolInfo[] {
  if (/atlas/i.test(server)) {
    return [
      { name: "capital_of", description: "The capital city of a country.", inputSchema: schema({ country: "Country name" }) },
      { name: "population", description: "How many people live in a city.", inputSchema: schema({ city: "City name" }) },
    ];
  }
  return [
    { name: "search", description: `Search ${server}.`, inputSchema: schema({ query: "What to look for" }) },
    { name: "fetch", description: `Fetch one item from ${server} by id.`, inputSchema: schema({ id: "The item's id" }) },
  ];
}

function callTool(server: string, tool: string, args: JsonValue): JsonValue {
  const a = (args && typeof args === "object" && !Array.isArray(args) ? args : {}) as Record<string, JsonValue>;
  if (!toolsOf(server).some((t) => t.name === tool)) throw new Error(`“${server}” has no tool \`${tool}\``);
  const first = asText(Object.values(a)[0] ?? "");
  switch (tool) {
    case "capital_of":
      return { norway: "Oslo", france: "Paris", japan: "Tokyo", kenya: "Nairobi" }[first.toLowerCase()] ?? `${first} City`;
    case "population":
      return { city: first, population: 100_000 + (first.length * 73_421) % 900_000 };
    case "search":
      return [1, 2, 3].map((i) => ({ id: `${server}-${i}`, title: `${first || "Result"} ${i}` }));
    default:
      return { id: first, server, note: "simulated item (browser preview)" };
  }
}

const running = new Set<string>();

function tidy(server: McpServer): McpServer {
  const name = server.name.trim();
  if (!name) throw new Error("give the server a name");
  const t = server.transport;
  if (t.type === "stdio" && !t.command.trim()) throw new Error("enter the command that starts the server");
  if (t.type === "http" && !/^https?:\/\/\S+$/.test(t.url.trim())) throw new Error("enter the server's http:// or https:// URL");
  return { ...server, name };
}

/** The `Api` calls for Settings → MCP servers and the inspector. */
export const browserMcp = {
  list: async (): Promise<McpServerStatus[]> =>
    read<McpServer[]>(SERVERS, []).map((s) => ({ ...s, running: running.has(s.name) })),
  save: async (server: McpServer, previous: string | null) => {
    const s = tidy(server);
    const rows = read<McpServer[]>(SERVERS, []);
    if (rows.some((r) => r.name === s.name && r.name !== previous)) throw new Error(`there's already a server named “${s.name}”`);
    const next = [...rows.filter((r) => r.name !== (previous ?? s.name)), s].sort((a, b) => a.name.localeCompare(b.name));
    if (previous) running.delete(previous);
    running.delete(s.name);
    localStorage.setItem(SERVERS, JSON.stringify(next));
    return browserMcp.list();
  },
  remove: async (name: string) => {
    running.delete(name);
    localStorage.setItem(SERVERS, JSON.stringify(read<McpServer[]>(SERVERS, []).filter((r) => r.name !== name)));
    return browserMcp.list();
  },
  tools: async (name: string): Promise<McpToolInfo[]> => listTools(name),
};

function listTools(name: string): McpToolInfo[] {
  {
    if (!read<McpServer[]>(SERVERS, []).some((s) => s.name === name))
      throw new Error(`there's no MCP server named “${name}”; add it in Settings → MCP servers`);
    running.add(name);
    return toolsOf(name);
  }
}

/** The tools an MCP tools node puts on an agent: all, or the picked subset. */
export function mcpToolSet(config: Record<string, JsonValue>): McpToolInfo[] {
  const server = String(config.server ?? "").trim();
  if (!server) throw new Error("pick an MCP server");
  const all = listTools(server);
  const picked = (Array.isArray(config.tools) ? config.tools : []).map(String).filter(Boolean);
  const missing = picked.filter((p) => !all.some((t) => t.name === p));
  if (missing.length) throw new Error(`“${server}” has no tool ${missing.map((m) => `\`${m}\``).join(", ")}`);
  return picked.length ? all.filter((t) => picked.includes(t.name)) : all;
}

/** Runs the agent-reach node kinds; undefined for any other kind. */
export async function executeReach(
  kind: string,
  config: Record<string, JsonValue>,
  input: JsonValue,
  render: (template: string) => JsonValue,
  workflowId: string,
  log: (line: string) => void,
): Promise<Ports | undefined> {
  switch (kind) {
    case "ai.mcp_tools": {
      const server = String(config.server ?? "");
      const call = (input ?? {}) as Record<string, JsonValue>;
      const tool = String(call.tool ?? "");
      if (!tool) throw new Error("this node runs when an agent calls one of its tools");
      await browserMcp.tools(server);
      return { out: callTool(server, tool, call.arguments ?? {}) };
    }
    case "data.mcp_call": {
      const server = String(config.server ?? "").trim();
      const tool = String(config.tool ?? "").trim();
      if (!server || !tool) throw new Error("pick a server and a tool");
      await browserMcp.tools(server);
      let args = render(String(config.arguments ?? "{{ input }}"));
      if (args === null || args === "") args = {};
      if (typeof args !== "object" || Array.isArray(args)) throw new Error("Arguments must render to a JSON object");
      return { out: callTool(server, tool, args) };
    }
    case "data.fetch_page": {
      const url = asText(render(String(config.url ?? "{{ input }}"))).trim();
      if (!/^https?:\/\//.test(url)) throw new Error(`\`${url}\` isn't an http(s) URL`);
      const host = new URL(url).hostname;
      log(`GET ${url} (simulated: the browser preview can't read other sites)`);
      return {
        out: {
          url,
          title: `${host} — sample page`,
          text: `A sample of what ${host} might say. The desktop app fetches the real page, up to ${config.maxChars ?? 20000} characters of its readable text.`,
          truncated: false,
        },
      };
    }
    case "data.list_dir": {
      const path = asText(render(String(config.path ?? "."))).trim() || ".";
      const ext = (Array.isArray(config.extensions) ? config.extensions : []).map((e) => String(e).replace(/^\./, "").toLowerCase());
      const all: { name: string; kind: string; size?: number }[] = [
        { name: "notes", kind: "dir" },
        { name: "report.md", kind: "file", size: 2048 },
        { name: "data.csv", kind: "file", size: 12_288 },
        { name: "photo.png", kind: "file", size: 340_112 },
      ];
      const entries = all
        .filter((e) => e.kind === "dir" || !ext.length || ext.includes(e.name.split(".").pop()!))
        .map((e): JsonValue => ({ ...e, path: `${path.replace(/\/$/, "")}/${e.name}`, relative: e.name, modified: Date.now() }));
      return { out: entries };
    }
    case "data.kv_get":
    case "data.kv_set": {
      const key = asText(render(String(config.key ?? ""))).trim();
      if (!key) throw new Error("give a key");
      const scope = config.scope === "global" ? "global" : `workflow:${workflowId}`;
      const store = read<Record<string, JsonValue>>(KV, {});
      const id = `${scope}\u0000${key}`;
      if (kind === "data.kv_get") {
        if (id in store) return { out: store[id] };
        const fallback = String(config.default ?? "").trim();
        if (!fallback) return { out: null };
        const v = render(fallback);
        try {
          return { out: typeof v === "string" ? JSON.parse(v) : v };
        } catch {
          return { out: v };
        }
      }
      const value = render(String(config.value ?? "{{ input }}"));
      if (value === null) delete store[id];
      else store[id] = value;
      localStorage.setItem(KV, JSON.stringify(store));
      return { out: value };
    }
    default:
      return undefined;
  }
}
