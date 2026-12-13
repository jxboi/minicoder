// Run against a fresh, disposable Rust backend seeded with docs/examples/cli.
const assert = require("node:assert/strict");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15317", evidence] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");

async function api(command, body, ok = true) {
  const response = await fetch(`${base}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const data = await response.json();
  assert.equal(response.ok, ok, `${command}: ${JSON.stringify(data)}`);
  return data;
}

const field = (name = "name", label = "Name") => ({ name, label, type: "text", required: true });
const makeApp = (name, fields = [field()], settings = {}) => api("mini_app_save", { app: { name, fields, settings } });
const makeEvent = (name, extra = {}) => {
  const day = new Date(Date.now() + 7 * 86400000).toISOString().slice(0, 10);
  return api("event_save", { event: { name, starts: `${day}T15:45`, ends: `${day}T17:15`, timeZone: "UTC", ...extra } });
};
const failure = (route) => route.fulfill({ status: 503, json: { error: "Temporary test failure" } });
const subscribe = (name, event, whenFull) => makeApp(name, [field()], { event: { mode: "one", eventId: event.id, whenFull } });

async function holdResponse(page, endpoint, match = () => true) {
  const started = Promise.withResolvers();
  const release = Promise.withResolvers();
  await page.route(`**/api/${endpoint}`, async (route) => {
    if (!match(route.request().postDataJSON())) return route.continue();
    const response = await route.fetch();
    started.resolve();
    await release.promise;
    await route.fulfill({ response });
  });
  const deadline = setTimeout(() => started.reject(new Error(`No request to ${endpoint}`)), 8000);
  return { started: started.promise.finally(() => clearTimeout(deadline)), release: release.resolve };
}

async function verify() {
  const browser = await chromium.launch({ channel: "chrome" });
  let failures = 0;

  async function check(id, run, viewport = { width: 1440, height: 810 }) {
    if (process.env.ONLY && !process.env.ONLY.split(",").includes(String(id))) return;
    const recordVideo = process.env.WALKTHROUGH === String(id) && evidence
      ? { dir: evidence, size: { width: 960, height: 540 } }
      : undefined;
    const context = await browser.newContext({ viewport, deviceScaleFactor: 2, recordVideo, colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(6000);
    const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
    const text = (label, scope = page) => scope.getByText(label, { exact: typeof label === "string" });
    const tab = (name) => page.getByRole("tab", { name, exact: typeof name === "string" });
    const select = (section, name) => text(name, page.getByRole("navigation", { name: section })).click();
    const open = async (section, name) => {
      await button(section).click();
      await select(section, name);
      await page.getByRole("region", { name, exact: true }).waitFor();
    };
    const nameInput = page.getByRole("textbox", { name: "Name", exact: true });
    const shot = async (suffix = "") => {
      const fit = page.getByTitle("Fit view (F)", { exact: true });
      if (await fit.isVisible()) await fit.click();
      if (evidence) await page.screenshot({ path: `${evidence}/qa-${id}${suffix}.jpg`, quality: 85, animations: "disabled" });
    };
    const pauseForVideo = async (ms) => {
      if (recordVideo) await new Promise((resolve) => setTimeout(resolve, ms));
    };

    try {
      await page.goto(base);
      await button("Greet").waitFor();
      await page.locator("html.dark").waitFor();
      await run({ page, button, text, tab, select, open, nameInput, shot, pauseForVideo });
      console.log(`PASS #${id}`);
    } catch (error) {
      failures++;
      console.error(`FAIL #${id}`, error);
      if (evidence) await page.screenshot({ path: `${evidence}/failed-${id}.jpg`, quality: 80 }).catch(() => {});
    } finally {
      await context.close();
      if (recordVideo) await page.video().saveAs(`${evidence}/walkthrough-${id}.webm`);
    }
  }

  try {
    await check(171, async ({ page, button, text, open, shot, pauseForVideo }) => {
      const event = await makeEvent("Workshop registration");
      await open("Events", event.name);
      const location = page.getByRole("textbox", { name: /^Location/ });
      await pauseForVideo(3_000);
      const pending = await holdResponse(page, "event_save");
      await location.fill("Room A");
      await pauseForVideo(3_000);
      await button("Save").click();
      await pending.started;
      await button("Saving…").waitFor();
      await pauseForVideo(3_000);
      await location.fill("Room B");
      await pauseForVideo(3_000);
      pending.release();
      await button("Save").waitFor();
      await page.unroute("**/api/event_save");
      await text("Unsaved changes").waitFor();
      assert.equal(await location.inputValue(), "Room B");
      const before = (await api("event_list", {})).find(({ id }) => id === event.id);
      assert.equal(before.location, "Room A");
      await shot();
      await pauseForVideo(5_000);
      await button("Save").click();
      await text("Unsaved changes").waitFor({ state: "hidden" });
      assert.equal((await api("event_list", {})).find(({ id }) => id === event.id).location, "Room B");
      await pauseForVideo(5_000);
    });

    // Covers both the saved-test disclosure and its stale-result state using
    // the workflow's actual Preview run and History entry.
    await check(173, async ({ page, button, text, shot }) => {
      await button("Shout").click();
      await page.getByTitle("Fit view (F)", { exact: true }).click();
      await button("Preview").click();
      await page.getByRole("textbox", { name: "Text", exact: true }).fill("Maya");
      await page.getByTitle("Run with these inputs (⌘↵)").click();
      await text("MAYA!").waitFor();
      await button("Save as test").click();
      const dialog = page.getByRole("dialog", { name: "Save as test" });
      await dialog.getByRole("textbox", { name: "Name" }).fill("Sample Test");
      await button("Save test", dialog).click();
      const tests = page.getByRole("region", { name: "Tests" });
      const disclosure = button(/^Sample Test/, tests);
      assert.equal(await disclosure.getAttribute("aria-expanded"), "false");
      await button("Run test").focus();
      await page.keyboard.press("Tab");
      assert.equal(await disclosure.evaluate((node) => node === document.activeElement), true);
      await page.keyboard.press("Enter");
      assert.equal(await disclosure.getAttribute("aria-expanded"), "true");
      const detail = page.locator(".test-detail");
      await detail.waitFor();
      assert.ok(await detail.innerText());
      if (evidence) await page.screenshot({ path: `${evidence}/qa-190.jpg`, quality: 85, animations: "disabled" });
      await page.keyboard.press("Space");
      await detail.waitFor({ state: "hidden" });
      console.log("PASS #190");
      await button("Run test").click();
      await text("1 passed", tests).waitFor();
      await button("Editor").click();
      await text("Upper-case").first().click();
      await page.locator("textarea:visible").last().fill('throw "Synthetic regression";');
      await button("Preview").click();
      await text("Results out of date", tests).waitFor();
      assert.equal(await text("1 passed", tests).count(), 0);
      await shot();
      await button("Run test").click();
      await text("1 failed", tests).waitFor();
    });

    await check(191, async ({ page, button, text, tab, open, shot }) => {
      const app = await makeApp("Volunteer signup");
      await open("Mini apps", app.name);
      await tab("Settings").click();
      await page.getByText("Advanced form options").click();
      const slug = page.getByRole("textbox", { name: /^URL slug/ });
      await slug.fill("volunteers");
      const pending = await holdResponse(page, "mini_app_save");
      await button("Save").click();
      await pending.started;
      await slug.fill("volunteers-saturday");
      pending.release();
      await button("Saving…").waitFor({ state: "hidden" });
      await page.unroute("**/api/mini_app_save");
      await text("Unsaved changes").waitFor();
      assert.equal(await slug.inputValue(), "volunteers-saturday");
      assert.equal((await api("mini_app_get", { id: app.id })).slug, "volunteers");
      await shot();
      await button("Save").click();
      await text("Unsaved changes").waitFor({ state: "hidden" });
      assert.equal((await api("mini_app_get", { id: app.id })).slug, "volunteers-saturday");
    });

    await check(193, async ({ page, open, select, nameInput, shot }) => {
      const first = await makeApp("First request");
      const latest = await makeApp("Latest selection");
      const start = await makeApp("Starting form");
      await open("Mini apps", start.name);
      const pending = await holdResponse(page, "mini_app_get", ({ id }) => id === first.id);
      await select("Mini apps", first.name);
      await pending.started;
      await nameInput.fill("Starting form with edits");
      await select("Mini apps", latest.name);
      await page.getByRole("region", { name: latest.name }).waitFor();
      const received = page.waitForResponse((response) =>
        response.url().endsWith("/api/mini_app_get") && response.request().postDataJSON().id === first.id);
      pending.release();
      await (await received).finished();
      assert.equal(await nameInput.inputValue(), latest.name);
      assert.equal((await api("mini_app_get", { id: start.id })).name, "Starting form with edits");
      await shot();
    });

    await check(175, async ({ page, button, text, tab, open, shot }) => {
      const fields = [field("first_name", "First name"), field("last_name", "Last name")];
      const app = await makeApp("Two required questions", fields);
      await open("Mini apps", app.name);
      await tab("Fields").click();
      await page.getByRole("option", { name: /^Last name, Short text/ }).click();
      await page.locator("[data-builder-label]").fill("First name");
      assert.equal(await page.getByRole("option", { name: /duplicate key/ }).count(), 2);
      await button("Save").click();
      await text(/Use a unique key for each field/).waitFor();
      const stored = await api("mini_app_get", { id: app.id });
      assert.deepEqual(stored.fields, fields);
      const failure = await api("mini_app_save", { app: { ...stored, fields: [fields[0], { label: " First name ", required: true }] } }, false);
      assert.match(JSON.stringify(failure), /unique key/);
      await shot();
      await page.locator("[data-builder-label]").fill("Last name");
      await button("Test form").click();
      const form = page.getByRole("complementary", { name: "Test form" });
      await form.getByRole("textbox", { name: /^First name/ }).waitFor();
      await form.getByRole("textbox", { name: /^Last name/ }).waitFor();
    });

    await check(176, async ({ page, button, text, tab, open, shot }) => {
      const event = await makeEvent("Closed neighborhood workshop", { closed: true });
      const app = await subscribe("Workshop registration form", event, "refuse");
      await open("Mini apps", app.name);
      await tab("Fields").click();
      await button("Test form").click();
      const form = page.getByRole("complementary", { name: "Test form" });
      await form.getByRole("textbox", { name: /^Name/ }).fill("Synthetic visitor");
      await button("Check answers", form).click();
      await text(/The answers look good/, form).waitFor();
      await page.locator("[data-try-refused]").waitFor();
      assert.equal(await button("Save practice submission", form).isDisabled(), true);
      await shot();
    });

    await check(185, async ({ page, button, text, open, nameInput, shot }) => {
      const event = await makeEvent("Saved independent event");
      await open("Events", event.name);
      await nameInput.fill("Independent event edit");
      const nav = page.getByRole("navigation", { name: "Events" });
      await button("New event", nav).click();
      await nameInput.fill("Abandoned Saturday idea");
      await button("Cancel").click();
      await text("Independent event edit", nav).click();
      assert.equal(await nameInput.inputValue(), "Independent event edit");
      await button("New event", nav).click();
      assert.equal(await nameInput.inputValue(), "");
      assert.equal((await api("event_list", {})).some(({ name }) => name === "Abandoned Saturday idea"), false);
      await shot();
    });

    await check(186, async ({ page, button, open, nameInput, shot }) => {
      const event = await makeEvent("Community workshop registration and welcome briefing");
      await open("Events", event.name);
      await nameInput.fill(`${event.name}, Saturday volunteers`);
      const remove = page.getByTitle("Delete this event");
      for (const action of [button("Save"), remove, button("Discard"), button("Close registration")]) {
        const box = await action.boundingBox();
        assert.ok(box && box.x >= 0 && box.x + box.width <= 960, JSON.stringify(box));
      }
      const fits = await page.locator(".mini-app-head").evaluate((node) => node.scrollWidth === node.clientWidth);
      assert.equal(fits, true);
      await shot();
      await remove.click();
      await button("Keep").click();
      await button("Save").click();
    }, { width: 960, height: 600 });

    await check(187, async ({ page, button, open, shot }) => {
      const event = await makeEvent("One-seat workshop", { quota: 1 });
      const app = await subscribe("Workshop attendance", event, "tell");
      for (const name of ["First guest", "Second guest"]) await api("mini_app_submit", { id: app.id, values: { name } });
      await page.route("**/api/event_apps", failure);
      await open("Events", event.name);
      const summary = page.locator("[data-event-summary]");
      const error = summary.getByRole("alert");
      await error.waitFor();
      assert.equal(await summary.locator("[data-turned-away]").innerText(), "Unavailable");
      await shot();
      await page.unroute("**/api/event_apps", failure);
      await button("Retry", error).click();
      await summary.getByRole("table", { name: "Sign-up forms and the seats they filled" }).waitFor();
      await summary.locator("[data-turned-away]").filter({ hasText: /^1$/ }).waitFor();
      assert.equal(await summary.locator("[data-turned-away]").innerText(), "1");
    });

    for (const [id, section, endpoint, empty, create] of [
      [188, "Mini apps", "mini_app_list", "No mini apps yet.", makeApp],
      [189, "Events", "event_list", "No events yet.", makeEvent],
    ]) {
      await check(id, async ({ page, button, text, shot }) => {
        const saved = await create("Existing synthetic registration");
        await page.route(`**/api/${endpoint}`, failure);
        await button(section).click();
        const error = page.getByRole("alert").filter({ hasText: "Couldn't load" });
        await error.waitFor();
        assert.equal(await text(empty).count(), 0);
        await shot();
        await page.unroute(`**/api/${endpoint}`, failure);
        await button("Retry", error).click();
        await text(saved.name, page.getByRole("navigation", { name: section })).waitFor();
        await error.waitFor({ state: "hidden" });
      });
    }

    await check(192, async ({ page, button }) => {
      const fit = page.getByTitle("Fit view (F)", { exact: true });
      if (await fit.isVisible()) await fit.click();
      const greet = button("Greet");
      const row = greet.locator("..");
      const exportButton = row.getByTitle(/^Export as/);
      const deleteButton = row.getByTitle("Delete workflow");
      await page.mouse.move(800, 50);
      await greet.focus();
      await page.keyboard.press("Tab");
      assert.equal(await row.getByTitle("Duplicate as draft").evaluate((node) => node === document.activeElement), true);
      await page.keyboard.press("Tab");
      assert.equal(await exportButton.evaluate((node) => node === document.activeElement), true);
      await page.keyboard.press("Tab");
      assert.equal(await deleteButton.evaluate((node) => node === document.activeElement), true);
      if (evidence) await page.screenshot({ path: `${evidence}/qa-192.jpg`, quality: 85, animations: "disabled" });
      await page.keyboard.press("Enter");
      const confirm = button("Confirm delete Greet");
      assert.equal(await confirm.evaluate((node) => node === document.activeElement), true);
      await page.keyboard.press("Escape");
      assert.equal(await confirm.count(), 0);
      assert.equal(await greet.evaluate((node) => node === document.activeElement), true);
    });

    await check(194, async ({ page, tab, open, shot }) => {
      const app = await makeApp("Keyboard navigation form");
      await open("Mini apps", app.name);
      await tab("Overview").focus();
      await page.keyboard.press("ArrowRight");
      assert.equal(await tab("Fields").getAttribute("aria-selected"), "true");
      assert.equal(await tab("Fields").evaluate((node) => node === document.activeElement), true);
      await page.getByRole("tabpanel", { name: "Fields" }).waitFor();
      await shot();
      await page.keyboard.press("ArrowLeft");
      assert.equal(await tab("Overview").getAttribute("aria-selected"), "true");
      await page.keyboard.press("End");
      assert.equal(await tab(/^Records/).getAttribute("aria-selected"), "true");
      await page.keyboard.press("Home");
      assert.equal(await tab("Overview").getAttribute("aria-selected"), "true");
    });

    await check(195, async ({ page, button, open, shot }) => {
      const event = await makeEvent("Two-seat workshop", { quota: 2 });
      const app = await subscribe("Second window signup", event, "refuse");
      await open("Events", event.name);
      const summary = page.locator("[data-event-summary]");
      await summary.getByText("0 of 2 seats", { exact: true }).waitFor();
      const second = await browser.newPage();
      try {
        await second.goto(base);
        await second.getByRole("button", { name: "Mini apps", exact: true }).click();
        await second.getByRole("navigation", { name: "Mini apps" }).getByText(app.name, { exact: true }).click();
        await second.getByRole("button", { name: "Test form", exact: true }).click();
        const form = second.getByRole("complementary", { name: "Test form" });
        await form.getByRole("textbox", { name: /^Name/ }).fill("Second window visitor");
        await form.getByRole("button", { name: "Save practice submission", exact: true }).click();
        await form.locator('[data-try-thanks][data-status="confirmed"]').waitFor();
        await page.bringToFront();
        await summary.getByText("1 of 2 seats", { exact: true }).waitFor({ timeout: 15_000 });
        await summary.getByRole("table").getByRole("row").filter({ hasText: app.name }).waitFor();
        await shot();
      } finally {
        await second.close();
      }
    });
  } finally {
    await browser.close();
  }
  if (failures) process.exitCode = 1;
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
