// Use disposable Rust-backed editor, published runner, and clean import server.
// Set PLAYWRIGHT_MODULE to the absolute path to the installed playwright package.
const assert = require("node:assert/strict");
const { readFile, mkdir, writeFile } = require("node:fs/promises");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [editor, scheduler, runner, clean, evidence] = process.argv.slice(2);
for (const url of [editor, scheduler, runner, clean]) assert.equal(new URL(url).hostname, "127.0.0.1");

async function api(command, body = {}, base = editor) {
  const response = await fetch(`${base}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const result = await response.text();
  assert.ok(response.ok, `${command}: ${result}`);
  return JSON.parse(result);
}

async function saveFixture(name, file, edit = () => {}, base = editor) {
  const workflow = JSON.parse(await readFile(join(__dirname, "../../docs/examples/cli", file)));
  workflow.id = (await api("workflow_create", { name }, base)).id;
  workflow.name = name;
  edit(workflow);
  await api("workflow_save", { workflow }, base);
  return workflow;
}

const button = (page, name) => page.getByRole("button", { name, exact: true });
const row = (page, name) => page.getByRole("navigation", { name: "Workflows", exact: true }).getByRole("button", { name, exact: true });
const node = (page, id) => page.locator(`.react-flow__node[data-id="${id}"]`);
async function palette(page, query, action) {
  await button(page, "Command menu").click();
  await page.getByRole("combobox").fill(query);
  await page.getByRole("option", { name: action, exact: true }).click();
}

async function verify() {
  await mkdir(evidence, { recursive: true });
  const browser = await chromium.launch({ args: ["--disable-gpu"] });
  const context = await browser.newContext({
    viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2, locale: "en-GB",
    recordVideo: process.env.QA_VIDEO ? { dir: evidence, size: { width: 1440, height: 810 } } : undefined,
  });
  const page = await context.newPage();
  page.setDefaultTimeout(12000);
  const shot = async (name, target = page) => {
    const fit = target.getByTitle("Fit view (F)", { exact: true });
    if (!(await target.getByRole("dialog").count()) && await fit.isVisible()) {
      await fit.click();
      await target.waitForTimeout(300);
    }
    await target.screenshot({ path: join(evidence, `${name}.jpg`), quality: 85, type: "jpeg", animations: "disabled" });
    await writeFile(join(evidence, `${name}.aria.txt`), await target.locator("body").ariaSnapshot());
  };
  const marker = require("node:crypto").randomUUID().slice(0, 6);
  const dwell = async () => { if (process.env.QA_VIDEO) await page.waitForTimeout(4000); };

  try {
    const shout = await saveFixture(`Shout QA ${marker}`, "shout.json");
    for (const [name, text] of [["Shout sample", "Maya"], ["Excluded sample", "Jordan"]]) {
      await api("test_save", { case: {
        workflowId: shout.id, name, triggerNode: "start", input: { text }, redact: [],
        expectations: [{ kind: "shown", node: "show", title: "Shouted", value: `${text.toUpperCase()}!` }],
      } });
    }
    const runId = await api("run_workflow", { workflowId: shout.id, input: { text: "original success" } });
    await page.goto(editor);
    await row(page, shout.name).click();
    await button(page, "Preview").click();
    const openSuccess = button(page, "Open run #1");
    await openSuccess.waitFor();
    await openSuccess.focus();
    await page.keyboard.press("Enter");
    await page.getByText("ORIGINAL SUCCESS!", { exact: true }).waitFor();
    assert.equal((await api("run_list", { workflowId: shout.id }))[0].id, runId);

    if (!process.env.QA_ONLY || process.env.QA_ONLY === "238") {
      assert.equal((await api("bundle_export", { id: shout.id })).tests, undefined);
      await palette(page, "Export with saved tests", "Export with saved tests…");
      const review = page.getByRole("dialog", { name: "Review saved tests" });
      await review.getByText("Shout sample", { exact: true }).click();
      await review.getByText(/"text": "Maya"/).waitFor();
      assert.ok(await button(review, "Export selected tests").isDisabled());
      await review.getByRole("checkbox", { name: "Include Shout sample" }).check();
      await shot("i238-reviewed-tests");
      const [download] = await Promise.all([page.waitForEvent("download"), button(review, "Export selected tests").click()]);
      const bundle = JSON.parse(await readFile(await download.path()));
      assert.deepEqual(bundle.tests.map((test) => test.name), ["Shout sample"]);
      const imported = await api("bundle_import", { bundle }, clean);
      const restored = await api("test_list", { workflowId: imported.workflowId }, clean);
      assert.deepEqual(restored.map((test) => test.name), ["Shout sample"]);
      const report = await api("test_run", { workflowId: imported.workflowId }, clean);
      assert.equal(report.passed, 1, JSON.stringify(report));
      console.log("PASS #238 default export, review and download, clean-profile import and test run");
    }

    if (!process.env.QA_ONLY || process.env.QA_ONLY === "249") {
      await palette(page, "Duplicate as draft", "Duplicate as draft");
      await row(page, `${shout.name} (copy)`).waitFor();
      const copy = (await api("workflow_list")).find((workflow) => workflow.name === `${shout.name} (copy)`);
      assert.equal(copy.triggersEnabled, false);
      assert.deepEqual(await api("test_list", { workflowId: copy.id }), []);
      assert.deepEqual(await api("run_list", { workflowId: copy.id }), []);
      assert.deepEqual((await api("workflow_load", { id: copy.id })).nodes, shout.nodes);
      await page.getByText(/Workflow references are kept/).waitFor();
      await shot("i249-duplicate-draft");
      const original = row(page, shout.name);
      await original.hover();
      await original.locator("..").getByTitle("Duplicate as draft", { exact: true }).click();
      await row(page, `${shout.name} (copy) (2)`).waitFor();
      console.log("PASS #249 command menu, sidebar, draft naming, History and tests stay with original");
    }

    if (!process.env.QA_ONLY || process.env.QA_ONLY === "242") {
      const failed = await saveFixture(`Failed QA ${marker}`, "shout.json", (workflow) => {
        workflow.nodes.find((step) => step.id === "upper").config.script = "throw \"Synthetic failure\";";
      });
      const failedRun = await api("run_workflow", { workflowId: failed.id, input: { text: "original failure" } });
      await page.reload();
      await row(page, failed.name).click();
      if (await button(page, "Preview").isVisible()) await button(page, "Preview").click();
      const openFailure = button(page, "Open run #1");
      await openFailure.waitFor();
      await page.locator(".history-row").getByRole("checkbox").focus();
      await page.keyboard.press("Tab");
      assert.ok(await openFailure.evaluate((element) => element === document.activeElement));
      await page.keyboard.press("Enter");
      await page.getByText(/Synthetic failure/).first().waitFor();
      assert.equal(await openFailure.getAttribute("aria-expanded"), "true");
      assert.deepEqual((await api("run_list", { workflowId: failed.id })).map((run) => run.id), [failedRun]);
      await shot("i242-open-failed-run");
      console.log("PASS #242 keyboard opens original success and failure without replay");
    }

    if (!process.env.QA_ONLY || process.env.QA_ONLY === "247") {
      const routine = await saveFixture(`Report QA ${marker}`, "notion-catch-up.json", (workflow) => {
        workflow.nodes = workflow.nodes.filter((step) => ["morning", "show"].includes(step.id));
        workflow.edges = [{ id: "report", source: "morning", sourcePort: "out", target: "show", targetPort: "in" }];
        workflow.nodes[0].config = { cron: "15 */2 * * *", timezone: "UTC" };
      }, scheduler);
      await page.goto(scheduler);
      await row(page, routine.name).click();
      await node(page, "morning").click();
      const cron = page.getByRole("textbox", { name: "Cron expression" });
      assert.equal(await cron.inputValue(), "15 */2 * * *");
      await cron.fill("0 9 * * 2");
      await button(page, "Use days and time").click();
      await button(page, "Thu").click();
      await page.getByLabel("Time", { exact: true }).fill("08:30");
      await page.getByLabel("Time zone", { exact: true }).fill("Asia/Singapore");
      await page.getByText("Next run times · Asia/Singapore", { exact: true }).waitFor();
      await page.locator(".trigger-time").first().getByText(/(Tue|Thu).*08:30/).waitFor();
      await shot("i247-schedule");
      await button(page, "Advanced: cron").click();
      assert.equal(await cron.inputValue(), "30 8 * * 2,4");
      await button(page, "Publish").click();
      await button(page.getByRole("dialog"), "Publish").click();
      console.log("PASS #247 advanced expression, weekday and time controls, Singapore preview, publish");
    }

    if (!process.env.QA_ONLY || process.env.QA_ONLY === "239") {
      const workshop = await api("template_use", { id: "workshop-signup" }, scheduler);
      await api("routine_publish", { workflowId: workshop.workflowId }, scheduler);
      const guest = await context.newPage();
      const book = async (guests) => {
        await guest.goto(`${runner}/forms/workshop`);
        await guest.getByLabel("Your name").fill("Grace Example");
        await guest.getByLabel("Email").fill("grace@example.test");
        await guest.getByLabel("Session").selectOption({ label: "Afternoon (1–4)" });
        await guest.getByLabel("Guests").fill(guests);
        await button(guest, "Save my seat").click();
      };
      await book("-2");
      await guest.getByText("Enter a whole number of zero or more", { exact: true }).waitFor();
      await shot("i239-guest-count", guest);
      await book("1.5");
      await guest.getByText("Enter a whole number of zero or more", { exact: true }).waitFor();
      await book("0");
      await guest.getByText(/booked .* for 1 person/).waitFor();
      await book("2");
      await guest.getByText(/booked .* for 3 people/).waitFor();
      await guest.close();
      console.log("PASS #239 published page rejects -2 and 1.5, accepts 0 and 2");
    }

    if (!process.env.QA_ONLY || process.env.QA_ONLY === "251") {
      const app = await api("mini_app_save", { app: {
        name: `Contact QA ${marker}`,
        fields: [{ name: "name", label: "Name", type: "text", required: true }, { name: "email", label: "Email", type: "email", required: true }],
        settings: {},
      } });
      await page.goto(editor);
      await button(page, "Mini apps").click();
      await page.getByRole("navigation", { name: "Mini apps" }).getByText(app.name, { exact: true }).click();
      await dwell();
      await button(page, "Test form").click();
      const panel = page.getByRole("complementary", { name: "Test form" });
      await dwell();
      await panel.getByLabel("Name").fill("Grace Example");
      await panel.getByLabel("Email").fill("grace@example.test");
      await dwell();
      await button(panel, "Check answers").click();
      await panel.getByRole("status").getByText(/Nothing was saved/).waitFor();
      assert.equal((await api("mini_app_get", { id: app.id })).records, 0);
      await shot("i251-check-form");
      await dwell();
      await button(panel, "Save practice submission").click();
      await panel.getByText("Practice submission saved", { exact: true }).waitFor();
      await dwell();
      await button(panel, "View practice record").click();
      await page.getByText("Grace Example", { exact: true }).first().waitFor();
      assert.equal((await api("mini_app_get", { id: app.id })).records, 1);
      await dwell();
      console.log("PASS #251 check writes nothing and practice uses the same answers");
    }

    if (!process.env.QA_ONLY || process.env.QA_ONLY === "252") {
      const notion = await saveFixture(`Feedback QA ${marker}`, "notion-catch-up.json", (workflow) => {
        workflow.nodes.find((step) => step.id === "notion").config = { hours: 168, catchUp: true };
      });
      await page.goto(editor);
      await row(page, notion.name).click();
      await node(page, "notion").click();
      await button(page, "Connect Notion").click();
      await page.getByLabel("Token", { exact: true }).fill("ntn_demo_token");
      assert.equal(await page.getByText("Allow approved Notion writes", { exact: true }).count(), 0);
      await button(page, "Check and save").click();
      const pick = button(page, "Use Customer Feedback");
      await pick.waitFor();
      await page.emulateMedia({ colorScheme: "dark" });
      await page.locator("html.dark").waitFor();
      await shot("i252-notion-connection");
      await pick.click();
      await button(page, "Preview").click();
      await page.getByTitle("Run with these inputs (⌘↵)", { exact: true }).click();
      await page.locator(".history-row .run-mark[data-status=done]").first().waitFor();
      await page.getByText("What changed in Notion", { exact: true }).first().waitFor();
      await shot("i252-notion-preview");
      const runs = await api("run_list", { workflowId: notion.id });
      assert.equal(runs[0].status, "succeeded");
      console.log("PASS #252 read-only connection, explicit one-database choice, real Preview read");
    }
  } catch (error) {
    await page.screenshot({ path: join(evidence, "failed.jpg"), quality: 85, type: "jpeg" }).catch(() => {});
    await writeFile(join(evidence, "failed.aria.txt"), await page.locator("body").ariaSnapshot().catch(String));
    throw error;
  } finally {
    await context.close();
    await browser.close();
  }
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
