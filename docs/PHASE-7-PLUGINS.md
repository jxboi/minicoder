# Phase 7.4: plugin nodes

A plugin adds node types to Minicoder without rebuilding the app. It is a WebAssembly component that describes its nodes, each with a config JSON Schema the inspector renders like a built-in node's, and runs them when a workflow does. Plugins run on [wasmtime](https://wasmtime.dev) in a sandbox with no WASI at all. Their only reach outside it is three host functions: HTTP through a connection the user set up, files under the app's file policy, and log lines in the run trace.

This settles Open decision #3 in favor of WASM, as the plan recommended. A subprocess speaking JSON over stdio would have been faster to build, but it can read any file and open any socket the user can. A component can only call what the host links in, so the security model is the WIT file below, not a promise in a README.

![Installing the example plugin, then running a workflow that uses it](media/p7-4-walkthrough.gif)

[Full-quality MP4](media/p7-4-walkthrough.mp4). The walkthrough and the images below come from `pnpm dev:ui -- --memory` (the dev UI on the real Rust server, with an empty in-memory database), captured with headless Chrome. The plugin was installed from the UI's Settings → Plugins pane, and every run in them is a real run on the server.

| | |
|---|---|
| ![Settings → Plugins](media/p7-4-01-plugins.jpg) | ![Before the plugin is installed](media/p7-4-02-before.jpg) |
| Settings → Plugins: a file that didn't load, with why, and the example plugin with its two nodes | Before installing, the workflow's plugin nodes are unknown and the run is blocked |
| ![Plugin nodes in the palette](media/p7-4-03-palette.jpg) | ![The inspector renders the plugin's schema](media/p7-4-04-inspector.jpg) |
| Plugin nodes in the palette, tagged "Plugin" | The inspector form comes from the plugin's config schema |
| ![A run using the plugin](media/p7-4-05-run.jpg) | ![Dark theme](media/p7-4-06-dark.jpg) |
| The Headline slug example, run on the server | The same run in the dark theme |

## The interface

`wit/plugin.wit` is the whole contract, package `minicoder:plugin@0.1.0`, world `node-plugin`:

```wit
world node-plugin {
    use types.{descriptor, port-value, json};
    import host;
    export describe: func() -> descriptor;
    export execute: func(kind: string, config: json, inputs: list<port-value>) -> result<list<port-value>, string>;
}
```

- **`describe`** returns the plugin's id, name, version and description, and its nodes. Each node has a kind (registered as `plugin.<id>.<kind>`), a label, a description, a lucide icon name, a category (AI, Logic, Data or Output; plugins can't add triggers), input and output ports with types, and its config schema as JSON text. It is called once, when the plugin loads.
- **`execute`** runs one node. It gets the node's kind, its config as JSON, and the values on its connected inputs (JSON each), and returns a value for each output that fires, or an error that fails the node.

The host interface is all a plugin can import:

