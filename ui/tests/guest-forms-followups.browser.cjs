// Run against a fresh disposable Rust backend and its published runner.
// Usage: node ui/tests/guest-forms-followups.browser.cjs UI_URL RUNNER_URL [EVIDENCE_DIR]
const assert = require("node:assert/strict");
const { readFile, writeFile } = require("node:fs/promises");
const { createServer } = require("node:http");
const { once } = require("node:events");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [base, runner, media] = process.argv.slice(2);
for (const url of [base, runner]) assert.equal(new URL(url).hostname, "127.0.0.1");

async function api(command, data = {}) {
  const response = await fetch(`${base}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(data),
  });
  const result = await response.json();
  assert.ok(response.ok, `${command}: ${JSON.stringify(result)}`);
  return result;
}

async function verify() {
  let redirectTo = null;
  const placeholder = createServer((_request, response) => {
    if (redirectTo) {
      response.writeHead(302, { Location: redirectTo });
      response.end();
    } else {
      response.end("Unrelated placeholder");
    }
  });
  placeholder.listen(0, "127.0.0.1");
  await once(placeholder, "listening");
  const browser = await chromium.launch(process.env.PLAYWRIGHT_BROWSERS_PATH
    ? { args: ["--disable-gpu"] }
    : { channel: "chrome" });
  try {
    const context = await browser.newContext({
      viewport: { width: 1440, height: 810 },
      deviceScaleFactor: 2,
      locale: "en-GB",
      ...(media && process.env.MINICODER_RECORD_VIDEO && { recordVideo: { dir: media, size: { width: 1280, height: 720 } } }),
    });
    const page = await context.newPage();
    const guest = await context.newPage();
    const button = (name, target = page) => target.getByRole("button", { name, exact: true });
    const tab = (name) => page.getByRole("tab", { name });
    const report = page.getByRole("dialog", { name: "Import summary" });
    const settingsDialog = page.getByRole("dialog", { name: "Settings" });
    const appPath = "[data-share-link]";
    const testResult = page.locator("[data-share-test]");
    const shot = async (name, target = page) => {
      if (!media) return;
      const fit = target.getByTitle("Fit view (F)", { exact: true });
      if (!(await target.locator("dialog[open]").count()) && await fit.isVisible()) await fit.click();
      await target.screenshot({ path: join(media, `${name}.jpg`), quality: 85, animations: "disabled" });
      await writeFile(join(media, `${name}.aria.yml`), await target.locator("body").ariaSnapshot());
      if (target === page && process.env.MINICODER_RECORD_VIDEO) {
        await new Promise((resolve) => setTimeout(resolve, 1350));
      }
    };
    async function chooseTemplate(id, badge) {
      await page.getByTitle("New from template", { exact: true }).click();
      const card = page.getByRole("dialog", { name: "New from template" }).locator(`[data-template="${id}"]`);
      if (badge) await card.getByText("Uses an AI provider", { exact: true }).waitFor();
      await card.click();
      await report.waitFor();
    }
    async function openApp(name) {
      await button("Mini apps").click();
      await page.getByRole("navigation", { name: "Mini apps" }).getByRole("button", { name: new RegExp(`^${name}`) }).click();
    }
    async function testLink(message) {
      await button("Test link").click();
      await testResult.getByText(message).waitFor();
    }
    page.setDefaultTimeout(22000);
    guest.setDefaultTimeout(12000);

    assert.deepEqual(await api("connection_list"), []);
    assert.deepEqual(await api("event_list"), []);
    assert.deepEqual(await api("mini_app_list"), []);
    await page.goto(base);
    await button("Greet").waitFor();
    await chooseTemplate("gmail-replies", true);
    await report.getByText(/shares message text with your AI provider/).waitFor();
    await shot("i212-gmail-checklist");
    await button("Open AI settings", report).click();
    await settingsDialog.getByText("AI providers are optional.").waitFor();
    await page.keyboard.press("Escape");
    await chooseTemplate("gmail-replies", true);
    await button("Add in Settings", report).click();
    const gmail = settingsDialog.locator("[data-gmail-connect]");
    await button("Sign in with Google", gmail).waitFor();
    assert.equal(await gmail.getByRole("checkbox", { name: /Also read message text/ }).isChecked(), false);
    assert.equal(await settingsDialog.getByText("Bearer token", { exact: true }).count(), 0);
    await shot("i212-google-sign-in");
    await page.keyboard.press("Escape");
    console.log("PASS #212 Gmail model, permissions and Google sign-in");

    await chooseTemplate("register-patron", false);
    await report.getByText("gala-rsvp", { exact: true }).waitFor();
    await report.getByText("Gala Night", { exact: true }).first().waitFor();
    await report.getByText(/Each email needs your approval/).waitFor();
    await shot("i213-register-patron-checklist");
    await button("Add in Settings", report).click();
    const outlook = settingsDialog.locator("[data-outlook-connect]");
    await button("Sign in with Microsoft", outlook).waitFor();
    assert.equal(await outlook.getByRole("checkbox", { name: /Also send mail/ }).isChecked(), false);
    assert.equal(await settingsDialog.getByText("Bearer token", { exact: true }).count(), 0);
    await shot("i213-microsoft-sign-in");
    await page.keyboard.press("Escape");
    assert.deepEqual(await api("connection_list"), []);
    assert.deepEqual(await api("event_list"), []);
    assert.deepEqual(await api("mini_app_list"), []);
    console.log("PASS #213 event and form checklist, Microsoft sign-in and opt-in send permission");

    const routineSettings = await api("routine_settings");
    async function publicAddress(url) {
      await api("routine_save_settings", { settings: { ...routineSettings, publicUrl: url } });
    }
    await publicAddress(runner);
    const future = (days) => new Date(Date.now() + days * 86400000).toISOString().slice(0, 16);
    const saveEvent = (name, day) => api("event_save", { event: {
      name, starts: future(day), ends: future(day + 1), timeZone: "UTC", quota: 10,
    } });
    const first = await saveEvent("Spring Workshop", 14);
    const second = await saveEvent("Spring Workshop!", 21);
    const app = await api("mini_app_save", { app: {
      name: "Workshop RSVP",
      fields: [
        { name: "name", label: "Name", type: "text", required: true },
        { name: "session", label: "Event", type: "event", required: true },
      ],
      settings: { event: { mode: "guest_picks", eventIds: [first.id, second.id], whenFull: "refuse" } },
    } });
    await openApp(app.name);
    await tab("Share").click();
    await page.getByTitle("Publish the page", { exact: true }).click();
    await page.locator('[data-share-reachability="ready"]').waitFor();
    const events = page.getByLabel("Preselect event");
    await events.selectOption(first.id);
    const firstLink = await page.locator(appPath).textContent();
    await events.selectOption(second.id);
    const secondLink = await page.locator(appPath).textContent();
    assert.notEqual(firstLink, secondLink);
    assert.equal(new URL(firstLink).searchParams.get("session"), first.id);
    assert.equal(new URL(secondLink).searchParams.get("session"), second.id);
    await testLink("The link opens this Mini App's form for guests.");
    await shot("i207-share-preselected-event");
    await guest.goto(firstLink);
    assert.equal(await guest.getByLabel("Event").inputValue(), first.id);
    await guest.goto(secondLink);
    assert.equal(await guest.getByLabel("Event").inputValue(), second.id);
    await shot("i207-guest-preselected-event", guest);
    console.log("PASS #207 distinct links identify both sessions");

    redirectTo = new URL(secondLink).origin + new URL(secondLink).pathname;
    await publicAddress(`http://127.0.0.1:${placeholder.address().port}`);
    const stripped = await api("mini_app_test_link", { id: app.id, eventId: second.id });
    assert.equal(stripped.ok, false);
    assert.match(stripped.message, /did not select the intended event/);
    redirectTo = null;
    await publicAddress(runner);

    await api("event_set_closed", { id: second.id, closed: true });
    await guest.reload();
    await guest.getByText(/couldn't select an available event/).waitFor();
    assert.equal(await guest.getByLabel("Event").inputValue(), "");
    await page.getByText(/selected event is no longer available/).waitFor();
    assert.equal(await events.inputValue(), second.id);
    assert.equal(await page.locator(appPath).count(), 0);
    assert.equal(await button("Copy link").count(), 0);
    assert.equal(await button("Download PNG").count(), 0);
    await shot("i223-event-unavailable");
    await events.selectOption("");
    assert.equal(new URL(await page.locator(appPath).textContent()).search, "");
    await api("event_set_closed", { id: first.id, closed: true });
    await guest.reload();
    await guest.getByText("No events are available for registration right now.").waitFor();
    assert.equal(await guest.locator("form").count(), 0);
    await shot("i208-no-events-guest", guest);
    await tab("Fields").click();
    await tab("Share").click();
    await page.getByText("No events are available for registration right now.").waitFor();
    await page.locator('[data-share-reachability="ready"]').waitFor();
    await shot("i208-no-events-share");
    console.log("PASS #208 the guest and organizer see no events available");

    const single = await api("mini_app_save", { app: {
      name: "Single Workshop",
      fields: [{ name: "name", label: "Name", type: "text", required: true }],
      settings: { event: { mode: "one", eventId: first.id, eventIds: [], whenFull: "refuse" } },
    } });
    await api("event_set_closed", { id: first.id, closed: false });
    await api("mini_app_publish", { id: single.id, published: true });
    await page.reload();
    await openApp(single.name);
    await tab("Share").click();
    await testLink("The link opens this Mini App's form for guests.");
    const singleLink = await page.locator(appPath).textContent();
    await api("event_set_closed", { id: first.id, closed: true });
    await page.locator("[data-share-status]").getByText(/closed/i).waitFor();
    assert.equal(await page.locator(appPath).textContent(), singleLink);
    assert.equal(await testResult.count(), 0);
    await shot("i222-stale-test-cleared");
    await testLink("The link reaches this Mini App, but registration is unavailable.");
    await shot("i209-closed-link");
    await publicAddress(`http://127.0.0.1:${placeholder.address().port}`);
    await tab("Fields").click();
    await tab("Share").click();
    await testLink(/address responded, but it did not serve this Mini App/);
    await shot("i209-unrelated-link");
    await publicAddress(runner);
    console.log("PASS #209 the intended form, closed registration and unrelated HTTP 200 give different results");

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
    await button("Test form").click();
    const practice = page.getByRole("complementary", { name: "Test form" });
    await practice.getByText(/Saves a record marked as practice/).waitFor();
    await shot("i216-try-it");
    await practice.getByLabel("Name").fill("Morgan Practice");
    await practice.getByLabel("Email").fill("morgan@example.test");
    await button("Save practice submission", practice).click();
    await practice.getByText(/Thanks, your answers were sent/).waitFor();
    await practice.getByTitle("Close", { exact: true }).click();
    await tab("Share").click();
    await page.getByTitle("Publish the page", { exact: true }).click();
    const guestLink = page.getByRole("link", { name: "Open", exact: true });
    await guestLink.waitFor();
    await guest.goto(await guestLink.getAttribute("href"));
    await guest.getByLabel("Name").fill("Riley Guest");
    await guest.getByLabel("Email").fill("riley@example.test");
    await button("Submit", guest).click();
    await guest.getByText(/Thanks, your answers were sent/).waitFor();
    await tab(/^Records/).click();
    const row = (name) => page.getByRole("row").filter({ hasText: name });
    await row("Morgan Practice").getByText("Practice submission", { exact: true }).waitFor();
    await row("Riley Guest").getByText("Guest submission", { exact: true }).waitFor();
    const [download] = await Promise.all([page.waitForEvent("download"), (await button("Download CSV").click(), page.getByRole("menuitem", { name: /^Individual answers/ }).click())]);
    const csv = await readFile(await download.path(), "utf8");
    assert.match(csv, /,Morgan Practice,morgan@example\.test,practice,/);
    assert.match(csv, /,Riley Guest,riley@example\.test,page,/);
    if (media) await writeFile(join(media, "i216-records.csv"), csv);
    await shot("i216-record-sources");
    await page.emulateMedia({ colorScheme: "dark" });
    await page.locator("html.dark").waitFor();
    await shot("i216-record-sources-dark");
    const source = page.getByRole("combobox", { name: "Source" });
    await source.selectOption("practice");
    await row("Riley Guest").waitFor({ state: "detached" });
    await row("Morgan Practice").waitFor();
    await source.selectOption("exclude_practice");
    await row("Morgan Practice").waitFor({ state: "detached" });
    await row("Riley Guest").waitFor();
    const [guestDownload] = await Promise.all([page.waitForEvent("download"), (await button("Download CSV").click(), page.getByRole("menuitem", { name: /^Individual answers/ }).click())]);
    const guestCsv = await readFile(await guestDownload.path(), "utf8");
    assert.match(guestCsv, /,Riley Guest,riley@example\.test,page,/);
    assert.doesNotMatch(guestCsv, /Morgan Practice/);
    await shot("i225-guest-records-dark");
    await button("Clear").click();
    await row("Morgan Practice").waitFor();
    await row("Riley Guest").waitFor();

    await tab("Overview").click();
    await page.getByRole("region", { name: "Records over time" }).getByText("Practice submission", { exact: true }).waitFor();
    console.log("PASS #216 practice and guest records remain distinct in Records and CSV");
    await tab("Settings").click();
    await page.getByText("Advanced form options").click();
    const slug = page.getByLabel("URL slug");
    const oldLink = new URL("/apps/" + await slug.inputValue(), runner).href;
    await slug.fill("contact-follow-up-updated");
    await page.getByText(/changing the published URL breaks existing links/i).waitFor();
    await shot("i224-published-url-warning");
    page.once("dialog", async (dialog) => {
      assert.match(dialog.message(), /links and printed QR codes will stop working/);
      await dialog.dismiss();
    });
    await button("Save").click();
    assert.equal((await guest.goto(oldLink)).status(), 200);
    page.once("dialog", (dialog) => dialog.accept());
    await button("Save").click();
    const newLink = new URL("/apps/contact-follow-up-updated", runner).href;
    await tab("Share").click();
    await page.locator(appPath).filter({ hasText: "/apps/contact-follow-up-updated" }).waitFor();
    assert.equal((await guest.goto(oldLink)).status(), 404);
    assert.equal((await guest.goto(newLink)).status(), 200);
    console.log("PASS #222–#225 live link invalidation, explicit event choice, slug confirmation and source-filtered CSV");
    await context.close();
    if (page.video()) await page.video().saveAs(join(media, "walkthrough.webm"));
  } finally {
    await browser.close();
    placeholder.close();
  }
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
