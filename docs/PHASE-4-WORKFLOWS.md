# Phase 4 workflow example: Capital day trip

Phase 4 of `CAPABILITIES-PLAN.md` gives agents more reach. It adds an MCP client, two built-in tool nodes (Fetch page and List folder), memory that lasts between runs (Recall and Remember), files and images sent to models, and guardrails on agents. **Capital day trip** uses the MCP client, a workflow tool and memory in one run. It runs offline. A scripted model stands in for the agent's provider, and the MCP server is a small Node script checked into the repo.

```
Request (Manual) ─→ Planner (Agent) ─→ Remember plan (Remember “last plan”) ─→ Plan (Display)
                      └─ tools: Atlas   (MCP tools → server “atlas”: capital_of, population)
                                Weather (Call workflow → “City weather”)
```

**City weather** is the same small workflow as in Phase 3: Manual (`city`: text) → Transform `Sunny and 21°C in {{ input.city }}` → Display.

The Planner has **Max tool calls** 5 and `crash` on its **Ask before calling** list. The atlas server offers six tools, and the MCP tools node picks two of them.

The test `an_agent_uses_an_mcp_server_and_a_workflow_in_one_run` in `crates/flow-mcp/tests/agent_reach.rs` builds both workflows and runs Capital day trip through a real `Runtime`. That runtime has an `McpHub`, `SubRuns` and an in-memory key-value store. The test starts the fixture with `node`, and runs with `cargo test -p flow-mcp`. It needs no network and no keys.

## What the run shows

- **The model sees three tools.** In order they are `capital_of`, `population` and `weather`.
  - The first two are the server's own tools, with the descriptions and input schemas the server listed. For example, `capital_of` requires `country`.
  - `weather` is the workflow, with its form as the schema: `{ "city": { "type": "string" } }`.
- **The model calls all three tools.**
  - Step 1 calls `capital_of({"country":"Norway"})` and gets `Oslo`.
  - Step 2 calls `weather({"city":"Oslo"})` and `population({"city":"Oslo"})` together.
  - The workflow returns what it displayed, `Sunny and 21°C in Oslo`.
  - The server returns structured content, so the model gets it as pretty-printed JSON: `{ "city": "Oslo", "population": 709000 }`.
- **The trace shows each tool call in three places.**
  - **The Planner** logs each step, for example `step 1 → capital_of({"country":"Norway"})`.
  - **Atlas** logs one line per call, with what went in and what came out:

    ```
    tool call: {"arguments":{"country":"Norway"},"tool":"capital_of"} → {"out":"Oslo"}
    ```

    Atlas finishes Done after its two calls.
  - **Weather** outputs the result, and its call is a child run of its own. That child run's trigger points at Capital day trip's run and at the `weather` node.
- **The plan is remembered.** Remember plan stores the agent's answer under `workflow:wf-trip` / `last plan`. A Recall node with the same key would read it back on the next run.

`crates/flow-mcp/tests/fixture.rs` tests the MCP client against the same server:

- It lists tools and calls them. A tool error becomes the node's error, and an unknown tool fails.
- Concurrent first calls share one process. Saving the same settings keeps the process, while changing them restarts it. A server that exits is started again on the next call, and removing a server stops it.
- `{{ secrets.name }}` in an environment value reaches the server and is masked in the run.
- A server that can't start says why, and includes its last lines of stderr.
- An HTTP server refuses to send a connection's secret to a host outside that connection's allowlist.

## The fixture server

`crates/flow-mcp/tests/fixtures/atlas-server.mjs` is about 100 lines of dependency-free Node. It speaks newline-delimited JSON-RPC over stdio, using MCP protocol `2025-06-18`. It answers `initialize`, `tools/list` and `tools/call`.

| Tool | What it does |
|---|---|
| `capital_of` | Text result, or an `isError` result for an unknown country. |
| `population` | `structuredContent` plus a text copy. |
| `whoami` | Echoes `ATLAS_GREETING` from its environment, for the secrets test. |
| `pid` | Its process id, so tests can tell restarts apart. |
| `crash` | Exits the process. |
| `fail` | Always an `isError` result. |

To try it in the app, add a server in **Settings → MCP servers** with command `node` and the fixture's full path as the argument.

## The pieces

### MCP servers (Settings → MCP servers)

A server has a name, which nodes use to refer to it, and one of two transports:

- **Command (stdio).** A command, arguments one per line, and environment variables. Values may use `{{ secrets.name }}`, which is rendered from connections when the server starts. Relative paths start in `~/Minicoder`.
- **URL (streamable HTTP).** A URL, and optionally a connection for auth. The connection's host allowlist must include the URL's host. Its value is sent as the connection's header, and redirects are followed only on the same host.

The app owns the processes. `flow_mcp::McpHub` starts each server the first time something needs it, which might be a run, the inspector's tool picker or **Test**. It shares that process across runs and stops every server when the app quits. If a start takes longer than 60 s, it fails. Saving a server with new settings stops the old process, and deleting a server stops it too. A call whose transport has closed restarts the server and retries once. The settings live in SQLite (`mcp_servers`), and secrets stay in connections.

