// Run against a fresh disposable Rust backend, foreground runner, and loopback Outlook/Notion stand-ins.
// Verifies #231, #234, #235, #237, #241, #243, #245, #246 in real Chrome and captures media.
// Usage: node ui/tests/medium-feedback-231-246.browser.cjs BASE_URL RUNNER_URL NOTION_URL OUTLOOK_URL MEDIA_DIR [FRAMES_DIR]
const assert = require("node:assert/strict");
const { readFile, writeFile, mkdir } = require("node:fs/promises");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [base, runner, notion, outlook, mediaDir, framesDir] = process.argv.slice(2);
for (const u of [base, runner, notion, outlook]) {
  assert.equal(new URL(u).hostname, "127.0.0.1", `Expected loopback URL: ${u}`);
}

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function api(command, body = {}, expected = true) {
  const response = await fetch(`${base}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const text = await response.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = text;
  }
  assert.equal(response.ok, expected, `${command} (${response.status}): ${text}`);
  return data;
}

async function setupStandins() {
  const signIn = await api("outlook_connect", { clientId: "synthetic-client" });
  const landing = await fetch(signIn.url);
  assert.ok(landing.ok, "Synthetic Outlook sign-in should succeed");
  await api("outlook_connect_wait", { id: signIn.id });
  await api("notion_connect", { token: "ntn_demo_token", approvedWrites: true });

  const fixturePath = join(__dirname, "../../docs/examples/verification/notion-attention-digest.json");
  const fixture = JSON.parse(await readFile(fixturePath, "utf8"));
  const created = await api("workflow_create", { name: fixture.name });
  fixture.id = created.id;
  await api("workflow_save", { workflow: fixture });
  return fixture.id;
}

async function verify() {
  if (mediaDir) await mkdir(mediaDir, { recursive: true });
  if (framesDir) await mkdir(framesDir, { recursive: true });

  const notionWfId = await setupStandins();
  const browser = await chromium.launch(
    process.env.PLAYWRIGHT_BROWSERS_PATH ? { args: ["--disable-gpu"] } : { channel: "chrome" },
  );

  const context = await browser.newContext({
    viewport: { width: 1440, height: 810 },
    deviceScaleFactor: 2,
    locale: "en-GB",
  });
  const page = await context.newPage();
  page.setDefaultTimeout(18000);

  const cdp = framesDir ? await context.newCDPSession(page) : null;
  const frames = [];
  if (cdp) {
    cdp.on("Page.screencastFrame", async (ev) => {
      const idx = frames.length;
      const file = join(framesDir, `frame-${String(idx).padStart(5, "0")}.jpg`);
      const ts = ev.metadata?.timestamp ?? Date.now() / 1000;
      frames.push({ file, ts });
      await writeFile(file, Buffer.from(ev.data, "base64"));
      await cdp.send("Page.screencastFrameAck", { sessionId: ev.sessionId }).catch(() => {});
    });
    await cdp.send("Page.startScreencast", { format: "jpeg", quality: 90, everyNthFrame: 1 });
  }

  const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
  const tab = (name, scope = page) => scope.getByRole("tab", { name, exact: typeof name === "string" });

  const fitIfCanvas = async (target = page) => {
    const overlay = await target.locator("dialog[open], .routine-popover, .copilot-dock").count();
    const fit = target.getByTitle("Fit view (F)", { exact: true });
    if (!overlay && (await fit.isVisible().catch(() => false))) {
      await fit.click();
      await pause(280);
    }
  };

  const showAllNodes = async () => {
    const zOut = page.getByTitle("Zoom out", { exact: true });
    if (await zOut.isVisible().catch(() => false)) {
      await zOut.click();
      await pause(180);
      await zOut.click();
      await pause(180);
    }
    await fitIfCanvas();
  };

  const shot = async (filename, target = page, dwellMs = 1100) => {
    await fitIfCanvas(target);
    if (framesDir) await pause(dwellMs);
    if (mediaDir) {
      await target.screenshot({
        path: join(mediaDir, filename),
        type: "jpeg",
        quality: 85,
        animations: "disabled",
      });
    }
  };

  try {
    await page.goto(base);
    await button("Greet").waitFor();

    // #234: New from template search + category + No setup needed filter
    await page.getByTitle("New from template", { exact: true }).click();
    const templateDialog = page.getByRole("dialog", { name: "New from template" });
    await templateDialog.waitFor();
    await templateDialog.locator("[data-template-category='forms']").click();
    await templateDialog.locator("[data-template-no-setup]").click();
    await templateDialog.locator("[data-template-search]").fill("workshop");
    const workshopCard = templateDialog.locator('[data-template="workshop-signup"]');
    await workshopCard.waitFor();
    await workshopCard.getByText("Needs nothing to set up", { exact: true }).waitFor();
    assert.equal(await templateDialog.locator("[data-template]").count(), 1);
    await shot("m234-template-filter.jpg");
    await templateDialog.locator("[data-template-clear]").click();
    await page.keyboard.press("Escape");
    await templateDialog.waitFor({ state: "hidden" });
    console.log("PASS #234");

    // #235: Events shows No sign-up form linked separately from Registration, offers Create sign-up form preselected
    await button("Events").click();
    await button("New event").first().click();
    await page.getByLabel("Name", { exact: true }).fill("Autumn Symposium");
    await button("Create").click();
    await page.getByText("Taking sign-ups", { exact: true }).waitFor();
    const linkedFormsBox = page.locator("[data-event-forms]");
    await linkedFormsBox.waitFor();
    await linkedFormsBox.getByText(/No sign-up form is linked/).waitFor();
    await shot("m235-event-linked-forms.jpg");

    await linkedFormsBox.locator("[data-create-signup-form]").click();
    const appGallery = page.getByRole("dialog", { name: "New mini app" });
    await appGallery.waitFor();
    const pickedEventVal = await appGallery.getByLabel(/Which event is it for/).evaluate((el) => el.value);
    assert.ok(pickedEventVal, "Expected Event sign-up creation to preselect the saved event");
    await shot("m235-event-form-preselected.jpg");
    await appGallery.locator("[data-gallery-create]").click();
    await appGallery.waitFor({ state: "hidden" });

    // Verify Organizer contact field on the new Mini App's Settings (#246 organizer setting)
    await tab("Settings").click();
    const contactInput = page.getByLabel("Organizer contact");
    await contactInput.fill("organizers@example.org");
    await button("Save").click();

    // Return to Events and verify the linked form appears as Draft and opens in Mini Apps
    await button("Events").click();
    await page.locator("nav[aria-label='Events']").getByRole("button", { name: /Autumn Symposium/ }).click();
    const linkedFormBtn = page.locator("[data-open-linked-form]").first();
    await linkedFormBtn.waitFor();
    await linkedFormBtn.getByText("Draft", { exact: true }).waitFor();
    await linkedFormBtn.click();
    await tab("Fields").waitFor();
    console.log("PASS #235");

    // #237 & #245: Published Webhook endpoint card in Live + Review changes summary before republishing
    await page.locator("nav[aria-label='Workflows']").getByRole("button", { name: "Echo hook", exact: true }).click();
    await page.locator('.react-flow__node[data-id="hook"]').waitFor();
    await pause(450);
    await showAllNodes();
    await page.locator(".routine-button").click();
    await page.locator(".routine-popover").getByRole("button", { name: "Publish", exact: true }).click();
    const webhooksBox = page.locator("[data-live-webhooks]");
    await webhooksBox.waitFor();
    await webhooksBox.getByText("POST", { exact: true }).waitFor();
    await webhooksBox.locator("[data-local-only-badge]").waitFor();
    await webhooksBox.locator("[data-copy-webhook-url]").waitFor();
    await webhooksBox.locator("[data-copy-webhook-sample]").waitFor();
    await webhooksBox.locator("[data-webhook-local-note]").waitFor();
    const hookUrl = await webhooksBox.locator("[data-webhook-endpoint] code").first().innerText();
    await shot("m237-live-webhook-endpoint.jpg");

    const hookResp = await fetch(hookUrl, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ msg: "live-webhook-check" }),
    });
    assert.equal(hookResp.status, 200);
    const hookText = await hookResp.text();
    assert.ok(hookText.includes("got live-webhook-check"), hookText);

    // Close popover, modify the draft (set Webhook secret + Display title) so secrets are masked in Review changes
    await page.keyboard.press("Escape");
    await page.locator(".routine-popover").waitFor({ state: "hidden" });
    await page.locator('.react-flow__node[data-id="hook"]').click();
    await page.getByLabel(/Shared secret/).fill("whsec_live_super_secret");
    await showAllNodes();
    await page.locator('.react-flow__node[data-id="show"]').waitFor();
    await page.locator('.react-flow__node[data-id="show"]').click();
    await page.getByLabel("Title", { exact: true }).fill("Echo confirmation");
    await fitIfCanvas();

    await page.locator(".routine-button").click();
    const reviewBtn = page.locator("[data-review-changes]");
    await reviewBtn.waitFor();
    await reviewBtn.click();
    const reviewPanel = page.locator("[data-review-changes-panel]");
    await reviewPanel.waitFor();
    const reviewText = await reviewPanel.innerText();
    assert.ok(!reviewText.includes("whsec_live_super_secret"), "Review panel must mask webhook secret");
    assert.ok(reviewText.includes("set (masked)"), `Expected masked secret diff in: ${reviewText}`);
    assert.ok(reviewText.includes("Echo confirmation"), `Expected updated Display title in: ${reviewText}`);
    await shot("m245-review-changes-live.jpg");
    await page.locator("[data-publish-next]").click();
    await page.locator(".routine-button").getByText("r2", { exact: true }).waitFor();
    await page.keyboard.press("Escape");
    console.log("PASS #237 & #245");

    // #246: Published Form failure with Respond: With the result hides confirmation, avoids resubmit, shows ref & contact
    const failWfCreated = await api("workflow_create", { name: "Workshop Failure Check" });
    await api("workflow_save", {
      workflow: {
        id: failWfCreated.id,
        name: "Workshop Failure Check",
        nodes: [
          {
            id: "f1",
            kind: "trigger.form",
            label: "Registration",
            position: { x: 0, y: 0 },
            config: {
              title: "Workshop Registration",
              path: "guest-check",
              respond: "with the result",
              contact: "events@example.org",
              fields: [{ name: "name", label: "Your name", type: "text", required: true }],
            },
          },
          {
            id: "c1",
            kind: "logic.code",
            label: "Reserve seat",
            position: { x: 260, y: 0 },
            config: { script: 'throw "sqlite internal path /tmp/secret.db"' },
          },
          {
            id: "d1",
            kind: "output.display",
            label: "Confirmation",
            position: { x: 520, y: 0 },
            config: { title: "Confirmed" },
          },
        ],
        edges: [
          { id: "e1", source: "f1", sourcePort: "out", target: "c1", targetPort: "in" },
          { id: "e2", source: "c1", sourcePort: "out", target: "d1", targetPort: "in" },
        ],
      },
    });
    await api("routine_publish", { workflowId: failWfCreated.id });

    const formUrl = `${runner}/forms/guest-check`;
    // Poll briefly until foreground runner picks up the new form route
    let formReady = false;
    for (let i = 0; i < 30; i++) {
      const checkResp = await fetch(formUrl);
      if (checkResp.status === 200) {
        formReady = true;
        break;
      }
      await pause(200);
    }
    assert.ok(formReady, `Runner form route did not become ready at ${formUrl}`);

    await page.goto(formUrl);
    await page.getByLabel(/Your name/).fill("Guest Visitor");
    await page.getByRole("button", { name: /Submit|Send/i }).click();
    await page.getByText(/no result or booking was confirmed/i).waitFor();
    const failureHtml = await page.content();
    assert.ok(failureHtml.includes("Reference: run"), "Expected run reference");
    assert.ok(failureHtml.includes("mailto:events@example.org"), "Expected clickable organizer email contact");
    assert.ok(failureHtml.includes("do not submit the form again"), "Expected explicit no-resubmit guidance");
    assert.ok(!failureHtml.includes("Send another response"), "Must not offer Send another response after failure");
    assert.ok(!failureHtml.includes("/tmp/secret.db"), "Must not expose raw internal error");
    await shot("m246-guest-failure-guidance.jpg");

    await page.goto(base);
    await button("Greet").waitFor();
    console.log("PASS #246");

    // #243: Edit test in place, preserve original redactions, show Changes list, save & auto-rerun
    await page.locator("nav[aria-label='Workflows']").getByRole("button", { name: "Shout", exact: true }).click();
    await page.locator('.react-flow__node[data-id="upper"]').waitFor();
    await pause(450);
    await fitIfCanvas();
    await button("Preview").click();
    await page.getByRole("textbox", { name: /^Text/ }).fill("Maya");
    const runBtn = page.getByTitle("Run with these inputs (⌘↵)", { exact: true });
    await runBtn.click();
    await page.getByText("MAYA!", { exact: true }).waitFor();

    const firstShoutRow = page.locator(".history-row").first();
    await firstShoutRow.hover();
    await firstShoutRow.getByTitle("Review run for a saved test", { exact: true }).click();
    await button("Save as test").click();
    const saveDialog = page.getByRole("dialog", { name: "Save as test" });
    await saveDialog.waitFor();
    await saveDialog.getByLabel("Name", { exact: true }).fill("Wrong test label");
    await saveDialog.getByRole("button", { name: "Save test", exact: true }).click();
    await saveDialog.waitFor({ state: "hidden" });

    const editTestBtn = page.locator("[data-edit-test]").first();
    await editTestBtn.waitFor();
    await editTestBtn.scrollIntoViewIfNeeded();
    await page.locator(".test-row").first().hover();
    await editTestBtn.click();
    const editDialog = page.getByRole("dialog", { name: "Edit test" });
    await editDialog.waitFor();
    await editDialog.locator("#edit-test-name").fill("Shout Ada verified");
    await editDialog.getByLabel("Input /text").fill("Ada");
    await editDialog.getByLabel("Expected output for Shouted").fill("ADA!");
    await editDialog.locator("[data-edit-test-changes]").waitFor();
    await shot("m243-edit-test-dialog.jpg");

    await editDialog.locator("[data-save-edited-test]").click();
    await editDialog.waitFor({ state: "hidden" });
    await page.getByText("1 passed", { exact: true }).waitFor();
    const savedTests = await api("test_list", { workflowId: "cli-shout" });
    assert.equal(savedTests.length, 1, "Edit test must update in place");
    assert.equal(savedTests[0].name, "Shout Ada verified");
    assert.equal(savedTests[0].input.text, "Ada");
    assert.equal((await api("run_list", { workflowId: "cli-shout" })).length, 1, "Saving & running tests must not add History");
    await shot("m243-edited-test-passed.jpg");

    // Verify original redactions stay locked and preserved across edits
    const redactedCase = await api("test_save", {
      case: {
        workflowId: "cli-shout",
        name: "Redacted check",
        triggerNode: "start",
        input: { text: "Ada", apiKey: "secret-123" },
        redact: ["/apiKey"],
        expectations: [{ kind: "shown", node: "show", title: "Shouted", value: "ADA!" }],
      },
    });
    await page.reload();
    await page.locator("nav[aria-label='Workflows']").getByRole("button", { name: "Shout", exact: true }).click();
    await button("Preview").click();
    await page.locator(`[data-edit-test="${redactedCase.id}"]`).click();
    await editDialog.waitFor();
    await editDialog.locator(".test-value", { hasText: "[redacted]" }).waitFor();
    await editDialog.locator("#edit-test-name").fill("Redacted check verified");
    await editDialog.locator("[data-save-edited-test]").click();
    await editDialog.waitFor({ state: "hidden" });
    const afterTests = await api("test_list", { workflowId: "cli-shout" });
    const editedRedacted = afterTests.find((t) => t.id === redactedCase.id);
    assert.equal(editedRedacted.name, "Redacted check verified");
    assert.deepEqual(editedRedacted.redacted, ["/apiKey"], "Original redaction must be preserved");
    assert.equal(editedRedacted.input.apiKey, "[redacted]");
    await api("test_delete", { testId: redactedCase.id });
    console.log("PASS #243");

    // #241: History status filters & search preserve original #N run numbers
    const shoutWf = await api("workflow_load", { id: "cli-shout" });
    const upperNode = shoutWf.nodes.find((n) => n.id === "upper");
    const origScript = upperNode.config.script;
    // Run #2: failing run (wait until failed before restoring and reloading History)
    upperNode.config.script = 'throw "Invalid upper case payload"';
    await api("workflow_save", { workflow: shoutWf });
    const failedRunId = await api("run_workflow", { workflowId: "cli-shout", input: { text: "bad-input" } });
    for (let i = 0; i < 40; i++) {
      const rec = await api("run_load", { id: failedRunId });
      if (rec.status === "failed") break;
      await pause(100);
    }
    // Restore and Run #3: passing run
    upperNode.config.script = origScript;
    await api("workflow_save", { workflow: shoutWf });
    await page.reload();
    await page.locator("nav[aria-label='Workflows']").getByRole("button", { name: "Shout", exact: true }).click();
    await button("Preview").click();
    await page.getByRole("textbox", { name: /^Text/ }).fill("Noah");
    await page.getByTitle("Run with these inputs (⌘↵)", { exact: true }).click();
    await page.getByText("NOAH!", { exact: true }).waitFor();

    await page.locator('[data-history-filter="failed"]').click();
    await page.locator('[data-history-search]').fill("bad-input");
    const historySection = page.locator("section", { has: page.locator("[data-history-filters]") });
    const filteredRows = historySection.locator(".history-row");
    assert.equal(await filteredRows.count(), 1);
    const filteredText = await filteredRows.first().innerText();
    assert.ok(filteredText.includes("#2"), `Expected original run #2 in filtered row, got: ${filteredText}`);
    await historySection.getByText("1/3", { exact: true }).waitFor();
    await shot("m241-history-filter-failed.jpg");
    await page.locator('[data-history-search]').fill("");
    await page.locator('[data-history-filter="all"]').click();
    console.log("PASS #241");

    // #231: Separate Notion approval outcomes in Preview and History (+ Dark theme shot)
    await button("Editor").click();
    await page.locator("nav[aria-label='Workflows']").getByRole("button", { name: "Outlook attention digest → Notion (synthetic)", exact: true }).click();
    await page.locator('.react-flow__node[data-id="manual"]').waitFor();
    await pause(450);
    await showAllNodes();
    await page.locator('.react-flow__node[data-id="notion"]').waitFor();
    await button("Preview").click();

    // Run 1: Reject -> Succeeded + Rejected · nothing was written
    await page.getByTitle("Run with these inputs (⌘↵)", { exact: true }).click();
    await button("Reject").waitFor();
    await button("Reject").click();
    await page.locator("[data-run-outcome]").getByText("Rejected · nothing was written").waitFor();
    const row1 = historySection.locator(".history-row").first();
    await row1.getByText("Rejected · nothing was written").waitFor();
    await shot("m231-notion-outcome-rejected.jpg");

    // Switch to Dark theme, run Approve -> Succeeded + Approved · Notion page created,
    // then update page title in Editor + set standin 403 -> Failed + Approved · write failed
    await page.getByTitle("Dark", { exact: true }).click();
    await page.getByTitle("Run with these inputs (⌘↵)", { exact: true }).click();
    await button("Approve and create page").waitFor();
    await button("Approve and create page").click();
    await page.locator("[data-run-outcome]").getByText("Approved · Notion page created").waitFor();

    await button("Editor").click();
    await showAllNodes();
    await page.locator('.react-flow__node[data-id="notion"]').waitFor();
    await page.locator('.react-flow__node[data-id="notion"]').click();
    await page.getByLabel("Title", { exact: true }).fill("Release digest #2");
    await button("Preview").click();
    const permOff = await fetch(`${notion}/_standin/write-permission?enabled=false`, { method: "POST" });
    assert.ok(permOff.ok);
    await page.getByTitle("Run with these inputs (⌘↵)", { exact: true }).click();
    await button("Approve and create page").waitFor();
    await button("Approve and create page").click();
    await page.locator("[data-run-outcome]").getByText("Approved · write failed").waitFor();
    await historySection.locator(".history-row").first().getByText("Approved · write failed").waitFor();
    await historySection.locator(".history-row").nth(1).getByText("Approved · Notion page created").waitFor();
    await historySection.locator(".history-row").nth(2).getByText("Rejected · nothing was written").waitFor();
    await shot("m231-notion-outcome-dark.jpg", page, 1400);
    console.log("PASS #231");

    // Stop screencast and write frames.ffconcat
    if (cdp && framesDir && frames.length > 0) {
      await pause(800);
      await cdp.send("Page.stopScreencast").catch(() => {});
      const lines = ["ffconcat version 1.0"];
      for (let i = 0; i < frames.length; i++) {
        const cur = frames[i];
        const nextTs = i + 1 < frames.length ? frames[i + 1].ts : cur.ts + 1.2;
        const dur = Math.min(2.2, Math.max(0.04, nextTs - cur.ts));
        lines.push(`file '${cur.file}'`);
        lines.push(`duration ${dur.toFixed(4)}`);
      }
      lines.push(`file '${frames[frames.length - 1].file}'`);
      await writeFile(join(framesDir, "frames.ffconcat"), lines.join("\n"));
      const total = frames.reduce(
        (acc, f, idx) => acc + Math.min(2.2, Math.max(0.04, (idx + 1 < frames.length ? frames[idx + 1].ts : f.ts + 1.2) - f.ts)),
        0,
      );
      console.log(`Recorded ${frames.length} screencast frames (~${total.toFixed(1)}s)`);
    }
  } finally {
    await context.close();
    await browser.close();
  }
}

verify().catch((err) => {
  console.error(err);
  process.exit(1);
});
