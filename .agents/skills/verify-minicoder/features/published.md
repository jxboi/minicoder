# Publish and stop a routine

Publish a local webhook workflow, read the resulting revision and run in Live and History, then pause or unpublish it.

## Sub-features

- `publish-revision` creates a revision and shows the trigger in Live.
- `publish-history` ties a real webhook delivery to that revision.
- `publish-stop` stops new deliveries and retains History.

## How to get to it (user POV)

Open **Echo hook** in the sidebar, then **Publish** in the top bar. After publishing, use the same top bar control to open **Live**. Choose **History** there to dock published runs beside the canvas. **Pause**, **Resume**, and **Unpublish** are in **Live**.

## Driving it with the browser and CLI runner

Preconditions: use the [browser with Rust backend](../SKILL.md#browser-with-rust-backend) with its disposable SQLite variant, seed the examples, and reserve a separate free loopback port `15319`.

1. With `map_dir` and `map_cli` from Launch, write runner settings and start the runner in a second terminal (copy the absolute variable values there).

   ```bash
   printf '%s\n' '{"publishedWebhooks":true,"webhookPort":15319}' > "$map_dir/routine-settings.json"
   env -i PATH="$PATH" HOME="$map_dir" TMPDIR="${TMPDIR:-/tmp}" MINICODER_LAUNCH_AGENTS=off \
     "$map_cli" --data-dir "$map_dir" --no-keychain serve --published
   ```

2. In **Echo hook**, open the top bar **Publish**, then choose **Publish** inside the panel. Check **Live** shows revision 1, an active runner, and the published `POST` Webhook endpoint URL with **This computer only** beside the URL (the only local-only warning), **Copy URL** and **Show test request**, without exposing any secret. Expand **Show test request** and check **Copy sample POST** is available. Open **History** and check **No runs yet** before sending.
3. Deliver to the runner, using its loopback port rather than the editor or Vite port.

   ```bash
   curl -fsS --max-time 10 -H 'Content-Type: application/json' \
     -d '{"msg":"map verification"}' http://127.0.0.1:15319/hooks/echo
   ```

   Check the response contains `got map verification` and **History** has a successful `r1` row for `POST /hooks/echo`. Open the row via its **Open this run in Preview** tooltip and check the displayed result. Confirm the docked History stays open across **Editor** and **Preview** and marks the run open in Preview. In the Editor, modify the webhook secret and Display title, reopen **Live**, and select **Review changes** to verify secrets are masked (`set (masked)`) and step/output diffs appear before clicking **Publish r2**. Check that **Active revision** in **Live** shows `r2`.
4. In **Live**, choose **Pause**. Verify **Paused** and **Resume**. Repeat the delivery with `curl -i` in place of `curl -fsS`; confirm HTTP 503 with `Retry-After` and no new History row. Choose **Unpublish**, confirm, and check the top bar returns to **Publish**. Confirm the historical run remains available in Preview and the route no longer accepts the delivery.
5. Save the Live and History evidence and the HTTP statuses. Stop both foreground processes before removing the disposable directory.

## Gotchas

- Use **Echo hook** only. The seed directory also contains schedules and connector examples. Leave their triggers off.
- This recipe uses a foreground runner with OS agents disabled. OS startup and editor-closed native coverage require their own verification.

## Set weekdays and time

1. In a disposable draft, open a **Schedule** node. Set **Repeats** to **Selected weekdays** and choose Tue and Thu. Enter **08:30** in **Time** and **Asia/Singapore** in **Time zone**.
2. Check the Trigger section shows the next run at 08:30 on a selected weekday in Asia/Singapore. Choose **Advanced: cron** to confirm the stored expression is `30 8 * * 2,4`. Publish and check the routine in **Live**.
3. Open a draft with an expression such as `15 */2 * * *`. Confirm the inspector opens the cron editor and preserves the expression when the node is closed and reopened.
