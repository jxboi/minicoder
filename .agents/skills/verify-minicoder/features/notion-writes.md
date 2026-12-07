# Write to Notion after approval

Show a copy-ready, synthetic Outlook attention digest in Preview. Review the exact Notion destination and content before creating a page, or reject the write.

## Sub-features

- `notion-write-create` creates one child page or database entry after approval.
- `notion-write-update` checks the page revision before changing one property or appending content.
- `notion-write-recover` rejects stale approvals and reconciles an ambiguous create without a second write.

## How to get to it (user POV)

In **Settings → Connections → Connect Notion**, enter a token and select **Allow approved Notion writes** before **Check and save**. Use a Notion integration shared only to the intended target. From the canvas add **Create Notion page** or **Update Notion page**, choose the write-enabled connection, and paste a Notion link or ID under **Notion target**. Select **Resolve**, review the target name, type, and workspace, then select **Use this target**. For database creation, use a database with a single data source or provide the exact data source ID. **Display** exposes **Displayed result** so the digest can render before the Notion step runs.

Open **Preview → Run**, inspect **Waiting for your approval**, and choose **Approve** or **Reject**. The same wait is visible in **Inbox**. Use **History** to open the completed run and inspect the Notion step result in **Run trace**.

## Driving it with the browser and loopback stand-ins

Preconditions: build the CLI and UI following [Launch](../SKILL.md#browser-with-rust-backend). Reserve ports 15717–15719. The server must use a fresh SQLite profile and read the Outlook and Notion APIs from the loopback stand-ins. Start each in its own terminal from the repository root:

```bash
PORT=15718 node scripts/notion-standin.mjs
PORT=15719 node scripts/outlook-attention-standin.mjs
```

In another terminal:

```bash
profile=$(mktemp -d "${TMPDIR:-/tmp}/minicoder-notion-verify.XXXXXX")
env -i HOME="$profile" PATH="$PATH" TMPDIR="${TMPDIR:-/tmp}" \
  MINICODER_LAUNCH_AGENTS=off \
  MINICODER_NOTION_API=http://127.0.0.1:15718/v1 \
  MINICODER_MICROSOFT_LOGIN=http://127.0.0.1:15719/common \
  MINICODER_GRAPH_API=http://127.0.0.1:15719/v1.0 \
  "$CARGO_TARGET_DIR/debug/minicoder-cli" --data-dir "$profile" --no-keychain \
  serve --http 15717 --port 0 --ui dist
```

1. Verify `curl -fsS http://127.0.0.1:15717/api/health`, then run:

   ```bash
   node scripts/verify-notion-writes.mjs http://127.0.0.1:15717 http://127.0.0.1:15718 http://127.0.0.1:15719
   ```

   The script seeds the [synthetic workflow](../../../../docs/examples/verification/notion-attention-digest.json) and uses the real Rust runtime. It asserts zero mutations for a read-only connection, rejection and stale approvals, one create across repeated approval and replay with recomputed content, handling of a 403 and a subsequent approved status change, and recovery of a database entry following a dropped create response. Every Graph request is a read.
2. In the disposable browser context at `http://127.0.0.1:15717`, open **Outlook attention digest → Notion (synthetic)**. In **Editor**, select **Create Notion page**, enter `5ce2251e-c831-4878-9df0-885c5888197c` in **Notion target**, select **Resolve**, confirm **Private digest archive · Page · Acme**, and select **Use this target**. Set **Title** to `Browser verification digest`. Open **Preview**, then use **Run with these inputs (⌘↵)** by tooltip.
3. Expect **Attention digest**, “Release checklist needs a decision”, and **Waiting for your approval** naming **Acme**, **Private digest archive**, and the new title and content. Check `curl -fsS http://127.0.0.1:15718/_standin/writes` before and after **Approve**. Expect exactly one additional mutation and one additional page. Save the Preview screenshot and History outcome.
4. Stop only these three foreground processes, close the browser context, and discard the temporary profile. Keep screenshots and test logs outside the profile.

## Gotchas

- The synthetic Outlook service has no mail mutation routes. Set both Microsoft base URLs and the Notion base URL before starting the CLI.
- Use an isolated on-disk profile so the approval and write journal can persist. The in-browser simulator does not exercise Notion writes.
- One create is allowed per workspace, parent and title, including when replay recomputes the digest content. An identical update returns its stored result. Change the title for a deliberate new digest. An unresolved create or update stays uncertain with no automatic resend.
- A remote edit observed before dispatch invalidates approval. The Notion API does not let MiniCoder make the timestamp check and write atomic.
