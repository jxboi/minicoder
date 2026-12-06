---
name: verify-minicoder
description: Verify MiniCoder through its real CLI or desktop and browser UI. Use for smoke checks, workflow regressions, and recording reproducible proof of what a user sees.
---

# Verify MiniCoder

Read [the feature map](features/README.md) and select the user's entry point. Confirm the expected result against the documented behavior before driving the app.

## Launch

From the repository root, build the debug CLI with the checkout's configured Cargo target. On the development Mac, use the shared target described in `CLAUDE.md`.

```bash
export CARGO_TARGET_DIR="$HOME/development/.cargo-target/minicoder"
cargo build --locked -p minicoder-cli
.agents/skills/verify-minicoder/scripts/greet "$CARGO_TARGET_DIR/debug/minicoder-cli"
```

The helper runs one-shot commands against a fresh temporary SQLite store. Opening the store initializes it. The workflow fixture is loaded from `docs/examples/cli` and its dependency is seeded through `run --with`. On other hosts, use the absolute path to the debug binary reported by the local Cargo configuration. If the configured target is read-only, record the build failure and the provenance of any cached binary used. Treat results from that binary as cached-build coverage.

### Browser with Rust backend

Install dependencies with `pnpm install --frozen-lockfile` and build with `pnpm build:ui`. From the repository root, after building the CLI:

```bash
map_cli="$CARGO_TARGET_DIR/debug/minicoder-cli"
map_dir=$(mktemp -d "${TMPDIR:-/tmp}/minicoder-map.XXXXXX")
env -i PATH="$PATH" HOME="$map_dir" TMPDIR="${TMPDIR:-/tmp}" MINICODER_LAUNCH_AGENTS=off \
  "$map_cli" --memory serve --http 15317 --port 0 --seed docs/examples/cli --ui dist
```

Use a free API port. Open `http://127.0.0.1:15317` in a fresh browser context. For the published-routine recipe, replace `--memory` with `--data-dir "$map_dir" --no-keychain`. For Notion, keep `--memory` and pass the recipe's loopback `MINICODER_NOTION_API` before the executable name in the `env -i` command. The clean environment prevents inherited provider keys from being used.

### Browser simulator

```bash
pnpm install --frozen-lockfile
env -u MINICODER_SERVER -u MINICODER_SERVER_TOKEN \
  pnpm dev:ui:sim --host 127.0.0.1 --port 15320 --strictPort
```

Open `http://127.0.0.1:15320` in a fresh browser context. Simulator workflows live in that context's local storage.

## Doctor

Check the command line, `--version`, the binary checksum, and the Git revision recorded in evidence. The revision identifies the fixture checkout. Identify the binary as a build of that revision only when the build was verified. The first `list` must report an empty workflow store. Stop if the binary or data directory differs from the intended instance.

For the Rust backend, confirm the listening process is the one you launched, check `curl -fsS http://127.0.0.1:15317/api/health`, and verify the sidebar contains the seeded **Greet** and **Shout** without previous run history. For the simulator, confirm the Vite URL and no backend proxy, then open a new blank workflow. Record `git rev-parse HEAD` for either browser entry point.

## Drive

Use the commands in the selected feature page. For the CLI baseline, the helper runs Greet with `--set` and repeats the same input as JSON. A separate `list` checks the workflow added through `--with`.

## Evidence

Keep the helper's printed evidence directory. It contains the commands and exit codes, stdout and stderr for each call, checkout revision, and binary checksum. Use the CLI contract in `docs/PHASE-7-CLI.md` as the source for the expected greeting. Name the entry point and any gaps when reporting. For a graphical recipe, capture the action and visible result with a screenshot and an accessibility snapshot where supported. Follow the repository media instructions for PR evidence.

## Cleanup

The helper removes its temporary store on exit and checks that the command log survives. Confirm the cleanup line and command logs still exist. Close the browser context and stop each foreground service you started with Ctrl+C in its own terminal. After verifying they stopped, remove only the directory created with `mktemp`. Keep proof outside that directory and confirm it is still readable.

## Helpers

- `scripts/greet /absolute/path/to/minicoder-cli` requires Bash, Git, Python 3, and `shasum`. It needs no service credentials or network.
