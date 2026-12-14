// Run against a fresh disposable Rust backend seeded with docs/examples/cli:
//   minicoder-cli --memory serve --http PORT --port 0 --seed docs/examples/cli --ui dist
// Usage: node ui/tests/open-issues-275-325.browser.cjs UI_URL EVIDENCE_DIR [ONLY]
// Set PLAYWRIGHT_MODULE to the installed playwright package if needed,
// COLOR_SCHEME=dark for dark-theme shots, and SCREENCAST_DIR to save
// DevTools screencast frames for the walkthrough video.
const assert = require("node:assert/strict");
const { mkdir, writeFile } = require("node:fs/promises");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [base, evidence, only] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");
const want = (issue) => !only || only.split(",").includes(String(issue));

async function api(command, data = {}) {
  const response = await fetch(`${base}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(data),
  });
  const text = await response.text();
  assert.ok(response.ok, `${command}: ${text}`);
  return text ? JSON.parse(text) : null;
}

const future = (days) => new Date(Date.now() + days * 86400000).toISOString().slice(0, 16);

async function verify() {
  await mkdir(evidence, { recursive: true });
  const browser = await chromium.launch({ args: ["--disable-gpu"] });
  const context = await browser.newContext({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2, locale: "en-GB", colorScheme: process.env.COLOR_SCHEME === "dark" ? "dark" : "light" });
  const page = await context.newPage();
  const frames = process.env.SCREENCAST_DIR;
  if (frames) {
    await mkdir(frames, { recursive: true });
    const cdp = await context.newCDPSession(page);
    let n = 0;
    cdp.on("Page.screencastFrame", async ({ data, sessionId, metadata }) => {
      const name = `${String(n++).padStart(5, "0")}-${Math.round(metadata.timestamp * 1000)}.jpg`;
      await writeFile(join(frames, name), Buffer.from(data, "base64"));
      await cdp.send("Page.screencastFrameAck", { sessionId }).catch(() => {});
    });
    await cdp.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
  }
  page.setDefaultTimeout(12000);
  const button = (name, target = page) => target.getByRole("button", { name, exact: true });
  const tab = (name) => page.getByRole("tab", { name });
  const shot = async (name, { fit: fitFirst = true } = {}) => {
    const fit = page.getByTitle("Fit view (F)", { exact: true });
    if (fitFirst && !(await page.locator("dialog[open]").count()) && await fit.isVisible().catch(() => false)) {
      await fit.click();
      await page.waitForTimeout(300);
    }
    // Screenshots interrupt the screencast, so a recording holds on each state instead.
    if (frames) await page.waitForTimeout(1500);
    else await page.screenshot({ path: join(evidence, `${name}.jpg`), quality: 85, type: "jpeg", animations: "disabled" });
  };
  const workflow = (name) => page.getByRole("navigation", { name: "Workflows", exact: true }).getByRole("button", { name, exact: true });
  async function openApp(name) {
    await button("Mini apps").click();
    await page.getByRole("navigation", { name: "Mini apps" }).getByRole("button", { name: new RegExp(`^${name}`) }).click();
  }

  try {
    await page.goto(base);
    await workflow("Shout").waitFor();

    if (want(321)) {
      // Before any event exists: an RSVP form with no event linked.
      const rsvp = await api("mini_app_save", { app: {
        name: "Evening Makers RSVP",
        fields: [
          { name: "name", label: "Name", type: "text", required: true },
          { name: "session", label: "Event", type: "event", required: true },
        ],
        settings: { event: { mode: "guest_picks", eventIds: [], whenFull: "tell" } },
      } });
      await api("mini_app_publish", { id: rsvp.id, published: true });
      await page.reload();
      await openApp(rsvp.name);
      await tab("Share").click();
      await page.locator("[data-share-not-ready]").getByText("Not ready for guests").waitFor();
      await button("Create an event").waitFor();
      await shot("i321-not-ready-for-guests");
      console.log("PASS #321 Share leads with Not ready for guests");
    }

    if (want(275) || want(320)) {
      const contact = await api("mini_app_save", { app: {
        name: "Contact Follow-up",
        fields: [
          { name: "name", label: "Name", type: "text", required: true },
          { name: "email", label: "Email", type: "email", required: true },
        ],
        settings: {},
      } });
      await page.reload();
      await openApp(contact.name);
      if (want(275)) {
        await button("Test form").first().click();
        const panel = page.getByRole("complementary", { name: "Test form" });
        await panel.getByLabel("Name").fill("Morgan Practice");
        await panel.getByLabel("Email").fill("morgan@example.test");
        assert.match(await button("Check answers", panel).getAttribute("class"), /btn-primary/);
        assert.doesNotMatch(await button("Save practice submission", panel).getAttribute("class"), /btn-primary/);
        await button("Check answers", panel).click();
        await panel.getByText("The answers look good. Nothing was saved.").waitFor();
        await shot("i275-check-answers-primary");
        await button("Close", panel).click().catch(() => panel.getByTitle("Close").click());
        console.log("PASS #275 the no-save check is the primary action");
      }
      if (want(320)) {
        await api("mini_app_publish", { id: contact.id, published: true });
        await api("mini_app_publish", { id: contact.id, published: false });
        await page.reload();
        await openApp(contact.name);
        await tab("Share").click();
        // #396: the link shows once Share knows who it is for.
        await page.getByRole("radio", { name: /^Just me/ }).click();
        await page.locator("[data-share-inactive-tag]").waitFor();
        assert.equal(await button("Copy link").count(), 0);
        await page.getByText("Preview the inactive page").waitFor();
        await shot("i320-inactive-link");
        console.log("PASS #320 the unpublished link is marked inactive without Copy link");
      }
    }

    if (want(317)) {
      const friday = await api("event_save", { event: { name: "Friday Ceramic Studio", starts: future(10), ends: future(11), timeZone: "UTC", quota: 12 } });
      const ceramic = await api("mini_app_save", { app: {
        name: "Ceramic Studio signup",
        fields: [{ name: "name", label: "Name", type: "text", required: true }],
        settings: {},
      } });
      await page.reload();
      await button("Events").click();
      await page.getByText(friday.name, { exact: true }).first().click();
      await button("Link existing form").click();
      const dialog = page.getByRole("dialog", { name: "Link existing form" });
      await dialog.locator("[data-link-form-pick]").selectOption(ceramic.id);
      await dialog.getByText(/Every sign-up on this form will be for this event/).waitFor();
      await shot("i317-link-existing-form");
      await button("Link form", dialog).click();
      await page.locator(`[data-open-linked-form="${ceramic.id}"]`).waitFor();
      const saved = await api("mini_app_get", { id: ceramic.id });
      assert.equal(saved.settings.event.mode, "one");
      assert.equal(saved.settings.event.eventId, friday.id);
      assert.equal(saved.published, false);
      await shot("i317-linked");
      console.log("PASS #317 an existing form links from its Event without publishing");
    }

    if (want(319)) {
      const morning = await api("event_save", { event: { name: "Morning session", starts: future(5), ends: future(5.2), timeZone: "UTC", quota: 20 } });
      const afternoon = await api("event_save", { event: { name: "Afternoon session", starts: future(5.3), ends: future(5.5), timeZone: "UTC", quota: 20 } });
      const signup = await api("mini_app_save", { app: {
        name: "Workshop signup",
        fields: [
          { name: "name", label: "Name", type: "text", required: true },
          { name: "session", label: "Session", type: "event", required: true },
        ],
        settings: { event: { mode: "guest_picks", eventIds: [morning.id, afternoon.id], whenFull: "tell" } },
      } });
      await api("mini_app_submit", { id: signup.id, values: { name: "Maya", session: morning.id } });
      await api("mini_app_submit", { id: signup.id, values: { name: "Noah", session: afternoon.id } });
      await page.reload();
      await openApp(signup.name);
      await page.getByRole("radio", { name: /^Morning session/ }).click();
      await button("View submissions").click();
      await page.locator("[data-records-event]").waitFor();
      assert.equal(await page.locator("[data-records-event]").inputValue(), morning.id);
      const table = page.getByRole("table", { name: "Records" });
      await table.getByText("Maya").waitFor();
      assert.equal(await table.getByText("Noah").count(), 0);
      await page.locator("[data-records-event] option:checked", { hasText: "Morning session" }).waitFor({ state: "attached" });
      await shot("i319-records-for-session");
      console.log("PASS #319 Overview's session carries into Records as a removable filter");
    }

    if (want(322)) {
      await page.getByTitle(/^Settings/).first().click();
      await page.getByRole("dialog", { name: "Settings" }).getByRole("button", { name: /Connections/ }).first().click();
      await page.locator("[data-connect-apps]").waitFor();
      await button("Add custom API connection").waitFor();
      await shot("i322-connect-an-app");
      await button("Add custom API connection").click();
      await button("Connect Outlook").waitFor();
      await page.keyboard.press("Escape");
      console.log("PASS #322 Connections leads with Connect an app");
    }

    if (want(325)) {
      await page.reload();
      await workflow("Shout").click();
      await button("Preview").click();
      await page.getByLabel("Text").fill("hello");
      await page.locator(".run-button").click();
      await page.getByText("HELLO!", { exact: true }).first().waitFor();
      await button("Save as test").click();
      await page.getByRole("dialog", { name: "Save as test" }).waitFor();
      await shot("i325-save-as-test-from-result");
      await page.keyboard.press("Escape");
      console.log("PASS #325 Save as test is offered on the latest result");
    }

    if (want(323)) {
      await page.reload();
      await workflow("Shout").click();
      await page.locator(".routine-button").click();
      await page.locator("[data-choose-trigger]").getByText("This workflow only runs when you click Run.").waitFor();
      await shot("i323-choose-what-starts-it", { fit: false });
      await page.locator('[data-trigger-choice="trigger.schedule"]').click();
      await page.locator(".react-flow__node").filter({ hasText: "Schedule" }).first().waitFor();
      await shot("i323-schedule-added");
      await page.keyboard.press("Meta+z");
      console.log("PASS #323 Publish explains Run-only workflows and adds a chosen trigger");
    }

    if (want(324)) {
      await page.reload();
      await workflow("Echo hook").click();
      await button("Preview").click();
      await button("Edit sample request").click();
      const sample = page.locator("[data-webhook-sample]");
      const field = sample.locator("input.field").first();
      await field.fill("workshop reminder");
      await shot("i324-edit-sample-request");
      await button("Done").click();
      await page.locator(".run-button").click();
      await page.getByText(/workshop reminder/).first().waitFor();
      await shot("i324-run-with-edited-sample");
      console.log("PASS #324 the sample request is editable in Preview");
    }

    if (want(306)) {
      await page.reload();
      await workflow("Echo hook").click();
      await button("Preview").click();
      await page.locator(".run-button").click();
      await page.waitForTimeout(1200);
      // Open the Reply step's trace and reuse its result.
      await page.locator(".react-flow__node").filter({ hasText: "Reply" }).first().click();
      await page.locator("[data-debug-tools] summary").click();
      await page.locator("[data-reuse-result]").click();
      await page.locator("[data-pinned-state]").waitFor();
      await button("Edit sample request").click();
      await page.locator("[data-webhook-sample] input.field").first().fill("changed input");
      await button("Done").click();
      await page.locator(".run-button").click();
      await page.locator("[data-saved-result-count]").waitFor();
      await page.locator("[data-saved-result-stale]").waitFor();
      await shot("i306-saved-result-stale");
      await page.locator(".routine-button").click();
      await page.locator("[data-saved-results-block]").waitFor();
      await shot("i306-publish-blocked-by-saved-result", { fit: false });
      await page.locator("[data-clear-saved-results]").click();
      await page.locator("[data-saved-results-block]").waitFor({ state: "detached" });
      await page.keyboard.press("Escape");
      await button("Editor").click();
      console.log("PASS #306 saved results are named plainly, flagged when stale, and kept out of publishing");
    }

    if (want(318)) {
      await page.reload();
      await page.evaluate(() => localStorage.removeItem("minicoder.pendingSetup"));
      await button("Greet").click();
      await button("Command menu").click();
      await page.getByRole("combobox").fill("template");
      await page.getByRole("option").filter({ hasText: /template/i }).first().click();
      const gallery = page.getByRole("dialog", { name: "New from template" });
      await gallery.locator('[data-template="register-patron"]').click();
      const report = page.getByRole("dialog", { name: "Import summary" });
      await report.locator("[data-setup-checklist]").waitFor();
      await report.getByRole("checkbox", { name: "Done: the event is set up" }).check();
      await button("Open Events", report).click();
      await page.getByRole("navigation", { name: "Workflows", exact: true }).getByRole("button", { name: /Register patron/ }).first().click();
      await page.locator("[data-continue-setup]").waitFor();
      await shot("i318-continue-setup");
      await page.locator("[data-continue-setup]").click();
      await report.locator("[data-setup-checklist]").waitFor();
      assert.equal(await report.getByRole("checkbox", { name: "Done: the event is set up" }).isChecked(), true);
      await shot("i318-checklist-progress-kept");
      console.log("PASS #318 the setup checklist stays available with its progress");
    }
  } catch (e) {
    await page.screenshot({ path: join(evidence, "failure.jpg"), quality: 85, type: "jpeg" }).catch(() => {});
    await writeFile(join(evidence, "failure.aria.txt"), await page.locator("body").ariaSnapshot().catch(() => "")).catch(() => {});
    throw e;
  } finally {
    await browser.close();
  }
}

verify().catch((e) => {
  console.error(e);
  process.exit(1);
});
