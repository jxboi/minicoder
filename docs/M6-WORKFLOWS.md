# M6 workflow examples

These three offline examples exercise the real cron scheduler, loopback webhook server, and native file watcher. Run them from the repository root.

## Run from a terminal

```sh
inbox=$(mktemp -d)
mkdir "$inbox/day-1"
printf 'Inbox: %s\n' "$inbox"
cargo run -p flow-trigger --example m6_workflows -- serve "$inbox"
```

The runner prints the webhook URL and the resolved inbox path, then logs each finished run as JSON. It picks a free port. Leave it running while you try the cases below in another terminal.

## Open in Minicoder

To try the same graphs in the M6 desktop app on macOS, quit Minicoder and run the following with your inbox path. The installer uses the names below and skips any that already exist, preserving edits and run history.

```sh
db="$HOME/Library/Application Support/dev.minicoder.desktop/minicoder.db"
mkdir -p "$(dirname "$db")"
cargo run -p flow-trigger --example m6_workflows -- install "$inbox" "$db"
```

Reopen Minicoder, open the workflow you want to test, and turn on its triggers in the top bar. Open **Live** for the URL, watched folder, or upcoming times. Use **Preview → History** to inspect the finished run and its trigger source. Turn off each workflow's triggers when you're done.

## Shipment Intake

Set `url` to the displayed webhook URL, including `/hooks/m6-shipments`. Send two shipments on either side of the routing decision.

```sh
curl -si "$url?depot=east" \
  -H 'X-Webhook-Secret: m6-demo' -H 'Content-Type: application/json' \
  -d '{"id":"SH-41","weightKg":19.5}'

curl -si "$url?depot=east" \
  -H 'X-Webhook-Secret: m6-demo' -H 'Content-Type: application/json' \
  -d '{"id":"SH-42","weightKg":20}'
```

Both requests return HTTP 200 with a single Display output. The 19.5 kg shipment goes to **Standard handling**, and the 20 kg shipment goes to **Manual handling**. Each result includes the shipment ID, weight, and depot.

Repeat a request without the secret header to get HTTP 401 with no run. With the secret present, send a weight of `0` to get HTTP 500 and a failed run in **Validate shipment**. Press **Run** in the editor to try the preset 20 kg sample without sending an HTTP request.

For the canvas check, drag **Receive and validate** by its title. Its two nodes should move with it. Undo the drag, click **Tidy up**, and check that both frames still enclose their original nodes and the branch wires remain connected. Undo once to restore the original staggered layout.

## Singapore Shift Brief

Within one minute, the schedule fires and shows one **Scheduled shift pulse** with an ISO timestamp ending in `+08:00` and the configured zone `Asia/Singapore`. Inspect that run's trace. The three nodes in the manual handover branch should be skipped. In Preview, enter a different value for `note` and press **Run** to exercise the handover branch.

## Transcript Inbox

Set `inbox` to the path printed at startup. Once the watcher is active, create two matching files and one ignored file in the same burst.

```sh
printf 'WEBVTT\n\n' > "$inbox/session-a.vtt"
printf 'WEBVTT\n\n' > "$inbox/day-1/session-b.vtt"
printf 'notes\n' > "$inbox/day-1/notes.txt"
```

Expect one **New transcripts (2)** result listing both `.vtt` names. The trace contains the two paths and their `create` events. Appending to or deleting either file leaves the run count unchanged. Use fresh filenames when repeating the creation test.
