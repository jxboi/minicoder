# Connect and recover a read-only Notion workflow

Set up a mock Notion connection, pick a shared database, and recover from loss of read access.

## Sub-features

- `notion-connect` accepts a valid integration token and identifies its workspace.
- `notion-refresh` picks up a newly shared database.
- `notion-recovery` shows a failure when access is removed and reads again after access returns.

## How to get to it (user POV)

In **Editor**, select **Catch up on Notion** (a **Read Notion database** step) in **What changed in Notion?**. With no connection selected, use **Connect Notion** directly under Database.

## Driving it with the browser and local Notion API

Preconditions: start `PORT=15318 node scripts/notion-standin.mjs` in its own terminal. Start the [Rust-backed browser](../SKILL.md#browser-with-rust-backend) with `MINICODER_NOTION_API=http://127.0.0.1:15318/v1`. Keep the example unpublished and all triggers off.

0. Open **Settings → Connections**. The intro is one short, app-level paragraph, and **Connect an app** (Outlook, Gmail, Notion) comes before anything about HTTP. The `{{ secrets.name }}` syntax, the HTTP node's Auth field and the allowed-hosts rule appear only under **Custom API connection (advanced)** (#406; [browser regression](../../../../ui/tests/connections-intro-406.browser.cjs)).
1. Under **Connect Notion**, verify the instructions show the **API token** connection option, where to share via **Actions → More → Connections**, and the two write privileges to disable. Fill **Token** with a fake invalid value and click **Check and save**. Check that the form reports a failure and no connection appears. Retry with the stand-in token `ntn_demo_token`. Check that **Acme** is selected in the node and **Use Customer Feedback** is available. Confirm the inline form has read-only instructions.
2. Only **Customer Feedback** starts shared. Choose **Use Customer Feedback** and confirm the selected database is displayed. Open the database choices if needed. Use these stand-in commands, then **Refresh databases** after each. Check the empty state after unsharing, then select **Customer Feedback** after sharing again.

   ```bash
   map_source=2f1e9c4a-0b7d-4c1e-9a55-3d2b8e6f7a10
   curl -fsS -X POST "http://127.0.0.1:15318/_standin/unshare?id=$map_source"
   # Click Refresh databases and inspect the empty state before continuing.
   curl -fsS -X POST "http://127.0.0.1:15318/_standin/share?id=$map_source"
   ```

3. Open **Preview** and **Run** with the sample trigger. Confirm a successful result with synthetic changes. Unshare again and run without changing the database selection. Check the failed run and the read-access error. Share again, run, and check the new success and that the failed run remains visible in History.
4. For background catch-up and Inbox recovery, run the existing synthetic integration tests. They exercise a separate service-level entry point, including failure without checkpoint advancement, catch-up of edits and archives, and duplicate-alert suppression.

   ```bash
   cargo test --locked -p flow-app --test notion --test notion_catch_up --test notion_review
   ```

Capture picker and run evidence without the token field. Stop both foreground services and close the browser context. Restarting the stand-in restores its initial sample data.

## Gotchas

- Preview alone does not advance the published checkpoint. The integration test controls time to exercise daily archive reconciliation.
- The fixture checks read behavior against a loopback stand-in. Native Keychain and signed launchd behavior require a separate isolated macOS run.
