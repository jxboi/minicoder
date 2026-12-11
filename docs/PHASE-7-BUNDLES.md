# Phase 7.3: bundles and templates

A workflow can leave the machine it was built on as a `.minicoder` bundle: one JSON file with the graph, the workflows it calls, and the names of what it needs. Secrets never go in: a bundle lists the connections and MCP servers it uses by name, and the importer adds their values on their own machine. The templates gallery is built from the same format, out of the example workflows in `docs/examples`.

![Export, import with a missing connection, and the templates gallery](media/p7-3-walkthrough.gif)

[Full-quality MP4](media/p7-3-walkthrough.mp4)

The walkthrough and the images below come from `pnpm dev:ui -- --memory`, the dev UI on `flow-server`, captured with headless Chrome. Every export, import and template in them goes through the server's commands. The copilot's template hint isn't shown: it needs AI keys.

| | |
|---|---|
| ![New from template](media/p7-3-01-gallery.jpg) | ![Created from a template, with what's missing](media/p7-3-02-template-summary.jpg) |
| The gallery: each template's nodes, what it needs and the sub-workflows it brings | Created from a template: the `github` connection isn't set up here |
| ![Add in Settings](media/p7-3-03-settings.jpg) | ![Export from the editor](media/p7-3-04-export.jpg) |
| "Add in Settings" opens Connections with a new connection named `github` | Export from the top bar or the workflow list downloads `Greet.minicoder` |
| ![Import a bundle](media/p7-3-05-import.jpg) | ![Dark theme](media/p7-3-06-dark.jpg) |
| Importing it again: Greet arrives with the Shout workflow it calls | The gallery in the dark theme |
| ![Dark theme, created from a template](media/p7-3-07-dark-summary.jpg) | |
| Capital day trip in the dark theme: it brings City weather along and needs the `atlas` MCP server | |

## The format

```json
{
  "format": "minicoder-bundle",
  "version": 1,
  "appVersion": "0.1.0",
  "name": "Greet",
  "description": "Builds a greeting from a name and passes it to Shout.",
  "workflow": { "id": "cli-greet", "name": "Greet", "nodes": [], "edges": [] },
  "workflows": [{ "id": "cli-shout", "name": "Shout", "nodes": [], "edges": [] }],
  "requires": {
    "connections": [{ "name": "github", "kind": "bearer" }],
    "mcpServers": [{ "name": "atlas", "transport": "stdio" }],
    "nodeKinds": ["logic.call_workflow", "logic.code", "output.display", "trigger.manual"]
  }
}
```

| Field | |
|---|---|
| `format` | Always `minicoder-bundle`. A file without it isn't read. |
| `version` | The format version (below). |
| `appVersion` | The Minicoder that wrote it, for messages. |
| `name`, `description` | What the gallery and the import summary show. `description` is optional. |
| `workflow` | The workflow itself, as the app saves it (`flow_core::Workflow`): nodes, edges, frames, pinned outputs. |
| `workflows` | Every workflow its Call workflow nodes run, directly or through another one, each once. In the bundle, calls name their target by its id, so a name that's taken on the importing machine can't send a call to the wrong workflow. |
| `requires.connections` | Every connection used, as an HTTP node's Auth or as `{{ secrets.<name> }}` in any config string. `kind` is set when the exporting machine had a connection by that name. |
| `requires.mcpServers` | Every MCP server used by an MCP tools or MCP call node. `transport` (`stdio` or `http`) is set when the exporting machine had it. |
| `requires.nodeKinds` | Every node type used, sorted. |

The types are `flow_core::Bundle` and friends (`crates/flow-core/src/bundle.rs`), exported to the UI by ts-rs. The logic is `flow_app::bundle` (`crates/flow-app/src/bundle.rs`), which the desktop commands, the server and the CLI all call.

### What never goes in

No connection value, keychain entry, connection id (its keychain key), host allowlist, MCP server command, arguments, URL or environment. `requires` carries names and kinds only. Export reads the store's connection and server lists for their names and kinds, and never touches the vault. The test `a_bundle_never_holds_a_secret` stores a connection value, exports a workflow that uses it both as Auth and in a `{{ secrets.github }}` header, and checks the file's bytes for the value and the connection's id.

Two things in a graph can still be private, and a bundle keeps them because they're part of the workflow: text typed straight into a config (a token pasted into a URL instead of using a connection), and pinned outputs. The copilot and the inspector already steer secrets into connections.

### Saved tests

Standard exports leave saved tests on this machine. **Export with saved tests** opens a review of the main workflow's inputs, expectations and recorded outputs. Select individual tests to include. Version 2 stores those snapshots in `tests`. Import attaches them to the newly created main workflow and gives each test a new ID. The source run and its History are excluded.

## How references are found

From the node catalog, not by node kind: a config field whose schema has `"x-widget": "connection"` names a connection, `"mcp_server"` a server, and `"workflow"` a workflow to call. Any string in any config may also hold `secrets.<name>`. A new node type that takes a connection, a server or a workflow is covered by giving its field that widget.

### Version policy

- Workflow-only exports use version 1. An export with selected saved tests uses version 2 so an older reader cannot silently drop them.
- A field added with a default (an optional description, say) doesn't change the version. Readers ignore fields they don't know.
- A reader takes every version from 1 up to its own and migrates older ones as it reads them. It refuses a newer version with a message naming both versions and the app that wrote it, before reading anything else.
- The graph inside follows the store's own graph versioning: a bundle never holds a graph newer than its `appVersion` could write.

## Import

`flow_app::bundle::import`:

1. Checks `format` and `version` (above), then each workflow's structure with the shared validator (`Workflow::validate`). Only a graph broken in itself (duplicate node ids, edges to missing nodes, a cycle) is refused.
2. Gives every workflow a new id and, if its name is taken, a free one (`Greet (2)`). Calls are pointed at the new ids.
3. Saves them all (`Store::import`).
4. Reports what isn't set up here, and **doesn't fail** for it:
   - connections and MCP servers no local one has the name of (kinds from the bundle);
   - node types this build doesn't have;
   - everything the full validator (`flow_core::check::validate`) finds, worded with node labels.

The UI opens the imported workflow and shows the report. Each missing connection or server has **Add in Settings**, which opens that Settings page with a new entry already named. Unknown node types show as they are; the editor marks those nodes as it does any unknown kind.

## Where it's available

The same functions, with no logic in the adapters:

| | Export | Import | Templates |
|---|---|---|---|
| Desktop (`src-tauri/src/commands/bundle.rs`) | `bundle_export_file {id}` shows the save dialog and writes the file; `bundle_export {id, description?}` returns the bundle | `bundle_import_file` shows the open dialog; `bundle_import {bundle}` | `template_list`, `template_use {id}` |
| Server (`POST /api/<command>`) | `bundle_export {id, description?}` returns the bundle as JSON | `bundle_import {bundle}` | `template_list`, `template_use {id}` |
| CLI | `minicoder-cli export <id|name> -o file.minicoder` | `minicoder-cli import file.minicoder` | `minicoder-cli templates`, `import --template <id>` |

The dialogs use `tauri-plugin-dialog` from Rust, so the UI needs no file permissions. In a browser (the dev UI, or a hosted build), export downloads the file and import reads one picked with a file input (`ui/src/lib/files.ts`). The simulators (`pnpm dev:ui:sim`) have no bundle logic and say so.

In the UI: Export is in the top bar and on each workflow's row in the sidebar (on hover); Import and **New from template** are next to New workflow; all three are in ⌘K.

### CLI

```bash
minicoder-cli export Greet -o greet.minicoder --description "Says hello, loudly"
```

```
Exported “Greet” and the workflow it calls to greet.minicoder
```

Without `-o` (or with `-o -`) the bundle goes to stdout. A workflow that needs connections or MCP servers lists them on stderr.

```bash
minicoder-cli --data-dir /tmp/other import greet.minicoder
```

```
Imported “Greet” (6f0c…)
  with “Shout” (91d2…)
```

`import -` reads stdin, and `--json` prints the report as JSON. A missing connection prints a line such as ``connection `github` (bearer): add it in Settings → Connections``. A file that isn't a bundle, or a bundle from a newer format, exits `2`.

```bash
minicoder-cli templates
minicoder-cli --memory import --template github-issues-digest
```

## The templates gallery

`crates/flow-app/build.rs` embeds every `*.json` under `docs/examples` at compile time, so the gallery can't drift from the docs: editing an example rebuilds it. An example with a top-level `"description"` is a template. The others are there to be called: a template's Call workflow nodes find their targets among all the examples, by id or name, and `flow_app::templates` bundles them with the same `bundle::build` as an export. Using a template is importing that bundle.

| Template | File | Needs |
|---|---|---|
| Capital day trip | `templates/capital-day-trip.json` (calls `templates/city-weather.json`) | MCP server `atlas` |
| Echo hook | `cli/echo-hook.json` | — |
| GitHub issues digest | `templates/github-issues-digest.json` | connection `github` |
| Greet | `cli/greet.json` (calls `cli/shout.json`) | — |
| Review a note | `cli/approve.json` | — |
| Standup to Slack | `templates/standup-to-slack.json` | connection `slack_webhook` |

To add one, drop a workflow file with a `description` under `docs/examples`. The test `every_template_imports_without_issues` imports every template into an empty app and fails if one has a validation problem or a node type this build lacks; `every_example_is_usable` fails if a template's sub-workflow can't be found.

### The copilot

The copilot's system prompt lists the templates (id, name, description). Its "describe" reply has an optional `template` field: when a template already does what was asked, the model names it and still drafts its own workflow. The copilot keeps the id only if the template exists, and returns it as `Draft.template`. After the draft lands, the canvas shows "The “…” template already does this", with **Start from template**.

## Tests

- `crates/flow-app/src/bundle_tests.rs`:
  - `export_then_import_gives_the_same_graphs_and_runs`: Greet and the Shout it calls go through the file format into an empty app, come back with new ids and the same graphs, and the imported Greet runs and calls the imported Shout. A second import gets `Greet (2)` and `Shout (2)`.
  - `a_bundle_never_holds_a_secret` (above).
  - `an_import_reports_what_is_missing`: a missing connection (as Auth), a present one (in a template), a missing and a present MCP server, and an unknown node type. The workflow is saved and the report lists exactly the missing ones.
  - `refuses_what_it_cannot_read`: not JSON, not a bundle, a newer version, a cyclic graph.
  - `exporting_a_call_to_a_missing_workflow_fails`, `every_template_imports_without_issues`, `finds_secret_names_in_templates`.
- `crates/flow-server/tests/server.rs` `exports_and_imports_bundles_and_templates`: export on one server, import on another, run the import over HTTP; a bad bundle is a `400`; templates list and import.
- `crates/minicoder-cli/tests/cli.rs` `exports_and_imports_a_bundle` (two data folders, the imported Greet runs by name) and `lists_and_imports_templates`.

## What remains

- **Connection setup details.** A bundle carries a connection's kind but not its host allowlist, so the importer types the hosts in. Carrying the allowlist (which isn't secret) would let "Add in Settings" fill it, at the cost of telling the importer which hosts the exporter trusted.
- **MCP server setup.** Likewise, only the name and transport. A server's command and arguments are often portable (`npx some-server`), but its environment may hold paths or secrets; a later version could carry the command with a per-field opt-in.
- **Pinned outputs** travel with the graph. An "export without pinned data" option would help when they hold real responses.
- **Templates are the docs' examples only.** There's no user-defined template folder, no remote gallery and no screenshots in the cards.
- **Signing.** Bundles aren't signed; importing one is like opening any file someone sent you. Nothing runs on import.
- **Simulators.** `pnpm dev:ui:sim` has no templates, export or import (the logic is in Rust).
