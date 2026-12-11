// Point this test only at a disposable, empty Rust backend. It creates and
// deletes a synthetic mini app. PLAYWRIGHT_MODULE can name a local installation.
const assert = require("node:assert/strict");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15911", media] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");

async function verify() {
  const browser = await chromium.launch({ channel: "chrome" });
  try {
    const options = { viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2, timezoneId: "America/New_York" };
    const page = await browser.newPage(options);
    const second = await browser.newPage(options);
    const button = (name) => page.getByRole("button", { name, exact: true });
    const tab = (name) => page.getByRole("tab", { name });
    const overview = page.locator("[data-overview]");
    const recordTile = overview.locator('[data-tile="records"]');
    const shot = async (issue) => {
      if (media) await page.screenshot({ path: `${media}/qa-${issue}.jpg`, quality: 85, animations: "disabled" });
    };
    async function call(command, args, success = true) {
      const response = await page.request.post(`${base}/api/${command}`, { data: args });
      const data = await response.json();
      assert.equal(response.ok(), success, JSON.stringify(data));
      return data;
    }
    const create = (name) => call("mini_app_save", { app: {
      name, fields: [{ name: "name", label: "Name", required: true }], settings: {},
    } });
    const dated = (id, records) => call("mini_app_import", {
      id,
      records: records.map(([name, timestamp]) => ({ values: { name }, receivedAt: Date.parse(timestamp) })),
    });
    async function open(target, name) {
      if (!(await target.getByRole("heading", { name: "Mini apps", exact: true }).count())) {
        await target.getByRole("button", { name: "Mini apps", exact: true }).click();
      }
      await target.getByRole("navigation", { name: "Mini apps" }).getByRole("button", { name: new RegExp(`^${name}`) }).click();
    }
    async function submit(target, name) {
      await target.getByRole("button", { name: "Test form", exact: true }).click();
      const form = target.getByRole("complementary", { name: "Test form" });
      await form.getByRole("textbox", { name: /^Name/ }).fill(name);
      await form.getByRole("button", { name: "Save practice submission", exact: true }).click();
      await form.getByText(/Thanks, your answers were sent/).waitFor();
      await form.getByTitle("Close", { exact: true }).click();
    }
    async function exportCsv() {
      // Inspect the actual browser download payload, without requiring a file
      // picker or an OS download destination in a headless environment.
      const payload = page.evaluate(() => new Promise((resolve, reject) => {
        const click = HTMLAnchorElement.prototype.click;
        HTMLAnchorElement.prototype.click = function () {
          HTMLAnchorElement.prototype.click = click;
          fetch(this.href).then((response) => response.text()).then(resolve, reject);
          return click.call(this);
        };
      }));
      const [csv, download] = await Promise.all([
        payload, page.waitForEvent("download"), page.getByRole("button", { name: /^Download (summary|submissions) CSV$/ }).click(),
      ]);
      assert.match(download.suggestedFilename(), /\.csv$/);
      return csv;
    }
    async function dates(day) {
      await page.getByLabel("From", { exact: true }).fill(day);
      await page.getByLabel("From", { exact: true }).press("Enter");
      await page.getByLabel("To", { exact: true }).fill(day);
      await page.getByLabel("To", { exact: true }).press("Enter");
    }

    const disposable = await create("QA disposable signup");
    await page.goto(base);
    await second.goto(base);
    await open(page, disposable.name);
    await tab(/^Records/).click();
    await page.getByText("No records yet. Use Test form to add one.", { exact: true }).waitFor();
    await open(second, disposable.name);
    await submit(second, "First synthetic signup");
    await page.bringToFront();
    await page.getByRole("cell", { name: "First synthetic signup", exact: true }).waitFor({ timeout: 20_000 });
    await button(`Delete ${disposable.name}`).click();
    const dialog = page.getByRole("dialog", { name: `Delete ${disposable.name}` });
    const stale = dialog.getByRole("button", { name: "Delete with 1 record", exact: true });
    await stale.waitFor();
    await submit(second, "Newer synthetic signup");
    await page.bringToFront();
    await stale.click();
    await dialog.getByRole("alert").filter({ hasText: /Records changed/ }).waitFor();
    const fresh = dialog.getByRole("button", { name: "Delete with 2 records", exact: true });
    await fresh.waitFor();
    await page.waitForFunction(() => document.activeElement?.textContent.trim() === "Cancel");
    const intact = await call("mini_app_records", { id: disposable.id, query: {} });
    assert.equal(intact.total, 2);
    await call("mini_app_delete", { id: disposable.id }, false);
    await shot(151);
    await fresh.click();
    await dialog.waitFor({ state: "hidden" });
    await call("mini_app_get", { id: disposable.id }, false);
    await second.close();
    console.log("#151: Records refreshed from the second window; stale delete was refused; fresh confirmation deleted only the synthetic app");

    const daylight = await create("QA daylight saving");
    const imported = await dated(daylight.id, [
      ["Spring noon", "2026-03-08T12:00:00-04:00"],
      ["Spring 2330", "2026-03-08T23:30:00-04:00"],
      ["Spring next day", "2026-03-09T00:30:00-04:00"],
      ["Fall noon", "2026-11-01T12:00:00-05:00"],
      ["Fall 2330", "2026-11-01T23:30:00-05:00"],
      ["Fall next day", "2026-11-02T00:00:00-05:00"],
    ]);
    assert.equal(imported.added.length, 6);
    await page.reload();
    await open(page, daylight.name);
    for (const [day, season] of [["2026-03-08", "Spring"], ["2026-11-01", "Fall"]]) {
      await tab(/^Records/).click();
      await dates(day);
      await page.getByText("2 records match", { exact: true }).waitFor();
      await page.getByRole("cell", { name: `${season} 2330`, exact: true }).waitFor();
      assert.equal(await page.getByRole("cell", { name: `${season} next day`, exact: true }).count(), 0);
      const csv = await exportCsv();
      assert.match(csv, new RegExp(`,${season} 2330,`));
      assert.doesNotMatch(csv, /next day/);
      assert.equal(csv.trimEnd().split("\r\n").length, 3);
      if (season === "Fall") await shot(152);
      await tab("Overview").click();
      await dates(day);
      await recordTile.getByText("2", { exact: true }).waitFor();
      assert.ok((await exportCsv()).includes(`All records,"from ${day}, to ${day}",2`));
    }
    console.log("#152: Records, Overview, and both exports included the full 23- and 25-hour days and excluded the next day");

    const delayed = await create("QA delayed Overview");
    await dated(delayed.id, [
      ["Outside filter", "2026-03-08T12:00:00-04:00"],
      ["Inside filter one", "2026-11-01T12:00:00-05:00"],
      ["Inside filter two", "2026-11-01T23:30:00-05:00"],
    ]);
    await page.reload();
    await open(page, delayed.name);
    await tab("Overview").click();
    await recordTile.getByText("3", { exact: true }).waitFor();
    const pending = Promise.withResolvers();
    const release = Promise.withResolvers();
    await page.route("**/api/mini_app_summary", async (route) => {
      const { id, query } = route.request().postDataJSON();
      if (id !== delayed.id || query.from !== Date.parse("2026-11-01T00:00:00-04:00")) return route.continue();
      const response = await route.fetch();
      pending.resolve();
      await release.promise;
      await route.fulfill({ response });
    });
    await page.getByLabel("From", { exact: true }).fill("2026-11-01");
    await page.getByLabel("From", { exact: true }).press("Enter");
    try {
      await pending.promise;
      await overview.getByText("Loading…", { exact: true }).waitFor();
      assert.equal(await page.getByRole("button", { name: /^Download (summary|submissions) CSV$/ }).isDisabled(), true);
      assert.equal(await recordTile.count(), 0);
      await button("Dark").click();
      await shot(155);
    } finally {
      release.resolve();
    }
    await recordTile.getByText("2", { exact: true }).waitFor();
    const filtered = await exportCsv();
    assert.match(filtered, /^All records,from 2026-11-01,2\r?$/m);
    assert.doesNotMatch(filtered, /^All records,from 2026-11-01,3\r?$/m);
    console.log("#155: Export stayed disabled during the delayed response; the settled CSV matched the new filter and count");
  } finally {
    await browser.close();
  }
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
