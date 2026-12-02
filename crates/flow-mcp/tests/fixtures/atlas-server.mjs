#!/usr/bin/env node
// A tiny MCP server for tests and the Phase 4 example: newline-delimited
// JSON-RPC over stdio, no dependencies. It answers `initialize`,
// `tools/list` and `tools/call` (protocol 2025-06-18) and refuses the
// newer `server/discover`, like most servers today.
//
// Tools: capital_of(country), population(city), whoami(), pid(), crash()
// which exits, and fail() which reports a tool error. `ATLAS_GREETING` in the environment shows up in
// `whoami`, so tests can check that env vars reach the server.
import { createInterface } from "node:readline";

const CAPITALS = { norway: "Oslo", france: "Paris", japan: "Tokyo", kenya: "Nairobi" };
const POPULATION = { oslo: 709000, paris: 2103000, tokyo: 13960000, nairobi: 4397000 };

const TOOLS = [
  {
    name: "capital_of",
    description: "The capital city of a country.",
    inputSchema: {
      type: "object",
      properties: { country: { type: "string", description: "The country's English name" } },
      required: ["country"],
    },
  },
  {
    name: "population",
    description: "How many people live in a city.",
    inputSchema: {
      type: "object",
      properties: { city: { type: "string" } },
      required: ["city"],
    },
  },
  {
    name: "whoami",
    description: "Says how the server was started.",
    inputSchema: { type: "object", properties: {} },
  },
  {
    name: "pid",
    description: "The server's process id.",
    inputSchema: { type: "object", properties: {} },
  },
  {
    name: "crash",
    description: "Exits the server, to test restarts.",
    inputSchema: { type: "object", properties: {} },
  },
  {
    name: "fail",
    description: "Always reports an error.",
    inputSchema: { type: "object", properties: {} },
  },
];

const send = (msg) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...msg }) + "\n");
const text = (t, isError = false) => ({ content: [{ type: "text", text: String(t) }], isError });

function call(name, args = {}) {
  switch (name) {
    case "capital_of": {
      const c = CAPITALS[String(args.country ?? "").toLowerCase()];
      return c ? text(c) : text(`No capital known for ${args.country}`, true);
    }
    case "population": {
      const p = POPULATION[String(args.city ?? "").toLowerCase()];
      return p
        ? { ...text(`${args.city} has ${p} people`), structuredContent: { city: args.city, population: p } }
        : text(`No population known for ${args.city}`, true);
    }
    case "whoami":
      return text(process.env.ATLAS_GREETING ?? "no greeting");
    case "pid":
      return text(process.pid);
    case "crash":
      process.exit(3);
    case "fail":
      return text("the atlas is closed", true);
    default:
      return null;
  }
}

createInterface({ input: process.stdin }).on("line", (line) => {
  if (!line.trim()) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    return send({ id: null, error: { code: -32700, message: "parse error" } });
  }
  const { id, method, params } = msg;
  if (id === undefined) return; // a notification
  switch (method) {
    case "initialize":
      return send({
        id,
        result: {
          protocolVersion: "2025-06-18",
          capabilities: { tools: {} },
          serverInfo: { name: "atlas", version: "1.0.0" },
        },
      });
    case "ping":
      return send({ id, result: {} });
    case "tools/list":
      return send({ id, result: { tools: TOOLS } });
    case "tools/call": {
      const result = call(params?.name, params?.arguments);
      return result
        ? send({ id, result })
        : send({ id, error: { code: -32602, message: `Unknown tool: ${params?.name}` } });
    }
    default:
      return send({ id, error: { code: -32601, message: `Method not found: ${method}` } });
  }
});
