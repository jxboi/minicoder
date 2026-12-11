# Minicoder

Follow the workflow verification instructions in `AGENTS.md`.

## Issues

Every issue carries one difficulty label (`difficulty:easy`, `difficulty:medium`, `difficulty:hard`) and one risk label (`risk:low`, `risk:medium`, `risk:high`). Add both when you file an issue, and when you pick up one that lacks them. Difficulty is how much work the fix takes; risk is how much breaks if the fix is wrong.

- **`risk:low`**: adds something new, or stays in one area (mostly `ui/`, or one crate). Leaves the database schema, the saved-workflow format and the `POST /api/<command>` contract as they are. One commit reverts it.
- **`risk:medium`**: changes behaviour users already rely on, or spans the UI and the Rust backend.
- **`risk:high`**: touches the run engine, triggers, credentials or connectors, writes to external services, or migrations; or the cause is still unknown.

## Pull requests

Every PR includes screenshots and a short video of what it changes, and has Auto-fix turned on.

### Screenshots and video

- For each UI issue fixed, capture at least one new screenshot of the running, fixed application showing the corrected behavior. Embed it in the PR description as described below. Caption it with the issue number and what the screenshot demonstrates. Name the test environment once for the whole set, under the table; name it in a caption only for a shot taken somewhere else. Original issue screenshots document the bug and do not count toward this requirement.
- For a platform-specific UI issue, capture the fix on the affected platform. If capture is blocked, explain why in the PR and explicitly mark visual verification for that issue as pending.
- Use only sanitized test data. Review screenshots, recordings, captions, and logs for private information before publishing.
- Capture what the PR changes or adds: new nodes in the inspector, new Settings panes, a run that uses the feature, and the dark theme when the PR touches the UI.
- Take them from `pnpm dev:ui -- --memory`, the browser preview on the real Rust backend, with an empty database plus the examples in `docs/examples/cli`. Add any other workflows, connections or settings the feature needs through the server's API (`POST /api/<command>`, the same commands as the desktop app; see `docs/PHASE-7-SERVER.md`).
- AI nodes and the copilot need keys there. To show them with no keys or network, use `pnpm dev:ui:sim` instead: the in-browser simulators, seeded through `localStorage` (`minicoder.dev.workflows`) the way `ui/src/lib/ipc.ts` and `ui/src/lib/simulate*.ts` expect. Say in the PR which one each shot comes from. If neither can show the change, capture the desktop app (`pnpm dev`) instead and say so.
- Use a 1440×810 viewport and `deviceScaleFactor: 2`, and save JPEGs at quality about 85. Fit the canvas with the toolbar's **Fit view (F)** button before each shot, and look at every image before using it.
- The video is a 20–40 second walkthrough of the main flow. Save it as an MP4 (H.264, `+faststart`) and a GIF of about 960 px wide at 10 fps, each under about 2 MB.
  - Playwright's `recordVideo` needs its own ffmpeg build, which may be missing. Recording frames with the DevTools screencast (`Page.startScreencast`) and joining them with the system `ffmpeg` works.
- Commit the files to `docs/media/` named after the work, e.g. `p4-01-day-trip.jpg` and `p4-walkthrough.gif`/`.mp4`.
- In the PR description, embed them from `https://raw.githubusercontent.com/jxboi/minicoder/<commit sha>/docs/media/...`, pinned to the commit that added them: the GIF first, a "Full-quality MP4" link to the `blob` URL, then a two-column table of screenshots with a caption under each. PR #14 is the model.
- A PR with nothing to see (docs, CI, a refactor with no UI change) states that a screenshot is not applicable and provides relevant test results or log evidence in place of the media.

### Auto-fix

After opening a PR, turn on Auto-fix for it, so failing CI and review comments are handled until it's merged or closed. In the Claude desktop app, bind the PR to the session if it isn't already (`ccd_pr` `bind_pr`) and turn Auto-fix on with `set_monitor`. Never turn on auto-merge unless asked.

## Builds

Every checkout and worktree on this Mac shares one Cargo build folder, `~/development/.cargo-target/minicoder`, so a build only recompiles what changed instead of every dependency (about 10 minutes against an hour from empty). Two sessions can build in parallel on about 17–20 GB in place of a full folder each.

- Before the first build in a session, check where Cargo will build:
  `cargo metadata --format-version 1 --no-deps | grep -o '"target_directory":"[^"]*"'`
  If it prints this checkout's own `target/`, run every Cargo, `pnpm dev`, `pnpm dev:ui` and `pnpm build` command with `CARGO_TARGET_DIR="$HOME/development/.cargo-target/minicoder"` set, and say so in your report. Never build a separate `target/` from empty.
- Never run `cargo clean`: it empties the shared folder for every session. To free space, run `cargo sweep --time 14`, and only when asked.
- Build the debug profile only. No `--release` builds unless asked: they double the folder's size.
- Two sessions building at once take turns on the folder's lock ("Blocking waiting for file lock"). That's expected; wait for it.
- `pnpm build --debug` builds the desktop app with `minicoder-cli` inside it.
