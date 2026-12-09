// Run against a disposable Rust-backed browser instance. Set PLAYWRIGHT_MODULE
// to the local Playwright installation if it is outside this checkout.
const assert = require("node:assert/strict");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15911", media] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");

async function verify() {
  const browser = await chromium.launch({ channel: "chrome" });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2 });
    page.setDefaultTimeout(10000);
    const button = (name) => page.getByRole("button", { name, exact: true });
    const name = page.locator('input[aria-label="Name"]');
    const shot = async (issue) => {
      if (media) await page.screenshot({ path: `${media}/qa-${issue}.jpg`, quality: 85, animations: "disabled" });
    };
    async function exportCsv() {
      const payload = page.evaluate(() => new Promise((resolve, reject) => {
        const click = HTMLAnchorElement.prototype.click;
        HTMLAnchorElement.prototype.click = function () {
          HTMLAnchorElement.prototype.click = click;
          fetch(this.href).then((response) => response.text()).then(resolve, reject);
          return click.call(this);
        };
      }));
      const [download, csv] = await Promise.all([
        page.waitForEvent("download"),
        payload,
        page.getByRole("button", { name: /^Download (summary|submissions) CSV$/ }).click(),
      ]);
      assert.equal(download.suggestedFilename(), "QA Workshop RSVP.csv");
      return csv;
    }

    const saved = await page.request.post(`${base}/api/mini_app_save`, { data: { app: {
      name: "QA Workshop RSVP",
      fields: [
        { name: "name", label: "Name", type: "text", required: true },
        { name: "email", label: "Email", type: "email", required: true },
      ],
      settings: {},
    } } });
    assert.ok(saved.ok(), await saved.text());
    await page.goto(base);
    await button("Mini apps").click();
    await page.getByRole("navigation", { name: "Mini apps" }).getByRole("button", { name: /^QA Workshop RSVP/ }).click();
    await button("Test form").click();
    const form = page.getByRole("complementary", { name: "Test form" });
    const formName = form.getByRole("textbox", { name: /^Name/ });
    const email = form.getByRole("textbox", { name: /^Email/ });
    await formName.fill("QA Visitor");
    await email.fill("qa-visitor@example.test");
    await form.getByRole("button", { name: "Save practice submission", exact: true }).click();
    await form.getByText(/Thanks, your answers were sent/).waitFor();
    await form.getByTitle("Close", { exact: true }).click();

    await page.getByRole("tab", { name: "Fields" }).click();
    const emailField = page.getByRole("option", { name: /^Email,/ });
    await emailField.getByRole("button", { name: "Field menu" }).click();
    await emailField.getByRole("menuitem", { name: /^Delete/ }).click();
    await button("Save").click();
    await button("Test form").click();
    await formName.waitFor();
    assert.equal(await email.count(), 0);
    await formName.fill("New visitor");
    await form.getByRole("button", { name: "Save practice submission", exact: true }).click();
    await form.getByText(/Thanks, your answers were sent/).waitFor();
    await form.getByTitle("Close", { exact: true }).click();

    await page.getByRole("tab", { name: /^Records/ }).click();
    await page.getByRole("columnheader", { name: "Email (retired)" }).waitFor();
    const newRecord = page.getByRole("row").filter({ hasText: "New visitor" });
    await newRecord.waitFor();
    assert.equal(await newRecord.getByRole("cell").nth(2).textContent(), "");
    const search = page.getByRole("textbox", { name: "Search records" });
    await search.fill("qa-visitor@example.test");
    await page.getByText("1 record matches", { exact: true }).waitFor();
    await page.getByRole("cell", { name: "qa-visitor@example.test", exact: true }).waitFor();
    assert.equal(await newRecord.count(), 0);
    const csv = await exportCsv();
    assert.match(csv, /^Confirmation,Name,Email \(retired\),Source,Received \(UTC\)\r\n/);
    assert.match(csv, /,QA Visitor,qa-visitor@example\.test,practice,/);
    assert.doesNotMatch(csv, /New visitor/);
    await shot(142);
    console.log("#142: removed Email remains visible and exportable in filtered Records; new submissions leave it blank");

    await button("Events").click();
    await page.getByRole("navigation", { name: "Events" }).getByRole("button", { name: "New event" }).click();
    const location = page.getByRole("textbox", { name: /^Location/ });
    const dirty = page.getByText("Unsaved changes", { exact: true });
    const closed = page.locator("[data-event-summary]").getByText("Closed by hand", { exact: true });
    await name.fill("QA Community Workshop");
    await location.fill("Community room");
    await button("Create").click();
    await button("Close registration").waitFor();
    await name.fill("Unreviewed QA title");
    await location.fill("Unreviewed location");
    await button("Dark").click();
    await button("Close registration").click();
    await closed.waitFor();
    await dirty.waitFor();
    assert.equal(await name.inputValue(), "Unreviewed QA title");
    assert.equal(await location.inputValue(), "Unreviewed location");
    await shot(143);

    await page.reload();
    await button("Events").click();
    await closed.waitFor();
    assert.equal(await name.inputValue(), "QA Community Workshop");
    assert.equal(await location.inputValue(), "Community room");
    await name.fill("Another unsaved title");
    await location.fill("Another unsaved location");
    await button("Reopen").click();
    await button("Close registration").waitFor();
    await dirty.waitFor();
    assert.equal(await name.inputValue(), "Another unsaved title");
    assert.equal(await location.inputValue(), "Another unsaved location");

    await page.reload();
    await button("Events").click();
    await button("Close registration").waitFor();
    assert.equal(await name.inputValue(), "QA Community Workshop");
    assert.equal(await location.inputValue(), "Community room");
    assert.equal(await closed.count(), 0);
    assert.equal(await dirty.count(), 0);
    console.log("#143: Close and Reopen preserve unrelated edits in memory and persist only registration across reloads");
  } finally {
    await browser.close();
  }
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
