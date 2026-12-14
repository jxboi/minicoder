// Run against the disposable Rust backend in the editor-recovery recipe.
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

let base = loopback(process.env.QA_UI);
const graph = loopback(process.env.QA_OUTLOOK);
const mailUi = loopback(process.env.QA_MAIL_UI);
const evidence = process.env.QA_EVIDENCE;
const outage = { status: 503, json: { error: "Temporary service interruption" } };
const button = (scope, name) => scope.getByRole("button", { name, exact: typeof name === "string" });

function loopback(raw) {
  const url = new URL(raw);
  assert.equal(url.protocol, "http:");
  assert.equal(url.hostname, "127.0.0.1");
  return url.origin;
}

async function json(url, body) {
  const response = await fetch(url, body === undefined ? {} : {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  assert.ok(response.ok, `${url} returned ${response.status}`);
  return response.json();
}

const api = (name, body = {}) => json(`${base}/api/${name}`, body);
const sends = () => json(`${graph}/_standin/sent`);

async function failOnce(page, command) {
  await page.route(`**/api/${command}`, (route) => route.fulfill(outage), { times: 1 });
}

async function capture(page, name) {
  if (!evidence) return;
  const fit = page.getByTitle("Fit view (F)", { exact: true });
  if (await fit.isVisible() && !(await page.getByRole("dialog").count())) {
    await fit.click();
    await page.waitForTimeout(250);
  }
  await page.screenshot({
    path: path.join(evidence, `${name}.jpg`),
    type: "jpeg",
    quality: 85,
    animations: "disabled",
  });
  await fs.writeFile(path.join(evidence, `${name}.aria.yml`), await page.locator("body").ariaSnapshot());
}

async function record(page) {
  if (!evidence || !process.env.QA_RECORD) return async () => {};
  const cdp = await page.context().newCDPSession(page);
  const folder = path.join(evidence, "frames");
  await fs.mkdir(folder, { recursive: true });
  const frames = [];
  const writes = [];
  cdp.on("Page.screencastFrame", ({ data, sessionId, metadata }) => {
    void cdp.send("Page.screencastFrameAck", { sessionId }).catch(() => {});
    const file = `frame-${frames.length}.jpg`;
    frames.push({ file, time: metadata.timestamp });
    writes.push(fs.writeFile(path.join(folder, file), data, "base64"));
  });
  await cdp.send("Page.startScreencast", { format: "jpeg", quality: 75, maxWidth: 1280, maxHeight: 720 });
  return async () => {
    await cdp.send("Page.stopScreencast");
    await Promise.all(writes);
    const end = Date.now() / 1000;
    const list = frames.flatMap(({ file, time }, i) => [
      `file '${file}'`, `duration ${Math.max(0.04, (frames[i + 1]?.time ?? end) - time)}`,
    ]);
    list.push(`file '${frames.at(-1).file}'`);
    await fs.writeFile(path.join(folder, "frames.txt"), list.join("\n") + "\n");
  };
}

async function seedOutlook() {
  assert.deepEqual(await sends(), []);
  const signIn = await api("outlook_connect", { clientId: "standin-client", readText: true, sendMail: true });
  assert.equal(new URL(signIn.url).origin, graph);
  const callback = new URL(new URL(signIn.url).searchParams.get("redirect_uri"));
  assert.equal(callback.hostname, "localhost");
  assert.equal(callback.protocol, "http:");
  assert.ok((await fetch(signIn.url)).ok);
  const [connection] = await api("outlook_connect_wait", { id: signIn.id });
  assert.match(connection.scope, /Mail.Send/);
  const workflow = await api("workflow_load", { id: "cli-outlook-replies" });
  Object.assign(workflow.nodes[1].config, {
    account: connection.account, connection: connection.name,
  });
  await api("workflow_save", { workflow });
  await api("routine_publish", { workflowId: workflow.id });

  // A no-keychain server and a separate runner cannot share the Outlook
  // grant. Insert only the Inbox classification in the disposable store.
  const { DatabaseSync } = require("node:sqlite");
  const store = new DatabaseSync(process.env.QA_MAIL_DATABASE);
  try {
    assert.equal(store.prepare("SELECT COUNT(*) AS count FROM reply_items").get().count, 0);
    const now = Date.now();
    store.prepare(`INSERT INTO reply_items
      (id, workflow_id, node_id, conversation_id, state, message_id, received, subject,
       from_name, from_address, link, question, quote, run_id, opened_at, updated_at)
      VALUES (?, ?, 'mail', 'conv-acme', 'open', 'm-acme', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`)
      .run("qa-reply", workflow.id, new Date(now).toISOString(),
        "Will the export fix ship before Friday?", "Priya Shah", "priya@acme.example.test",
        "https://outlook.office365.com/owa/?ItemID=m-acme",
        "Acme asks whether the export fix ships before Friday.",
        "Will the export fix ship before Friday?", "qa-synthetic-run", now, now);
  } finally {
    store.close();
  }
}

async function run(browser, name, check) {
  const context = await browser.newContext({
    viewport: { width: 1440, height: 810 },
    deviceScaleFactor: 2,
    colorScheme: "dark",
  });
  const page = await context.newPage();
  page.setDefaultTimeout(12_000);
  try {
    await check(page);
    console.log(`PASS ${name}`);
  } catch (error) {
    console.error(`FAIL ${name}\n${(await page.locator("body").innerText()).slice(-2400)}`);
    throw error;
  } finally {
    await context.close();
  }
}

async function main() {
  if (evidence) await fs.mkdir(evidence, { recursive: true });
  assert.ok((await fetch(`${base}/api/health`)).ok);
  const browser = await chromium.launch({ channel: "chrome", headless: true });
  try {
    await run(browser, "#198 restore saved workflows in the same window", async (page) => {
      const workflows = await api("workflow_list");
      const greetId = workflows.find((workflow) => workflow.name === "Greet").id;
      await page.addInitScript((id) => localStorage.setItem("minicoder.lastWorkflow", id), greetId);
      await failOnce(page, "workflow_list");
      await page.goto(base);
      const sidebar = page.getByRole("navigation", { name: "Workflows" });
      await sidebar.getByRole("alert").filter({ hasText: "Couldn't load workflows" }).waitFor();
      assert.equal(await button(sidebar, "Greet").count(), 0);
      assert.equal(await page.getByText("Empty canvas", { exact: true }).count(), 0);
      await capture(page, "macbook-qa-198");
      // Chat stays in front while startup restores the last workflow in the background.
      const [restored] = await Promise.all([
        page.waitForResponse((response) => response.url().endsWith("/api/workflow_load")),
        button(sidebar, "Retry").click(),
      ]);
      assert.ok(restored.ok());
      assert.equal((await restored.json()).id, greetId);
      await page.getByLabel("Message Chat").waitFor();
      await button(sidebar, "Greet").waitFor();
      await button(sidebar, "Shout").waitFor();
      assert.equal((await api("workflow_list")).length, workflows.length);
    });

    await run(browser, "#199 retry gallery and #203 show reply-check requirements", async (page) => {
      await page.goto(base);
      await failOnce(page, "template_list");
      const open = page.getByTitle("New from template");
      await open.click();
      const gallery = page.getByRole("dialog", { name: "New from template" });
      await gallery.getByRole("alert").filter({ hasText: "Couldn't load templates" }).waitFor();
      await capture(page, "macbook-qa-199");
      await button(gallery, "Retry").click();
      const reply = gallery.locator('[data-template="outlook-replies"]');
      await reply.getByText("Uses an AI provider", { exact: true }).waitFor();
      const digest = gallery.locator('[data-template="morning-mail"]');
      await digest.waitFor();
      assert.equal(await digest.getByText("Uses an AI provider", { exact: true }).count(), 0);
      await reply.scrollIntoViewIfNeeded();
      await capture(page, "macbook-qa-203-gallery");
      await reply.click();
      const summary = page.getByRole("dialog", { name: "Import summary" });
      await summary.getByText("Also read message text", { exact: true }).waitFor();
      await summary.getByText("Outlook sign-in (Connect Outlook)", { exact: true }).waitFor();
      await capture(page, "macbook-qa-203");
      await button(summary, "Open AI settings").click();
      await page.getByRole("dialog", { name: "Settings" }).waitFor();
      await page.keyboard.press("Escape");
      await open.click();
      await digest.click();
      await summary.getByText("Outlook sign-in (Connect Outlook)", { exact: true }).waitFor();
      assert.equal(await button(summary, "Open AI settings").count(), 0);
      assert.equal(await summary.getByText("Also read message text", { exact: true }).count(), 0);
    });

    await run(browser, "#202 recover a real stored Preview run", async (page) => {
      await page.goto(base);
      await button(page, "Shout").click();
      await page.getByTitle("Fit view (F)").click();
      await button(page, "Preview").click();
      await page.locator("#in-text").fill("history recovery");
      await page.getByTitle("Run with these inputs (⌘↵)").click();
      await page.getByText("HISTORY RECOVERY!", { exact: true }).waitFor();
      const row = page.locator(".history-row").getByText("text: history recovery", { exact: true });
      await row.waitFor();
      // Keep the outage active across background refreshes until the user can retry.
      await page.route("**/api/run_list", (route) => route.fulfill(outage));
      await page.reload();
      await button(page, "Shout").click();
      await button(page, "Preview").click();
      await page.getByRole("alert").filter({ hasText: "Couldn't load run history" }).waitFor();
      await capture(page, "macbook-qa-202");
      await page.unroute("**/api/run_list");
      await button(page, "Retry").click();
      await row.waitFor();
    });

    base = mailUi;
    assert.ok((await fetch(`${base}/api/health`)).ok);
    await seedOutlook();
    await run(browser, "#201 readable close/retry and #200 one-click approval after saving", async (page) => {
      await page.goto(base);
      await button(page, /^Inbox/).click();
      const item = page.locator("li.inbox-reply").first();
      const open = button(item, /^(Draft reply|Edit draft)$/);
      const editor = item.getByRole("textbox", { name: "Reply text" });
      const draft = item.getByRole("region", { name: "Draft reply", exact: true });

      await failOnce(page, "reply_draft");
      await open.click();
      await draft.getByRole("alert").filter({ hasText: "Temporary service interruption" }).waitFor();
      assert.equal(await draft.getByText("Loading the draft…", { exact: true }).count(), 0);
      await capture(page, "macbook-qa-201");
      await button(draft, "Close the draft").click();
      await draft.waitFor({ state: "hidden" });
      await failOnce(page, "reply_draft");
      await open.click();
      await button(draft, "Retry").click();
      await editor.waitFor();

      const proposal = item.getByRole("region", { name: "Reply Waiting for your approval" });
      let proposals = 0;
      await page.route("**/api/reply_propose", (route) => {
        proposals++;
        return route.continue();
      });
      await page.route("**/api/reply_draft_save", (route) => route.fulfill(outage));
      await editor.fill("This save will fail.");
      await button(item, "Send…").click();
      await item.getByText("Not saved", { exact: true }).waitFor();
      await button(item, "Send…").waitFor();
      assert.equal(proposals, 0);
      assert.equal(await proposal.count(), 0);
      assert.deepEqual(await sends(), []);
      await page.unroute("**/api/reply_draft_save");

      const stopRecording = await record(page);
      const pause = () => process.env.QA_RECORD ? page.waitForTimeout(4800) : undefined;
      try {
        const started = Promise.withResolvers();
        const release = Promise.withResolvers();
        await page.route("**/api/reply_draft_save", async (route) => {
          started.resolve();
          await release.promise;
          await route.continue();
        }, { times: 1 });
        await pause();
        await editor.fill("The export fix is still in testing.");
        await started.promise;
        const latest = "The export fix is ready for Friday.";
        await editor.fill(latest);
        await pause();
        await button(item, "Send…").click();
        await button(item, "Preparing approval…").waitFor();
        assert.equal(proposals, 0);
        assert.deepEqual(await sends(), []);
        await pause();
        release.resolve();
        await proposal.getByText(latest, { exact: true }).waitFor();
        assert.equal(proposals, 1);
        assert.deepEqual(await sends(), []);
        await capture(page, "macbook-qa-200");
        await pause();
        await button(proposal, "Approve and send").click();
        await item.getByRole("region", { name: "Reply Sent", exact: true }).waitFor();
        const sent = await sends();
        assert.equal(sent.length, 1);
        assert.equal(sent[0].path, "/v1.0/me/messages/m-acme/reply");
        assert.equal(sent[0].message.body.content, `<div style="white-space:pre-wrap">${latest}</div>`);
        await pause();
      } finally {
        await stopRecording();
      }
    });
  } finally {
    await browser.close();
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
