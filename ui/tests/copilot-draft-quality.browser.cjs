// Runs Copilot in Chrome against the real backend and a scripted loopback model.
// Usage: node ui/tests/copilot-draft-quality.browser.cjs UI_URL RUNNER_URL EVIDENCE_DIR
const assert = require("node:assert/strict");
const { once } = require("node:events");
const { createServer } = require("node:http");
const { writeFile } = require("node:fs/promises");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [base, runner, media] = process.argv.slice(2);
for (const url of [base, runner]) assert.equal(new URL(url).hostname, "127.0.0.1");
const baseline = process.env.MINICODER_BASELINE === "1";
const echoPrompt = "I want a little tool where I type a message, hit Run and see the exact same thing back. Keep it local; no AI.";
const signupPrompt = "Create a workshop signup form with required Name and Email and optional dietary notes. After submission, show a thank-you message. Don't email anyone, use AI or publish it for me.";
const rsvpPrompt = "Build a workflow that starts when someone submits a form called Workshop RSVP. The form asks for required Name (text), required Email (email), and required Guests (number of additional people). The workflow should add 1 to Guests to include the person filling in the form, and display a confirmation with their name and the total on the page after submission. Example: Maya with 2 additional guests should see Maya and a total of 3. Use only the form, a calculation, and on-screen output. Do not send email, write files, or use AI.";

