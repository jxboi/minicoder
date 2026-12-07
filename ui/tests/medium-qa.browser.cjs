// Run against the Rust-backed browser with --memory, seeded examples, a fixed
// local Form port and MINICODER_NOTION_API pointing at scripts/notion-standin.mjs.
// PLAYWRIGHT_MODULE points at a local Playwright installation with Chrome.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15911", formUrl = "http://127.0.0.1:15913/forms/workshop", media = "docs/media"] = process.argv.slice(2);
for (const url of [base, formUrl]) assert.equal(new URL(url).hostname, "127.0.0.1");

async function verify() {
  const browser = await chromium.launch({ channel: "chrome" });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2 });
    page.setDefaultTimeout(10000);
    const button = (name) => page.getByRole("button", { name, exact: true });
    const shot = (issue) => page.screenshot({ path: `${media}/qa-${issue}.jpg`, quality: 85, animations: "disabled" });
    async function call(command, data = {}, expected = true) {
      const response = await page.request.post(`${base}/api/${command}`, { data });
      const result = await response.json();
      assert.equal(response.ok(), expected, JSON.stringify(result));
      return result;
    }
    const graphNode = (id, kind, config, x, y = 0, label) => ({ id, kind, config, position: { x, y }, label });
    const edge = (source, target, sourcePort = "out") => ({ id: source + "-" + target, source, target, sourcePort, targetPort: "in" });
    async function save(name, nodes, edges) {
      const stub = await call("workflow_create", { name });
      const workflow = { ...stub, nodes, edges };
      await call("workflow_save", { workflow });
      return workflow;
    }
    const open = async (name) => { await page.getByRole("navigation").getByRole("button", { name, exact: true }).click(); };
    const run = async () => { await page.getByTitle("Run with these inputs (⌘↵)").click(); };
    const fit = async () => { await page.getByTitle("Fit view (F)").click(); };
    const editor = async () => { await button("Editor").click(); };
    const preview = async () => { await button("Preview").click(); };

    await page.goto(base);
    await page.getByTitle("New from template").click();
    await page.getByRole("dialog", { name: "New from template" }).getByRole("button", { name: /Echo hook/ }).click();
    const report = page.getByRole("dialog", { name: "Created from template" });
    await report.waitFor();
    assert.equal(await page.evaluate(() => document.activeElement.textContent.trim()), "Open workflow");
    for (const key of ["Tab", "Tab", "Shift+Tab"]) {
      await page.keyboard.press(key);
      assert.equal(await report.evaluate((dialog) => dialog.contains(document.activeElement)), true);
    }
    await shot(129);
    await page.keyboard.press("Escape");
    await report.waitFor({ state: "hidden" });
    await page.waitForFunction(() => document.activeElement?.closest("[data-workflow-id]") !== null);
    assert.equal(await page.getByRole("heading", { name: "Inputs", exact: true }).count(), 0);
    const bundle = await call("bundle_export", { id: "cli-greet" });
    const chooser = page.waitForEvent("filechooser");
    await page.getByTitle("Import a .minicoder file").click();
    await (await chooser).setFiles({ name: "fixture.minicoder", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(bundle)) });
    const importReport = page.getByRole("dialog", { name: "Import summary" });
    await importReport.waitFor();
    assert.equal(await page.evaluate(() => document.activeElement.textContent.trim()), "Open workflow");
    await page.keyboard.press("Shift+Tab");
    assert.ok(await importReport.evaluate((dialog) => dialog.contains(document.activeElement)));
    await importReport.getByRole("button", { name: "Open workflow" }).click();
    await importReport.waitFor({ state: "hidden" });
    console.log("#129 template and import modal focus passed");

    const connection = (await call("notion_connect", { token: "ntn_demo_token" }))[0];
    const notionLink = "https://www.notion.so/Private-digest-archive-5ce2251ec83148789df0885c5888197c";
    await call("notion_resolve_write_target", { connection: connection.name, input: notionLink, allowDatabase: true }, false);
    await call("notion_connect", { token: "ntn_demo_token", approvedWrites: true, reconnect: connection.id });
    const source = await call("notion_resolve_write_target", {
      connection: connection.name, input: "2f1e9c4a-0b7d-4c1e-9a55-3d2b8e6f7a10", allowDatabase: true,
    });
    assert.equal(source.name, "Customer Feedback");
    assert.equal(source.targetKind, "data_source");
    const notion = await save("QA Notion target", [
      graphNode("manual", "trigger.manual", {}, 0),
      graphNode("write", "output.notion_create_page", { connection: connection.name, title: "Synthetic QA digest" }, 275),
    ], [edge("manual", "write")]);
    await page.reload();
    await open(notion.name);
    await fit();
    await page.locator('[data-id="write"]').click();
    await page.getByRole("textbox", { name: "Notion target" }).fill(notionLink);
    await button("Resolve").click();
    await page.getByText("Private digest archive · Page · Acme", { exact: true }).waitFor();
    await shot(130);
    await button("Use this target").click();
    await page.waitForFunction(async ({ base, id }) => {
      const response = await fetch(`${base}/api/workflow_load`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ id }) });
      return (await response.json()).nodes?.find((node) => node.id === "write")?.config.target === "5ce2251ec83148789df0885c5888197c";
    }, { base, id: notion.id });
    console.log("#130 write grant, named page and database, and fixed persisted target passed");

    const answers = await save("QA answers and branches", [
      graphNode("start", "trigger.manual", {}, 0),
      graphNode("ask", "logic.ask", { message: "Enter synthetic contact details", fields: [
        { label: "Email", name: "email", type: "email", required: true },
        { label: "Note", name: "note", type: "long_text" },
      ] }, 260),
      graphNode("show", "output.display", { title: "Submitted answers" }, 520),
      graphNode("expired", "output.display", { title: "Expired branch" }, 520, 120),
    ], [edge("start", "ask"), edge("ask", "show", "answers"), edge("ask", "expired", "timeout")]);
    await page.reload();
    await open(answers.name);
    await fit();
    await preview();
    await run();
    const email = page.getByRole("textbox", { name: /^Email/ });
    const note = page.getByRole("textbox", { name: "Note", exact: true });
    await email.fill("sample@example.test");
    await note.fill("Keep this draft across navigation.");
    await page.getByTitle("What your routines are waiting on you for").click();
    await button("Open run").click();
    await email.waitFor();
    assert.equal(await email.inputValue(), "sample@example.test");
    assert.equal(await note.inputValue(), "Keep this draft across navigation.");
    await page.getByText("Queued", { exact: true }).first().waitFor();
    await shot(131);
    await button("Dark").click();
    await shot(132);
    await button("Light").click();
    await button("Send answers").click();
    await page.getByRole("article").filter({ hasText: "Submitted answers" }).getByText(/sample@example.test/).first().waitFor();
    await page.getByRole("article").filter({ hasText: "Expired branch" }).getByText(/Skipped: this branch/).waitFor();
    await run();
    await email.waitFor();
    assert.equal(await email.inputValue(), "");
    await email.fill("discard@example.test");
    await page.getByTitle("Stop the run (⌘.)").first().click();
    await email.waitFor({ state: "hidden" });
    await run();
    await email.waitFor();
    assert.equal(await email.inputValue(), "");
    await page.getByTitle("Stop the run (⌘.)").first().click();
    await email.waitFor({ state: "hidden" });
    console.log("#131–132 kept unsent values, submitted once, cleared on cancel, and distinguished queued from skipped");

    await open("Shout");
    await editor();
    await fit();
    await preview();
    await page.getByRole("textbox", { name: "Text", exact: true }).fill("Maya");
    await run();
    await page.getByText("MAYA!", { exact: true }).waitFor();
    await editor();
    const upper = page.locator('[data-id="upper"]');
    const box = await upper.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + 12);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 + 24, box.y + 45, { steps: 8 });
    await page.mouse.up();
    assert.equal(await page.getByText("Draft changed since last run", { exact: true }).count(), 0);
    await upper.click();
    await page.getByRole("textbox", { name: "Script", exact: true }).fill('throw "QA edited draft";');
    await preview();
    await page.getByText("From a previous draft", { exact: true }).waitFor();
    await page.getByText("MAYA!", { exact: true }).waitFor();
    await shot(133);
    await run();
    await page.getByText(/QA edited draft/).first().waitFor();
    assert.equal(await page.getByText("From a previous draft", { exact: true }).count(), 0);
    console.log("#133 layout edit stayed current and script edit was marked stale until rerun");

    const form = JSON.parse(fs.readFileSync("docs/examples/cli/workshop-signup.json", "utf8"));
    await save("QA form owner", form.nodes, form.edges);
    await save("QA form retry", form.nodes, form.edges);
    await page.reload();
    await open("QA form owner");
    await page.getByRole("switch", { name: /Turn on: run on/ }).click();
    await button("Live").waitFor();
    assert.equal((await fetch(formUrl)).status, 200);
    await open("QA form retry");
    await page.getByRole("switch", { name: /Turn on: run on/ }).click();
    await button("Form failed to start").waitFor();
    await open("QA form owner");
    await page.getByRole("switch", { name: "Turn this workflow's triggers off" }).click();
    await button("Triggers off").waitFor();
    await open("QA form retry");
    await button("Form failed to start").click();
    await button("Retry").waitFor();
    assert.notEqual(await fetch(formUrl).then((res) => res.status).catch(() => null), 200);
    await shot(134);
    await button("Retry").click();
    await button("Live").waitFor();
    assert.equal((await fetch(formUrl)).status, 200);
    await page.getByRole("switch", { name: "Turn this workflow's triggers off" }).click();
    console.log("#134 released route stayed inactive until explicit Retry restored HTTP 200");
  } finally {
    await browser.close();
  }
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
