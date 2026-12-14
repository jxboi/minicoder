# Recover editor and Outlook reply requests

Start in **Workflows**, **New from template**, **Preview → History**, or **Inbox → Draft reply**. A temporary service failure stays visible in the affected section until retry. In the Outlook editor, **Send…** waits for the current text to save, then opens a proposal with the exact recipient and body. Delivery requires **Approve and send**.

## Launch on the Mac

Build the CLI and install frontend dependencies following [Launch and Doctor](../SKILL.md#launch). Use Node 22 and a Playwright installation with Chrome available. Run each foreground service in its own terminal from the repository root. Use absolute paths for the CLI and the mail profile, and reuse those values across terminals.

```bash
# Vite with a fresh in-memory Rust backend for the sidebar, templates and History.
studio_tmp=$(mktemp -d "${TMPDIR:-/tmp}/minicoder-recovery-ui.XXXXXX")
env -i PATH="$PATH" HOME="$studio_tmp" TMPDIR="$studio_tmp" \
  CARGO_TARGET_DIR="$CARGO_TARGET_DIR" MINICODER_LAUNCH_AGENTS=off \
  pnpm dev:ui -- --memory --port 16423

# Loopback-only Outlook service for the second backend.
PORT=16421 node scripts/outlook-send-standin.mjs

# A second isolated Rust backend so the test can seed an Inbox classification.
mail_tmp=$(mktemp -d "${TMPDIR:-/tmp}/minicoder-recovery-mail.XXXXXX")
env -i PATH="$PATH" HOME="$mail_tmp" TMPDIR="$mail_tmp" MINICODER_LAUNCH_AGENTS=off \
  MINICODER_MICROSOFT_LOGIN=http://127.0.0.1:16421/common \
  MINICODER_GRAPH_API=http://127.0.0.1:16421/v1.0 \
  MINICODER_MICROSOFT_CLIENT_ID=standin-client \
  "$CARGO_TARGET_DIR/debug/minicoder-cli" --data-dir "$mail_tmp" --no-keychain \
  serve --http 16425 --port 0 --seed docs/examples/cli

# Vite for that second backend. The first Vite URL is printed by pnpm dev:ui.
MINICODER_SERVER=http://127.0.0.1:16425 pnpm exec vite --host 127.0.0.1 --port 16424 --strictPort
```

Check `/api/health` through both Vite URLs. Confirm both listening Rust processes are the ones you just launched. Run the browser regression with the correct first Vite port and absolute path to the disposable mail database.

```bash
QA_UI=http://127.0.0.1:5173 QA_MAIL_UI=http://127.0.0.1:16424 \
QA_OUTLOOK=http://127.0.0.1:16421 QA_MAIL_DATABASE="$mail_tmp/minicoder.db" \
QA_EVIDENCE=/absolute/path/to/evidence QA_RECORD=1 \
PLAYWRIGHT_MODULE=/absolute/path/to/playwright \
node ui/tests/macbook-recovery.browser.cjs
```

## Checks

| Entry point | Expected result |
| --- | --- |
| Workflows | Make the first `workflow_list` return HTTP 503. The sidebar shows a persistent error. **Retry** restores Greet and Shout without creating a workflow or reloading the app. Chat stays visible. Check that the successful `workflow_load` response contains the remembered Greet ID. |
| New from template | Make the first `template_list` return HTTP 503. The gallery shows the error. **Retry** restores the templates. Reopening a failed gallery can also fetch again. |
| What needs a reply? | The card shows **Uses an AI provider**. In an unconfigured workspace, the new workflow checklist has **Open AI settings**, the Outlook connection, and **Also read message text**. Morning mail asks for the Outlook connection alone. |
| Shout → Preview → History | Run Shout first so History contains a stored run. Keep `run_list` unavailable across reload and background refreshes. From Chat, reopen Shout and choose **Preview**. When the History error appears, restore the service and choose **Retry**. The stored run reappears in the same window. |
| Inbox → Draft reply | Make `reply_draft` return a structured HTTP 503. The loading indicator gives way to a readable error. **Close** dismisses the panel, and **Retry** opens the editor after the service recovers. |
| Reply text → Send… | Fail saves first and check no proposal or delivery occurred. Hold a save in flight, edit again, and click **Send…** once. **Preparing approval…** stays visible until the latest text is saved. The resulting approval card shows those edits. The stand-in has zero sends before **Approve and send** and exactly one afterward with the approved text. |

The script signs in only through the loopback stand-in and inserts a single synthetic classification into the disposable mail database. MiniCoder uses its real reply and outbox commands from that point. The browser does not verify mail classification, native macOS windows, Keychain, launchd, or a live Outlook account.

Save the screenshots, accessibility snapshots, build revision, CLI checksum, and optional recording outside the profiles. Stop the services, restart the stand-in for each run, and remove only the temporary profiles created here.