| Function | What it does |
|---|---|
| `http-fetch(request)` | An HTTP request through `request.connection`, a connection from Settings → Connections, by name. The host adds the connection's auth header, and the URL's host (and every redirect's) must be one the connection allows. The reply's body and headers come back with the connection's value masked. There is no other way out: no connection, no network. |
| `read-file(path)`, `write-file(path, contents)` | Text files under the app's `FsPolicy`: the same folders file nodes may use (`~/Minicoder`, where relative paths go, and the Desktop, Documents and Downloads folders). Paths are checked after following symlinks, and `..` is refused. |
| `log(level, message)` | A line in the node's log in the run trace. |

Nothing else is linked: no WASI filesystem, sockets, environment, clock or random numbers. A component that imports anything more fails to load ("the plugin needs something the host doesn't offer").

## Writing a plugin

The example is `plugins/text-tools`, about 200 lines of Rust. Its **Transform text** node changes the case of its input, makes a URL slug of it, reverses it or counts its words, and logs a line. Its **Post text** node posts its input to a URL through a connection.

```toml
# Cargo.toml
[lib]
crate-type = ["cdylib"]

[dependencies]
wit-bindgen = "0.64"
serde_json = "1"
```

```rust
wit_bindgen::generate!({ path: "../../wit", world: "node-plugin" });

use minicoder::plugin::host::{self, HttpRequest, Level};
use minicoder::plugin::types::{Category, Node, Port, PortKind};

struct TextTools;

impl Guest for TextTools {
    fn describe() -> Descriptor { /* id, name, nodes with their config schemas */ }

    fn execute(kind: String, config: String, inputs: Vec<PortValue>) -> Result<Vec<PortValue>, String> {
        // parse config and inputs as JSON, do the work, call host::http_fetch / host::log
    }
}

export!(TextTools);
```

Build it for `wasm32-unknown-unknown` (not `wasm32-wasip2`, which would import WASI) and turn the module into a component:

```bash
rustup target add wasm32-unknown-unknown
brew install wasm-tools      # or: cargo install wasm-tools
scripts/build-plugins.sh
```

`scripts/build-plugins.sh` builds every crate in `plugins/` (its own Cargo workspace) and writes the components where the repository uses them: `docs/examples/plugins/text-tools.wasm`, and the test fixtures `crates/flow-plugins/tests/fixtures/misbehave.wasm` and `bad-descriptor.wasm`. These are checked in, so the app's tests don't need the wasm toolchain. For your own plugin the two steps are:

```bash
cargo build --release --target wasm32-unknown-unknown
wasm-tools component new target/wasm32-unknown-unknown/release/my_plugin.wasm -o my-plugin.wasm
```

Any language with a WIT bindings generator works the same way, as long as the component imports only `minicoder:plugin/host` and `minicoder:plugin/types`.

### What the host checks in a descriptor

A plugin whose descriptor fails any of these doesn't load, and Settings → Plugins (or `plugins list`) says why:

- The id is lowercase letters, digits and `-`, starting with a letter. Each node kind is lowercase letters, digits, `-` and `_`, and is unique.
- Every node has a label and at least one input. An Output node has no outputs, and every other node has at least one. Port ids are unique per side, and `error` is reserved for the error output every node can turn on.
- The config schema is an `object` schema whose fields each have a `title` and a `default` of their type (string, number, integer, boolean or array), with the default among the `enum` options if there are any. `onError` is reserved. `x-order` lists each field once; when it's missing, the host fills it in. `x-summary`, if set, names a field.
- The default config passes the same check (`flow_core::check::check_config`) every node's config gets before a run.

Fields may use the inspector's hints: `x-widget` (`textarea`, `code`, `template`, `connection` for a connection picker), `x-placeholder`, `x-suggestions` and `description`.

## Installing

| Where | How |
|---|---|
| Desktop app, `pnpm dev:ui` | Settings → Plugins → **Install from a .wasm file**. **Remove** deletes it. |
| CLI | `minicoder-cli plugins install my-plugin.wasm`, `plugins list`, `plugins remove <id>` |
| HTTP | `POST /api/plugin_list`, `plugin_install {data}` (the file as base64), `plugin_remove {id}`; each answers the updated list |
| Tauri | the same three commands |

Installed plugins are `<id>.wasm` files in `plugins/` inside the data folder (`~/Library/Application Support/dev.minicoder.desktop/plugins` on macOS). The app loads them at start. Installing a plugin with an id that is already installed replaces it, which is how a plugin is updated. A file in the folder that fails to load is listed with its error; its nodes aren't available, and workflows that use them fail validation with "unknown node kind" until it's fixed.

The CLI's `--plugins-dir <dir>` (or `MINICODER_PLUGINS_DIR`) loads plugins from another folder. With `--memory` there is no plugins folder unless one is given, and installs last for the process; `pnpm dev:ui -- --memory` works the same way.

Installing or removing a plugin rebuilds the engine's node registry, so the next run, the validator, the copilot and the palette (`node_catalog`) all see the change at once. Runs already going keep the nodes they started with.

### The copilot

The copilot reads the node catalog fresh for each request (`Copilot::with_catalog_source`), so installed plugin nodes are in its prompt like built-in ones: their label, description, ports and config schema. It can add, configure and wire them, and the same validator checks what it proposes.

## Example: an offline workflow

`docs/examples/plugins/headline.json` takes a title, slugs it with the plugin's Transform text node, and counts its words with another:

```bash
minicoder-cli --memory --plugins-dir docs/examples/plugins \
  run docs/examples/plugins/headline.json --set "title=Hello, Plugin World!"
```

```
Running “Headline slug” (run 7c72cba6)
  ✓ Manual trigger  0 ms
  ✓ Title  1 ms
  ✓ Count words  4 ms
  ✓ Show words  0 ms
  ✓ Slug it  5 ms
  ✓ Show slug  0 ms
succeeded in 8 ms (run 7c72cba6)
== Slug
/posts/hello-plugin-world

== Words
3
```

`crates/minicoder-cli/tests/cli.rs` (`runs_the_plugin_example`) runs it with the built binary, so `cargo test` covers it.

## Limits

Each execution gets a fresh instance: nothing carries over between runs, or between the items of a loop. The limits (`flow_plugins::Limits`):

| Limit | Default | When it's hit |
|---|---|---|
| Time | 30 s per execution, host calls included | "the plugin ran longer than its 30 s time limit" |
| Memory | 64 MiB of linear memory | "the plugin used more than its 64 MiB memory limit" |
| Outputs | 8 MiB in all, as JSON | "the plugin's outputs are larger than 8 MiB" |
| HTTP | 32 requests per execution; 8 MiB per request or reply body; each request at most 60 s | an error the plugin gets back |
| Files | 8 MiB per read or write | an error the plugin gets back |
| Log | 200 lines of at most 2,000 characters | further lines are dropped |
| Plugin file | 32 MiB | it doesn't install |

The time limit uses wasmtime's epoch interruption: a thread ticks every 10 ms, and at each tick the store checks the deadline and whether the run was cancelled. So Stop in the toolbar, and the node's own timeout from its config, also stop a plugin stuck in a loop, within about 10 ms. A trap (a panic, `unreachable`, an out-of-bounds access) fails the node with "the plugin crashed (…)". A value sent to a port the node doesn't have, or one that isn't JSON, fails it too. Each of these fails only that node: with the node's error output on, the error goes there like any other node's.

Plugins run on tokio's blocking threads, so a slow plugin doesn't hold up the async workers that serve the UI and other runs.

## Security model

- **No ambient authority.** The component can call only the four host functions. wasmtime enforces this at link time: a component that imports anything else doesn't instantiate.
- **Network only through connections.** A plugin names a connection, and the user chose which hosts that connection's value may go to when they made it. The host refuses any other host, follows redirects only to allowed hosts, and sets the auth header after the plugin's own headers, so a plugin can't replace it.
- **Secrets stay host-side.** The connection's value is never passed to the guest. It goes in the request's auth header on the host side, and anything the server sends back has it masked as `••••••` before the plugin sees it, so a server that echoes the header can't leak it into the plugin either. Like every resolved secret, it is added to the run's `Redactor`, so the run's events, the trace and the saved record mask it too.
- **Files only under `FsPolicy`**, the same check file nodes use: within the allowed folders after following symlinks, with no `..`.
- **Bounded.** Time, memory, output, request and file sizes are capped as above, and a trap fails the node, never the app.
- **What it doesn't do.** A plugin can still send anything it is given to any host an allowed connection permits, and write anything into the allowed folders. Installing a plugin is trusting it with those, like installing any app. Plugins aren't signed and there is no permission prompt per plugin; see below.

## Tests

`crates/flow-plugins/tests/plugins.rs` runs the checked-in components:

- **`loads_the_example_plugin`**: the descriptor, the `plugin.text-tools.*` kinds and their default configs, next to the built-ins in the registry.
- **`runs_the_example_plugin`**: slug, word count and an error, with the log line.
- **`http_goes_through_a_connection_and_the_secret_stays_host_side`**: a local server echoes the auth header back. The Post text node gets `Bearer ••••••`, and a workflow run through the engine streams events that never contain the value. Requests with no connection, an unknown one, a host the connection doesn't allow, or a `file:` URL fail.
- **`files_stay_inside_the_fs_policy`**: reads and writes inside the sandbox work; paths outside it, `..` and `/etc/hosts` don't.
- **`a_time_limit_stops_an_infinite_loop`**: a 300 ms limit stops a busy loop, and cancelling the run stops it sooner.
- **`misbehaving_plugins_fail_their_node_and_nothing_else`**: a trap, a memory hog, an oversized output and an unknown port each fail the node with a clear error, and the plugin still runs afterwards.
- **`invalid_plugins_are_rejected`**: an invalid descriptor (`bad-descriptor.wasm`) and files that aren't components.
- **`a_plugin_folder_persists_installs_and_lists_failures`**: install, reload, replace, remove, and a broken file listed with its error.

The descriptor rules have unit tests in `src/descriptor.rs`, and the CLI tests cover `plugins install | list | remove` and the example workflow.

## What remains

- **Signing and permissions.** Plugins aren't signed, and installing one grants it every connection by name and the app's file folders. A manifest of the connections and folders a plugin needs, approved at install, would narrow that.
- **Async host calls.** Plugins run synchronously on a blocking thread, and `http-fetch` blocks it. That is simple and safe, but a plugin can't make requests in parallel. wasmtime's async support (and WASI 0.3's async component model) would allow it.
- **More host functions.** No AI calls, no key-value memory, no sub-workflows: plugins can't reach what `NodeDeps` gives built-in nodes beyond HTTP and files. Each would be a new import in the WIT, which stays versioned (`@0.1.0`) so old plugins keep loading.
- **Binary data.** Bodies and files are text (UTF-8, lossily decoded). A `list<u8>` variant would carry bytes.
- **The simulators.** `pnpm dev:ui:sim` has no wasmtime, so Settings → Plugins only explains that plugins need the real backend.
- **A gallery.** Plugins install from a file; there is no registry or update check.
