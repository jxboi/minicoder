# Phase 1 workflow example: Feedback Router

Phase 1 of `CAPABILITIES-PLAN.md` made every catalog node runnable. **Feedback Router** uses four of the new nodes in one workflow that runs offline: Switch, Read file, Write file and Notify. The fifth new node, Embed, needs a model provider, so it has its own section at the end.

```
Feedback (Manual) → Load owners (Read file) → Build record (Transform) → Route by kind (Switch)
                                                                          ├─ case:bug  → Append to bug log (Write file, JSON Lines)
                                                                          ├─ case:idea → Format idea → Append to ideas (Write file, text)
                                                                          └─ default   → Ask for triage (Notify)
```

The graph lives in `crates/flow-engine/examples/feedback/mod.rs`. `cargo test -p flow-engine --test feedback_router` runs it in CI with no network and no keys. File nodes are confined to a temporary folder, and notifications are collected instead of shown.

## Run from a terminal

```sh
cargo run -p flow-engine --example feedback_router -- "$(mktemp -d)"
```

The example writes `feedback/owners.json` into the folder, then sends a bug, an idea and a question through the workflow. For each run it prints every node's status. Expect the following:

- **bug**: `bugs` is `Done`; `idea_line`, `ideas` and `ping` are `Skipped`.
- **idea**: `idea_line` and `ideas` are `Done`; `bugs` and `ping` are `Skipped`.
- **question**: only `ping` is `Done`, since `question` isn't a case.

At the end it prints the two files and the notification:

```
── feedback/bugs.jsonl
{"from":"sam@example.com","kind":"bug","message":"Export crashes on files over 2 GB","owner":"platform team"}

── feedback/ideas.md
- Dark mode for the Preview page (ana@example.com, for the product team)

── notification
Unrouted feedback (question)
lee@example.com: Can runs be scheduled hourly?
```

Run it again with the same folder and both files grow by one line each, because the Write file nodes are in append mode.

## What each node shows

- **Switch** has one output per entry in **Cases**, plus **Default**. Each case port's id is `case:<value>`, such as `case:bug`. Add a case in the inspector and a new port appears on the card. Rename or remove a case and any wire from its old port becomes a validation error ("missing port `case:…`"), so the run is refused instead of routing silently. Values are compared as trimmed text, so `{{ input.status }}` matches a case of `404`.
- **Read file** reads `feedback/owners.json` relative to the default folder. With format **auto**, `.json` files are parsed and anything else is read as text. Files over 10 MB, and files that aren't UTF-8, are refused.
- **Write file** writes or appends. **auto** writes strings as text and everything else as pretty JSON. In append mode each write ends with a newline, and JSON is written as one compact line per write (JSON Lines). The path is a template, for example `reports/{{ nodes.start.output.out.day }}.md`. The node reports `{ path, bytes, appended }` on its `written` output, which shows in the run trace and in templates.
- **Notify** renders **Title** and **Body** as templates. In the desktop app it shows a system notification through `tauri-plugin-notification`. Tests, examples and the browser-only dev build use a notifier that doesn't show anything.

## File access

File nodes go through `FsPolicy` (`crates/flow-nodes/src/fs.rs`), which `NodeDeps` carries:

| | Folders |
|---|---|
| Desktop app | `~/Minicoder` (relative paths go here, and it's created on first write), `~/Desktop`, `~/Documents`, `~/Downloads` |
| Tests and examples | One sandbox folder |
| `NodeDeps::offline()` | None, so file nodes fail with "file access is off" |

A path must resolve inside one of those folders after `~` is expanded and symlinks are followed. A path containing `..` is refused outright. A symlink that leads outside is refused for both reading and writing. That covers a linked folder as well as a linked file. Missing folders under an allowed root are created on write. The tests in `fs.rs` cover each of these cases. The app has no settings UI for the folder list yet.

## Try it in Minicoder

Build the graph on the canvas, using the configs in `examples/feedback/mod.rs`, and put the owners file in place:

```sh
mkdir -p ~/Minicoder/feedback
printf '{ "bug": "platform team", "idea": "product team" }\n' > ~/Minicoder/feedback/owners.json
```

In Preview, set `kind` to `bug`, `idea` and then something else, and run each one. Check `~/Minicoder/feedback/` after each run. The third run shows a notification. On macOS, a dev build may need notifications allowed in System Settings → Notifications first. The simulator build (`pnpm dev:ui:sim`) simulates all four nodes and touches no files.

## Embed (needs a provider)

**Embed** (`ai.embed`) turns its input text into `{ vector, model, dims }`. It works with OpenAI and Ollama:

- **OpenAI:** keep the default model `text-embedding-3-small`. Names starting with `text-embedding-` pick OpenAI on their own, so this needs an OpenAI key in Settings.
- **Ollama:** run `ollama pull nomic-embed-text`, then set the model to `nomic-embed-text`. A model name with `embed` in it that names no provider goes to Ollama, or you can set the provider to `ollama` explicitly.
- **Anthropic:** fails with "Anthropic doesn't offer embeddings; pick OpenAI or Ollama as this node's provider".

To try it with the router, add a Transform with the template `{{ input.message }}` after **Build record**, then an Embed node, then a Display node. Check that `dims` matches the model, for example 1536 for `text-embedding-3-small` or 768 for `nomic-embed-text`. The provider tests in `crates/flow-ai/src/tests.rs` check the request and response shapes against a local mock server.