### MCP tools (`ai.mcp_tools`)

| Setting | Default | |
|---|---|---|
| Server | none | An MCP server from Settings. |
| Tools | all | Tick tools to offer only those. The inspector lists the server's tools, starting the server if it isn't running. |

Wire it to an Agent's **Tools** port. Each tool the node offers becomes one agent tool, with the server's name, description and schema. A call runs the node with `{ tool, arguments }`, and the result is the tool's structured content, or else its text. Text that looks like JSON is parsed. The default timeout is 120 s.

This is the new `NodeExecutor::tool_set` hook. A node can offer several tools at once, and the engine turns each one into its own agent tool, each still running as that one node. If the server can't list its tools, the agent node fails before it calls the model.

### MCP call (`data.mcp_call`)

| Setting | Default | |
|---|---|---|
| Server | none | |
| Tool | none | Picked from the server's list. |
| Arguments | `{{ input }}` | A template that renders to a JSON object. |

This calls one tool, outside any agent. A tool error fails the node, so an Error output can catch it.

### Fetch page (`data.fetch_page`)

| Setting | Default | |
|---|---|---|
| URL | `{{ input }}` | Public http(s) pages only. |
| Max characters | 20000 | Longer text is cut, and `truncated` is set. |

It outputs `{ url, title, text, truncated }`. HTML is reduced to readable text, and plain text and JSON pass through. It refuses localhost, private and link-local addresses, other schemes, and binary content types. It reads at most 2 MB within 20 s. The private-address check looks at the host as written, which covers IP literals and `localhost`. It doesn't resolve DNS first.

### List folder (`data.list_dir`)

| Setting | Default | |
|---|---|---|
| Folder | `.` | Goes through `FsPolicy`, like Read file. Relative paths start at `~/Minicoder`. |
| Include subfolders | off | Up to 5 levels deep. |
| Extensions | all | For example `.md`. |
| Include hidden files | off | |

It outputs `[{ name, path, relative, kind, size, modified }]`, with at most 1000 entries. Symlinks are listed as `link` and never followed.

### Recall and Remember (`data.kv_get`, `data.kv_set`)

| Setting | Default | |
|---|---|---|
| Key | `seen` | A template. |
| Scope | workflow | `workflow` keeps values to this workflow (`workflow:<id>`), and `global` shares them across workflows. |
| Default (Recall) | empty | What Recall outputs when nothing is stored, for example `[]`. Empty outputs null. |
| Value (Remember) | `{{ input }}` | What to store, which Remember also outputs. Null forgets the key, and values over 1 MB are refused. |

Nodes reach memory through the `KvStore` trait in `NodeDeps`. The app backs it with SQLite (the `kv` table in `flow-store`), and tests use `MemoryKv`.

### Attachments (Prompt and Agent)

**Attachments** is a list of path templates read through `FsPolicy`, with a 20 MB cap per file.

- PNG, JPEG, GIF and WebP files are sent as images (`Part::Image`).
- PDFs are sent as documents (`Part::Document`).
- Text files are added to the prompt as `<file name="…">`.
- Anything else fails with a message saying what can be attached.

Each provider gets its own request shape:

- **Anthropic** gets image and document blocks.
- **OpenAI and OpenRouter** get `image_url` data URLs and `file` parts.
- **Ollama** gets an `images` list. It refuses documents and names the providers that can read them.

### Agent guardrails

| Setting | Default | |
|---|---|---|
| Max tool calls | 20 | The agent fails with "stopped at N tool calls, over this agent's limit of M" when the limit is passed. 0 means no limit. |
| Max cost (USD) | 0 (none) | Counted from token usage at list prices (`flow_ai::pricing`, which mirrors the UI's table). The agent fails once it is over. If the model has no known price, the agent refuses to start rather than run unguarded. |
| Ask before calling | none | Tool names, matched loosely, so "Look Up" matches `look_up`. Runs can't pause for approval until Phase 5, so a call to a listed tool doesn't run. The model gets a tool error saying the tool needs approval, and the agent goes on without it. |

## Layering

MCP needs `rmcp`, `reqwest` and child processes, so it lives in a new crate, **`flow-mcp`**, which depends only on `flow-core` and `flow-nodes`. `scripts/check-layers.mjs` lists it. Nodes see MCP through the `McpServers` trait in `flow-nodes`, held in `NodeDeps::mcp`. The default, `NoMcp`, says that MCP isn't available. Tests use `FakeMcp`, and the app uses `McpHub`. The copilot is told which servers exist, and learns every new node and setting in its rules.

## Not in this phase

- Pausing a run for approval (Phase 5). Ask before calling only records the list for now.
- `data.search`, which was skipped as the brief asked.
- MCP resources, prompts and sampling. Only tools are supported.
- OAuth for HTTP MCP servers. Auth is a connection's header.
