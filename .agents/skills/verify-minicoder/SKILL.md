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

## Doctor

Check the command line, `--version`, the binary checksum, and the Git revision recorded in evidence. The revision identifies the fixture checkout. Identify the binary as a build of that revision only when the build was verified. The first `list` must report an empty workflow store. Stop if the binary or data directory differs from the intended instance.

## Drive

Use the commands in the selected feature page. For the CLI baseline, the helper runs Greet with `--set` and repeats the same input as JSON. A separate `list` checks the workflow added through `--with`.

## Evidence

Keep the helper's printed evidence directory. It contains the commands and exit codes, stdout and stderr for each call, checkout revision, and binary checksum. Use the CLI contract in `docs/PHASE-7-CLI.md` as the source for the expected greeting. Name the entry point and any gaps when reporting. For a graphical recipe, capture the action and visible result with a screenshot and an accessibility snapshot where supported.

## Cleanup

The helper removes its temporary store on exit and checks that the command log survives. Confirm the cleanup line and command logs still exist. When extending coverage to the browser or desktop, stop only processes started for the run and keep proof outside the disposable data folder.

## Helpers

- `scripts/greet /absolute/path/to/minicoder-cli` requires Bash, Git, Python 3, and `shasum`. It needs no service credentials or network.
