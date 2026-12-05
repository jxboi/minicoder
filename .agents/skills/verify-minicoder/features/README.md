# MiniCoder verification map

## Baseline preconditions

- Use the MiniCoder checkout under test and a CLI built from it. Record any use of a cached binary.
- Give each run its own data and plugins directories. Leave the keychain and launch agents disabled for the CLI smoke.
- Use the fixtures shipped in `docs/examples/cli` and choose the feature matching the requested entry point.

## Features

- [Run a workflow that calls another workflow](greet.md) covers the real CLI, both input formats, visible output, and the persisted child workflow.

## Coverage gaps

- The native Tauri canvas, desktop sign-in and OS Keychain need an isolated desktop session. See `CLAUDE.md` and `docs/PHASE-7-SERVER.md` for launch options. The browser preview uses the Rust HTTP server, and its results apply to the browser entry point.
- Gmail, Outlook and live AI runs need the documented test accounts or provider fixtures. Read `docs/EMAIL-CONNECTOR-PLAN.md`, `docs/GMAIL-VERIFICATION.md`, or `docs/LIVE-MODEL-CHECKS-PLAN.md` for their preconditions.
- Published routines, webhooks, and the browser and desktop editor have no executable recipe in this initial map.