const field = (name, label, type, required = true) => ({ name, label, type, required });
const nameField = field("name", "Name", "text");
const emailField = field("email", "Email", "email");
const node = (id, kind, config = {}) => ({ id, kind, label: null, config: JSON.stringify(config) });
const draft = (name, nodes) => ({
  name,
  nodes,
  edges: nodes.slice(1).map((step, index) => ({
    source: nodes[index].id, sourcePort: "out", target: step.id, targetPort: "in",
  })),
  question: null, unsupported: null, template: null,
});
const echoStart = node("start", "trigger.manual", { fields: [field("message", "Message", "text")] });
const show = node("show", "output.display", { title: "Result", format: "text" });
const echoBad = draft("Echo draft", [echoStart, node("show", "output.display")]);
const echoGood = draft("Exact echo", [
  echoStart, node("message", "data.set", { value: "{{ input.message }}" }), show,
]);
const instructions = {
  ...draft("", []),
  question: "Please enter your name and email, and provide any dietary notes if necessary. After submission, you will receive a thank-you message.",
};
const signup = draft("Workshop Signup", [
  node("signup", "trigger.form", {
    title: "Workshop Signup", path: "qa-signup", thanks: "Thank you for signing up.",
    fields: [nameField, emailField, field("dietary_notes", "Dietary notes", "long_text", false)],
  }),
]);
const rsvpBad = draft("Incomplete RSVP", [
  node("form", "trigger.form", {
    title: "Tell us what you think", path: "qa-incomplete",
    respond: "right away",
    fields: [nameField, { ...emailField, required: false }, field("message", "Message", "long_text")],
  }),
  node("add_guests", "logic.code", { script: "// Add guest calculation\ninput" }), show,
]);
const rsvpGood = draft("Workshop RSVP", [
  node("form", "trigger.form", {
    title: "Workshop RSVP", path: "qa-workshop-rsvp", respond: "with the result",
    fields: [nameField, emailField, field("guests", "Guests", "number")],
  }),
  node("calculate", "data.transform", { template: "{{ input.name }} booked for {{ input.guests + 1 }} people." }),
  show,
]);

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
      ...(process.env.MINICODER_RECORD_VIDEO && !baseline && {
        recordVideo: { dir: media, size: { width: 960, height: 540 } },
      }),
    });
    const page = await context.newPage();
    page.setDefaultTimeout(25000);
    page.on("pageerror", (error) => console.error(error.message));
    const button = (name, target = page) => target.getByRole("button", { name, exact: typeof name === "string" });
    const shot = async (name, target = page) => {
      const fit = target.getByTitle("Fit view (F)", { exact: true });
      if (await fit.isVisible()) await fit.click();
      await target.screenshot({ path: join(media, name + ".jpg"), quality: 85, animations: "disabled" });
      await writeFile(join(media, name + ".aria"), await target.locator("body").ariaSnapshot());
      if (target === page && page.video()) await page.waitForTimeout(1400);
    };
    await page.goto(base);
    await button("Greet").waitFor();
    async function describe(prompt, ...script) {
      replies = script;
      await page.getByTitle("New workflow (⌘N)", { exact: true }).click();
      await button(/Describe a workflow/).click();
      await page.getByPlaceholder(/^Describe a workflow,/).fill(prompt);
      const response = page.waitForResponse((r) => r.url().endsWith("/api/copilot_describe"));
      await page.getByTitle("Generate workflow", { exact: true }).click();
      const stream = await (await response).text();
      const event = [...stream.matchAll(/^event: (result|error)\r?\ndata: (.+)$/gm)].at(-1);
      assert.ok(event, stream);
      return { type: event[1], ...JSON.parse(event[2]) };
    }
    async function preview(message) {
      await button("Preview").click();
      await page.locator("input[id^=in-],textarea[id^=in-]").first().fill(message);
      await page.getByTitle("Run with these inputs (⌘↵)", { exact: true }).click();
      const output = page.locator(".display-card-body").first();
      await output.filter({ hasText: message }).waitFor();
      return output.textContent();
    }
    const echo = await describe(echoPrompt, echoBad);
    assert.equal(echo.type, "result");
    if (baseline) {
      assert.deepEqual(echo.warnings, []);
      assert.match(await preview("Rain or shine 42!"), /"message":/);
    } else {
      await page.getByText(/Display may show the whole input/).waitFor();
      await shot("i226-exact-text-warning");
    }

    const form = baseline ? await describe(signupPrompt, instructions) : await describe(signupPrompt, instructions, signup);
    if (baseline) {
      assert.equal(form.kind, "question");
      await page.getByText(/Please enter your name and email/).waitFor();
    } else {
      assert.equal(form.type, "result");
      assert.equal(form.attempts, 2);
      await page.getByText("Workshop Signup", { exact: true }).first().waitFor();
      assert.deepEqual(form.nodes[0].config.fields.map((item) => [item.name, item.required]), [
        ["name", true], ["email", true], ["dietary_notes", false],
      ]);
      await button("Preview").click();
      await shot("i227-signup-drafted");
    }

    const incomplete = await describe(rsvpPrompt, rsvpBad);
    assert.equal(incomplete.type, "result");
    if (baseline) {
      assert.equal(incomplete.warnings.length, 1);
      assert.match(incomplete.warnings[0], /leaves it optional/);
    } else {
      for (const warning of [/missing the requested “guests” field/, /passes the submitted answers through unchanged/, /respond with the result/]) {
        await page.getByText(warning).waitFor();
      }
      await shot("i228-incomplete-rsvp-warning");
      const exact = await describe(echoPrompt, echoGood);
      assert.deepEqual(exact.warnings, [], JSON.stringify(exact));
      for (const sample of ["Rain or shine 42!", '{"ok":true}']) {
        // A fresh run replaces the output in the same Preview.
        if (await page.locator("input[id^=in-]").count()) {
          await page.locator("input[id^=in-]").first().fill(sample);
          await page.getByTitle("Run with these inputs (⌘↵)", { exact: true }).click();
          await page.locator(".display-card-body").getByText(sample, { exact: true }).waitFor();
        } else {
          assert.equal(await preview(sample), sample);
        }
      }
      await shot("i226-exact-text-preview");
      const rsvp = await describe(rsvpPrompt, rsvpGood);
      assert.equal(rsvp.type, "result");
      assert.deepEqual(rsvp.nodes.map((step) => step.kind), ["trigger.form", "data.transform", "output.display"]);
      await button("Publish").click();
      const panel = page.getByRole("dialog", { name: "Routine" });
      await button("Publish", panel).click();
      const link = panel.locator("[data-form-link] a").first();
      await link.waitFor();
      const url = await link.getAttribute("href");
      assert.equal(new URL(url).origin, runner);
      const guest = await context.newPage();
      assert.equal((await guest.goto(url)).status(), 200);
      assert.deepEqual(rsvp.nodes[0].config.fields.map((item) => [item.name, item.type, item.required]), [
        ["name", "text", true], ["email", "email", true], ["guests", "number", true],
      ]);
      for (const [fieldName, type] of [["name", "text"], ["email", "email"], ["guests", "text"]]) {
        const input = guest.locator('[name="' + fieldName + '"]');
        assert.equal(await input.getAttribute("type"), type);
        assert.equal(await input.evaluate((element) => element.required && element.validity.valueMissing), true);
      }
      assert.equal(await guest.locator('[name="guests"]').getAttribute("inputmode"), "decimal");
      await guest.locator('[name="name"]').fill("Maya");
      await guest.locator('[name="email"]').fill("maya@example.test");
      await guest.locator('[name="guests"]').fill("2");
      await shot("i228-required-guest-fields", guest);
      await guest.locator("button[type=submit]").click();
      await guest.getByText("Maya booked for 3 people.", { exact: true }).waitFor();
      await shot("i228-guest-calculated-total", guest);
      await guest.close();
    }

    assert.equal(replies.length, 0);
    assert.equal(calls, baseline ? 3 : 6);
    console.log(JSON.stringify({ baseline, calls, guestTotal: baseline ? undefined : "Maya booked for 3 people.", echo: echo.warnings, clarification: form.kind || form.attempts, rsvp: incomplete.warnings }));
    const video = page.video();
    await context.close();
    if (video) await video.saveAs(join(media, "copilot-walkthrough.webm"));
  } finally {
    await browser.close();
    model.close();
  }
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
