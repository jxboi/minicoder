# Workflow Builder — Plan

A desktop workflow builder with AI built in. You build workflows by dragging nodes onto a canvas, connect them, and test them on a Preview page. The core is Rust, and the UI should look clean and professional, in the style of Linear and Notion.

---

## 1. Stack decision

| Layer | Choice | Why |
|---|---|---|
| App shell | **Tauri 2** | Rust backend, native window, ~10 MB binary, fast cold start. Leaves room for mobile or web builds later. |
| Core logic | **Rust workspace** (tokio, serde, sqlx/SQLite) | The engine, AI calls, storage and scheduling all run natively and in parallel. |
| UI | **React + TypeScript + Vite** | Has the best ecosystem for a polished Linear/Notion-style UI. |
| Canvas | **@xyflow/react (React Flow)** | A proven node-graph canvas with pan, zoom, drag, connect, minimap and virtualization. |
| Styling | **Tailwind + Radix primitives + Inter font** | Accessible, unstyled primitives, so we control the whole look. |
| State | **Zustand** (granular selectors) | Dragging one node doesn't re-render the whole graph. |
| Command palette | **cmdk** | ⌘K for everything, like Linear. |

**Alternative considered: pure-Rust UI (GPUI or egui).** It would be faster at the rendering level, but we would have to build every UI primitive ourselves: text inputs, menus, popovers and accessibility. That costs months before the UI looks polished. React Flow in a webview handles 500+ nodes at 60fps. If profiling later shows a real need, we can move the canvas alone to WebGL or Rust.

---

## 2. Architecture

```
┌──────────────────────── Tauri window (webview) ────────────────────────┐
│  Sidebar │ Node palette │        Canvas (React Flow)        │ Inspector │
│  (flows) │  (drag src)  │   nodes · edges · minimap · guides │ (config)  │
│──────────────────────── Editor ⇄ Preview toggle ───────────────────────│
└───────────────▲─────────────── IPC commands / event channels ──────────┘
                │
┌───────────────┴──────────────── Rust (src-tauri) ──────────────────────┐
│ flow-core    graph model, node schemas, validation, undo/redo commands │
│ flow-engine  DAG executor (tokio), parallel branches, retries,         │
│              timeouts, cancellation, streamed run events               │
│ flow-ai      provider trait: Anthropic / OpenAI / Ollama; streaming,   │
│              tool use, structured (JSON-schema) output                 │
│ flow-nodes   built-in node implementations (one trait, registry)       │
│ flow-store   SQLite: workflows, versions, runs, node logs              │
│ flow-trigger cron scheduler, local webhook server (axum), file watch   │
└────────────────────────────────────────────────────────────────────────┘
```

### Key design points
- **Node schemas are the single source of truth.** Each Rust node declares its inputs, outputs and config as JSON Schema. The UI builds the palette entry and the inspector form from that schema, so a new node needs no frontend code.
- **Data between nodes:** typed ports carry JSON values. Templating uses `{{ nodes.fetch.output.body }}` (minijinja). The inspector autocompletes these expressions.
- **Execution:** topological scheduling. Independent branches run concurrently. Each node emits `started / token / output / error / finished` events over a Tauri channel, and the UI renders them live.
- **Undo/redo:** a command pattern in the frontend store. Saves are debounced and persisted to SQLite.
- **Secrets:** API keys are stored in the OS keychain (`keyring` crate) and never sent to the webview.
- **Code node:** sandboxed scripting with **Rhai**, which is Rust-native and needs no Node or Python runtime.

---

## 3. UI / UX

**Layout:** left sidebar (workspaces, workflows, run history), a collapsible node palette, the canvas in the center, the inspector on the right, and a top bar (breadcrumb · Editor/Preview tabs · Run ▶).

**Visual language:** neutral greys, one accent color, 1px hairline borders, 6–8px radii, Inter at 13px base, subtle shadows only on floating layers, light and dark themes. Motion is 120–180 ms ease-out. There are no bouncy animations.

**Drag and drop everywhere:**
- Palette → canvas creates a node at the drop point.
- Port → empty canvas opens a quick-add menu that only lists compatible nodes.
- Drop a node onto an existing edge to insert it in between.
- Box select, multi-drag, copy/paste, duplicate (⌘D), and group nodes into frames.
- Snap-to-grid, alignment guides, and auto-layout (elkjs).
- Drag files onto the canvas to create a "Read file" node.

