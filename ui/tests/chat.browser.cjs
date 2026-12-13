// Runs Chat in Chrome against the real backend and a scripted loopback model.
// Usage: node ui/tests/chat.browser.cjs UI_URL EVIDENCE_DIR
const assert = require("node:assert/strict");
const { once } = require("node:events");
const { createServer } = require("node:http");
const { writeFile } = require("node:fs/promises");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [base, media] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");
const field = (name, label, type, required = true) => ({ name, label, type, required });
const nameField = field("name", "Name", "text");
const emailField = field("email", "Email", "email");
const node = (id, kind, config = {}) => ({ id, kind, label: null, config: JSON.stringify(config) });
async function api(command, args = {}) {
  const response = await fetch(base + "/api/" + command, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args),
  });
  const value = await response.json();
  assert.ok(response.ok, JSON.stringify(value));
  return value;
}

async function verify() {
  let replies = [];
  let calls = 0;
  const model = createServer(async (request, response) => {
    for await (const _ of request) { /* Drain the synthetic prompt. */ }
    const reply = request.url === "/api/chat" && replies.shift();
    if (!reply) return response.writeHead(404).end();
    calls++;
    if (reply === "hold") return;
    response.writeHead(200, { "content-type": "application/x-ndjson" });
    response.end(JSON.stringify({ message: { role: "assistant", content: JSON.stringify(reply) }, done: true }) + "\n");
  });
  model.listen(0, "127.0.0.1");
  await once(model, "listening");
  const browser = await chromium.launch(process.env.PLAYWRIGHT_BROWSERS_PATH
    ? { args: ["--disable-gpu"] }
    : { channel: "chrome" });
  try {
    assert.deepEqual(await api("connection_list"), []);
    const settings = await api("ai_settings");
    await api("ai_save_settings", { settings: {
      ...settings, defaultProvider: "ollama", ollamaModel: "qa-fixture",
      ollamaUrl: "http://127.0.0.1:" + model.address().port,
    } });
    const context = await browser.newContext({
      viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2,
      ...(process.env.MINICODER_RECORD_VIDEO && {
        recordVideo: { dir: media, size: { width: 960, height: 540 } },
      }),
    });
    const page = await context.newPage();
    page.setDefaultTimeout(9000);
    page.on("pageerror", (error) => console.error(error.message));
    const button = (name, target = page) => target.getByRole("button", { name, exact: typeof name === "string" });
    const shot = async (name, target = page) => {
      const fit = target.getByTitle("Fit view (F)", { exact: true });
      if (await fit.isVisible()) await fit.click();
      await target.screenshot({ path: join(media, name + ".jpg"), quality: 85, animations: "disabled" });
      await writeFile(join(media, name + ".aria"), await target.locator("body").ariaSnapshot());
      if (target === page && page.video()) await page.waitForTimeout(2300);
    };
    page.on("response", async r => {
      if (r.url().endsWith("/api/chat") && !r.ok()) console.error(await r.text());
    });
    await page.goto(base);
    await button("Greet").waitFor();
    await button("Shout").waitFor();
    const compose = page.getByRole("textbox", { name: "Message Chat" });
    const send = async (text, ...answers) => {
      replies = answers;
      await compose.fill(text);
      if (page.video()) await page.waitForTimeout(1000);
      await button("Send message").click();
    };
    const op = (kind, name, patch, detail, id = "", instruction = "") =>
      ({ kind, name, patch: JSON.stringify(patch), detail, id, instruction });
    const plan = (...operations) => ({ reply: "The workshop, sign-up form and confirmation workflow are connected.", operations });
    const event = "Coding workshop";
    const form = "Workshop registration";
    const flow = "Registration confirmation";
    const miniApp = "workshop-registration";
    if (process.argv.includes("--modules")) {
      const appInput = page.getByLabel("Describe mini app");
      const eventInput = page.getByLabel("Describe event");
      const enter = async (input, text, answer) => {
        replies = [answer];
        await input.fill(text);
        await input.press("Enter");
      };
      const opened = async name => {
        await page.getByRole("region", { name, exact: true }).waitFor();
        assert.equal(await page.locator("input.mini-app-name").inputValue(), name);
      };
      const create = (...operations) => ({ reply: "Ready.", operations });
      const appPrompt = "Create a feedback form with a name, a rating from 1 to 5 and a comment.";
      const fields = [nameField, field("rating", "Rating", "rating"), field("comment", "Comment", "long_text", false)];
      await button("Mini apps").click();
      await button("New mini app").waitFor();
      await appInput.fill(appPrompt);
      await shot("ai-mini-app");
      await enter(appInput, appPrompt, create(op("app", "Feedback", { fields }, "Collect feedback")));
      await opened("Feedback");
      await page.getByRole("tabpanel", { name: "Fields" }).waitFor();
      const [app] = await api("mini_app_list");
      assert.equal(app.published, false);
      assert.deepEqual((await api("mini_app_get", { id: app.id })).fields.map(f => f.type), ["text", "rating", "long_text"]);
      await shot("ai-mini-app-created");
      await button("Create with AI").click();
      await enter(appInput, "Make a contact form", create(op("app", "Contact", { fields: [emailField] }, "Email")));
      await opened("Contact");
      assert.equal((await api("mini_app_list")).length, 2);
      await shot("ai-contact");
      await button("Events").click();
      await button("New event").waitFor();
      const description = "Organize a coding workshop next Saturday from 2 to 4 pm.";
      await eventInput.fill(description);
      await shot("ai-event");
      await enter(eventInput, description, { reply: "How many seats?", operations: [] });
      await page.getByText("How many seats?").waitFor();
      assert.deepEqual(await api("event_list"), []);
      await eventInput.fill("50 people");
      await shot("ai-event-question");
      const next = new Date();
      next.setDate(next.getDate() + (6 - next.getDay() || 7));
      const day = new Intl.DateTimeFormat("sv-SE").format(next);
      const patch = { starts: day + "T14:00", ends: day + "T16:00", quota: 50 };
      await enter(eventInput, "50 people", create(op("event", event, patch, "50 seats")));
      await opened(event);
      const [saved] = await api("event_list");
      assert.equal(saved.quota, 50);
      assert.equal(saved.starts, patch.starts);
      assert.equal(saved.timeZone, await page.evaluate(() => Intl.DateTimeFormat().resolvedOptions().timeZone));
      await shot("ai-event-created");
      await page.emulateMedia({ colorScheme: "dark" });
      await button("Create with AI").click();
      const connected = "Create a meetup with a registration form.";
      await eventInput.fill(connected);
      await shot("ai-event-dark");
      await enter(eventInput, connected, create(op("event", "Meetup", patch, ""), op("app", form, { fields }, "")));
      await page.getByText(/This composer creates one new item/).waitFor();
      await shot("ai-connected");
      await button("Continue in Chat").click();
      assert.equal(await compose.inputValue(), connected);
      assert.equal((await api("event_list")).length, 1);
      assert.equal((await api("mini_app_list")).length, 2);
      await button("Events").click();
      await button("Create with AI").click();
      await enter(eventInput, "Rename workshop", create(op("event", "Renamed", {}, "", saved.id)));
      await page.getByText(/This composer creates one new item/).waitFor();
      assert.equal((await api("event_list"))[0].name, event);
      await enter(eventInput, "Another workshop", create(op("event", event, patch, "")));
      await page.getByText(/already exists/).waitFor();
      await enter(eventInput, "Broken time", create(op("event", "Invalid", { ...patch, ends: patch.starts }, "")));
      await page.getByText(/Ends must be after Starts/).waitFor();
      assert.equal((await api("event_list")).length, 1);
      const started = once(model, "request");
      await enter(eventInput, "Try again", "hold");
      await started;
      await button("Stop").click();
      await page.getByText(/Cancelled/).waitFor();
      assert.equal(await eventInput.inputValue(), "Try again");
      await enter(eventInput, "New meetup", create(op("event", "Meetup", patch, "")));
      await opened("Meetup");
      assert.equal((await api("event_list")).length, 2);
      await button("New event").click();
      await page.getByPlaceholder("Event name").fill("Unsaved draft");
      assert.ok(await button("Create with AI").isDisabled());
      await button("Mini apps").click();
      await button("New mini app").click();
      await page.getByRole("dialog", { name: "New mini app" }).waitFor();
      await context.close();
      console.log("Module creation passed", calls, "model calls", browser.version());
      return;
    }
    await page.getByText("What would you like to build?").waitFor();
    await shot("chat-home");
    await button("Plan an event").click();
    const prompt = await compose.inputValue();
    const date = new Date();
    date.setDate(date.getDate() + (6 - date.getDay() || 7));
    const day = new Intl.DateTimeFormat("sv-SE").format(date);
    const email = {
      miniApp, connection: "", to: "email", approve: true, subject: "Your registration",
      body: "See you at the workshop!", fullSubject: "Workshop full", fullBody: "Sorry, we are full.", onFailure: "fail",
    };
    await send(prompt, plan(
      op("event", event, { starts: day + "T14:00", ends: day + "T16:00", quota: 50 }, "Saturday, 2–4 pm · 50 seats"),
      op("app", form, { fields: [nameField, emailField], settings: { event: { mode: "one", eventId: "@" + event } } }, "Collects names and email addresses for the workshop."),
      op("workflow", flow, {}, "Emails each guest when they register.", "", "Send an email after each Workshop registration submission."),
    ), {
      name: flow, question: null, template: null, unsupported: null,
      nodes: [node("start", "trigger.mini_app", { miniApp, fields: ["name", "email"] }), node("mail", "output.mini_app_email", email)],
      edges: [{ source: "start", sourcePort: "record", target: "mail", targetPort: "record" }],
    });
    await button("Open " + flow).waitFor().catch(async e => { console.error(await page.locator("body").innerText()); throw e; });
    await shot("chat-created");
    const [{ id: eventId, quota }] = await api("event_list");
    assert.equal(quota, 50);
    const [{ id: formId, published }] = await api("mini_app_list");
    assert.equal(published, false);
    const app = await api("mini_app_get", { id: formId });
    assert.equal(app.settings.event.eventId, eventId);
    const workflow = (await api("workflow_list")).find(w => w.name === flow);
    assert.equal(workflow.triggersEnabled, false);
    const load = () => api("workflow_load", { id: workflow.id });
    assert.equal((await load()).nodes[0].config.miniApp, app.slug);
    await button("Rename chat").click();
    await page.getByLabel("Chat title").fill("Workshop planning");
    await button("Save title").click();
    await button("Workshop planning").waitFor();
    await page.reload();
    await button("Workshop planning").click();
    const change = plan(
      op("event", event, { quota: 80 }, "Increase capacity from 50 to 80 seats.", eventId),
      op("app", form, { fields: [...app.fields, field("dietary", "Dietary preferences", "text", false)] }, "Add an optional dietary preferences field.", formId),
      op("workflow", flow, {}, "Include a laptop reminder in the email.", workflow.id, "Remind guests to bring a laptop."),
    );
    change.reply = "Updated the workshop capacity, registration form and confirmation email.";
    const edit = { summary: "Add a reminder", operations: [{ op: "updateNode", id: "mail", config: JSON.stringify({ body: "Bring a laptop." }) }] };
    const followup = "Make it 80 seats, ask about dietary preferences and remind guests to bring a laptop.";
    await send(followup, change, edit);
    await button("Discard").waitFor();
    await shot("chat-review");
    await button("Discard").click();
    await compose.waitFor();
    assert.equal((await api("event_list"))[0].quota, 50);
    assert.equal((await api("mini_app_get", { id: formId })).fields.length, 2);
    await send(followup, change, edit);
    await button("Apply changes").click();
    await page.getByText(change.reply).waitFor();
    assert.equal((await api("event_list"))[0].quota, 80);
    assert.equal((await api("mini_app_get", { id: formId })).fields.length, 3);
    assert.equal((await load()).nodes[1].config.body, "Bring a laptop.");
    await shot("chat-edited");
    await page.emulateMedia({ colorScheme: "dark" });
    await shot("chat-dark");
    await button("Open " + flow).last().click();
    await button("Edit in Chat").waitFor();
    await shot("chat-workflow");
    await button("Edit in Chat").click();
    await page.getByText("What would you like to change?").waitFor();
    await send("Rename this to Guest reminder", plan(op("workflow", "Guest reminder", {}, "Rename workflow.", workflow.id)));
    await button("Open Guest reminder").waitFor();
    assert.equal((await load()).name, "Guest reminder");
    await button("Workshop planning").click();
    await button("Open " + form).last().click();
    await button("Edit in Chat").waitFor();
    await shot("chat-form");
    await button("Workshop planning").click();
    await button("Open " + event).last().click();
    await button("Edit in Chat").waitFor();
    await shot("chat-event");
    await button("Workshop planning").click();
    await button("Delete chat").click();
    await button("Delete").click();
    await button("Workshop planning").waitFor({ state: "hidden" });
    assert.equal((await api("event_list"))[0].quota, 80);
    // A local-only listener lets us test a real run without connecting Outlook.
    await send("Show every new workshop registration on screen", {
      reply: "Added a local display workflow.",
      operations: [op("workflow", "Registration display", {}, "Display the submitted record.", "", "Show each workshop registration record.")],
    }, {
      name: "Registration display", question: null, template: null, unsupported: null,
      nodes: [node("start", "trigger.mini_app", { miniApp, fields: ["name", "email", "dietary"] }), node("show", "output.display", { title: "Registration" })],
      edges: [{ source: "start", sourcePort: "record", target: "show", targetPort: "in" }],
    });
    await button("Open Registration display").waitFor();
    const { id: workflowId } = (await api("workflow_list")).find(w => w.name === "Registration display");
    await api("triggers_enable", { workflowId });
    await api("mini_app_submit", { id: formId, values: { name: "Maya", email: "maya@example.test" } });
    let runs = [];
    for (let i = 0; i < 40 && !runs.length; ++i) {
      await page.waitForTimeout(100);
      runs = await api("run_list", { workflowId });
    }
    assert.equal(runs.length, 1);
    assert.equal(runs[0].status, "succeeded");
    assert.equal((await api("event_list"))[0].seatsTaken, 1);
    await api("triggers_disable", { workflowId });
    assert.equal(replies.length, 0);
    console.log("Chat verification passed", calls, "model calls", browser.version());
    await context.close();
  } finally {
    await browser.close();
    model.close();
  }
}
verify().catch(e => { console.error(e); process.exitCode = 1; });