**Keyboard-first:** ⌘K palette, `/` to add a node, ⌘Enter to run, Space+drag to pan, ⌘Z/⇧⌘Z for undo/redo, F to fit the view.

---

## 4. Node catalog (MVP)

| Category | Nodes |
|---|---|
| Triggers | Manual (with input form schema), Schedule (cron), Webhook, File watcher |
| AI | Prompt / LLM, Agent (with tools = other nodes), Classify, Extract (JSON schema), Summarize, Embed |
| Logic | If, Switch, Loop / Map, Merge, Delay, Code (Rhai) |
| Data | HTTP request, Transform / template, Set variable, JSON parse |
| Output | Display (rendered in Preview), Write file, Notify |

The default AI provider is Anthropic (`claude-sonnet-5-5`, with `claude-opus-5-5` selectable). OpenAI and local Ollama connect through the same provider trait.

---

## 5. Preview page

This is a separate mode where you test a workflow the way an end user would see it.

- **Auto-generated input form** built from the Manual trigger's input schema.
- **Run panel:** streamed outputs from Display nodes, with tokens appearing live.
- **Live execution map:** a read-only mini canvas where nodes light up as they move through queued, running, done or failed, and edges animate as data flows.
- **Node trace:** click any node to see its inputs, outputs, duration, tokens and cost.
- **Debug tools:** step-through mode, breakpoints, pinned/mock data per node, and re-run from a single node.
- **Run history:** past runs with inputs and outputs. Replay a past run or compare two runs side by side.

---

## 6. AI copilot (AI-assisted building)

- **"Describe a workflow"** → the LLM returns a graph as structured output, validated against the node schemas, and it animates onto the canvas.
- **Edit by prompt:** "add a retry and send failures to a file". This produces a diff preview you accept or reject.
- **Suggest next node**, explain a node, and fix validation errors.
- **Generate test inputs** for the Preview page.

---

## 7. Performance budget

| Metric | Target |
|---|---|
| Cold start to interactive | < 400 ms |
| Pan/zoom/drag with 500 nodes | 60 fps (120 on ProMotion) |
| Node drop → rendered | < 16 ms |
| IPC round trip | < 5 ms |
| Run event → UI paint | < 1 frame |

**Techniques:**
- Memoized node components and per-node store subscriptions.
- `requestAnimationFrame`-batched run events.
- Offscreen node virtualization.
- No layout thrash: transforms only.
- A Rust release profile with LTO.

Benchmarks run in CI.

---

## 8. Milestones

| # | Milestone | Done when |
|---|---|---|
| M0 | **Scaffold** | Cargo workspace + Tauri + Vite app runs. Design tokens, theme, app shell layout and CI (fmt, clippy, tests) are in place. |
| M1 | **Canvas editor** | Drag palette→canvas, connect ports, inspector forms from schema, save/load to SQLite, undo/redo, ⌘K. |
| M2 | **Engine** | DAG executor with Manual, HTTP, Transform, If, Loop, Display and Code nodes. Run events stream to the UI. |
| M3 | **AI nodes** | Provider trait, Anthropic + OpenAI + Ollama, keychain settings, Prompt/Extract/Classify/Agent nodes with streaming. |
| M4 | **Preview page** | Input form, live execution map, node traces, run history, mock data. |
| M5 | **AI copilot** | Prompt-to-workflow, edit-by-prompt with diff, suggest next node. |
| M6 | **Triggers & polish** | Cron, webhook and file triggers. Auto-layout, frames, perf benchmarks, signed macOS build. |

Each milestone ends with a usable app. M0–M2 give a working non-AI builder. M3–M4 make it useful for AI work.

---

## 9. Repo layout

```
minicoder/
├── Cargo.toml              # workspace
├── crates/
│   ├── flow-core/
│   ├── flow-engine/
│   ├── flow-nodes/
│   ├── flow-ai/
│   ├── flow-store/
│   └── flow-trigger/
├── src-tauri/              # Tauri app, IPC commands
├── ui/                     # React + Vite
│   ├── src/canvas/  src/inspector/  src/preview/  src/palette/  src/ui/
└── docs/
```

---

## 10. Open decisions

1. **Desktop-only (Tauri) or also a hosted web version?** The plan assumes desktop first. The Rust core could later run behind an axum server.
2. **Webview UI (recommended) or pure-Rust UI (GPUI)?**
3. **Local-only or sync/collaboration?** The plan assumes local-only SQLite.
4. **Which AI providers matter on day one?**
