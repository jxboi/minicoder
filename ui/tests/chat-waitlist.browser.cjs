// The Christmas request from docs/PEOPLE-AND-LISTS-PLAN.md, Phase 0, in Chrome
// against the real backend and a scripted loopback model: a setting the app
// doesn't have reads plainly and saves nothing; a misplaced waitlist becomes an ordered event list.
// Usage: node ui/tests/chat-waitlist.browser.cjs UI_URL EVIDENCE_DIR
// MINICODER_SCREENCAST=1 also saves DevTools screencast frames to EVIDENCE_DIR/frames.
const assert = require("node:assert/strict");
const { once } = require("node:events");
const { createServer } = require("node:http");
const { mkdir, writeFile } = require("node:fs/promises");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [base, media] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");
async function api(command, args = {}) {
  const response = await fetch(base + "/api/" + command, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args),
  });
  const value = await response.json();
  assert.ok(response.ok, JSON.stringify(value));
  return value;
}

const prompt = "Build a registration form with name, phone, email and address. Auto generate a customer id. " +
  "It's for a Christmas event from 15 to 30 December. Only 30 places; add the rest to a waitlist.";
const field = (name, label, type) => ({ name, label, type, required: true });
const fields = [field("name", "Name", "text"), field("phone", "Phone", "phone"), field("email", "Email", "email"), field("address", "Address", "long_text")];
const op = (kind, name, patch, detail) => ({ kind, name, patch: JSON.stringify(patch), detail, id: "", instruction: "" });
const christmas = (whenFull, reply) => ({
  reply,
  operations: [
    op("event", "Christmas event", { starts: "2026-12-15", ends: "2026-12-30", allDay: true, quota: 30 }, "15–30 December · 30 places"),
    op("app", "Christmas registration", { fields, settings: { event: { mode: "one", eventId: "@Christmas event", whenFull }, people: { matchBy: "email", customerId: true } } }, "Name, phone, email and address"),
  ],
});

async function verify() {
  let replies = [];
  const model = createServer(async (request, response) => {
    for await (const _ of request) { /* Drain the synthetic prompt. */ }
    const reply = request.url === "/api/chat" && replies.shift();
    if (!reply) return response.writeHead(404).end();
    response.writeHead(200, { "content-type": "application/x-ndjson" });
    response.end(JSON.stringify({ message: { role: "assistant", content: JSON.stringify(reply) }, done: true }) + "\n");
  });
  model.listen(0, "127.0.0.1");
  await once(model, "listening");
  const browser = await chromium.launch({ channel: "chrome" });
  try {
    const settings = await api("ai_settings");
    await api("ai_save_settings", { settings: {
      ...settings, defaultProvider: "ollama", ollamaModel: "qa-fixture",
      ollamaUrl: "http://127.0.0.1:" + model.address().port,
    } });
    const context = await browser.newContext({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2,
      ...(process.env.MINICODER_RECORD_VIDEO && { recordVideo: { dir: media, size: { width: 960, height: 540 } } }), });
    const page = await context.newPage();
    page.setDefaultTimeout(9000);
    page.on("pageerror", (error) => console.error(error.message));
    const cast = process.env.MINICODER_SCREENCAST;
    const recording = cast || page.video();
    let frames = 0;
    if (cast) {
      await mkdir(join(media, "frames"), { recursive: true });
      const cdp = await context.newCDPSession(page);
      cdp.on("Page.screencastFrame", async ({ data, sessionId, metadata }) => {
        const n = String(++frames).padStart(5, "0");
        await writeFile(join(media, "frames", `${n}-${Math.round(metadata.timestamp * 1000)}.jpg`), Buffer.from(data, "base64"));
        await cdp.send("Page.screencastFrameAck", { sessionId }).catch(() => {});
      });
      await cdp.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810 });
    }
    const pause = (ms) => recording ? page.waitForTimeout(ms) : Promise.resolve();
    const button = (name) => page.getByRole("button", { name, exact: typeof name === "string" });
    const shot = async (name) => {
      const fit = page.getByTitle("Fit view (F)", { exact: true });
      if (await fit.isVisible()) await fit.click();
      await page.screenshot({ path: join(media, name + ".jpg"), quality: 85, animations: "disabled" });
      await writeFile(join(media, name + ".aria"), await page.locator("body").ariaSnapshot());
      await pause(3500);
    };
    await page.goto(base);
    await button("Greet").waitFor();
    await button("Shout").waitFor();
    const compose = page.getByRole("textbox", { name: "Message Chat" });
    const send = async (text, reply) => {
      replies = [reply];
      if (recording) await compose.pressSequentially(text, { delay: 18 });
      else await compose.fill(text);
      await pause(1200);
      await button("Send message").click();
    };

    // The model asks for a value whenFull doesn't have.
    await send("Create a Christmas event with a form.", christmas("skip", "Made a Christmas event and a registration form with a waitlist."));
    const plain = "‘When the event is full’ on the form “Christmas registration” can be Tell them or Refuse; the AI asked for ‘skip’.";
    await page.getByText(plain, { exact: false }).waitFor();
    assert.equal(await page.getByText(/unknown variant/).count(), 0);
    assert.deepEqual(await api("event_list"), []);
    assert.deepEqual(await api("mini_app_list"), []);
    await shot("chat-invalid-setting");

    await button("New chat").click();
    const reply = "Guests after the first 30 join the waitlist in order.";
    await send(prompt, christmas("waitlist", reply));
    await page.getByText(reply).waitFor();
    await button("Open Christmas registration").waitFor();
    const [event] = await api("event_list");
    assert.equal(event.quota, 30);
    const [summary] = await api("mini_app_list");
    const app = await api("mini_app_get", { id: summary.id });
    assert.equal(app.settings.event.whenFull, "tell");
    assert.equal(app.settings.event.eventId, event.id);
    assert.ok(event.overflowList);
    await button("Open Christmas event waitlist").waitFor();
    await shot("chat-waitlist");
    for (let i = 1; i <= 31; i++) {
      const result = await api("mini_app_submit", { id: app.id, values: {
        name: "Guest " + i, email: "guest" + i + "@example.test", phone: "+165055501" + String(i).padStart(2, "0"), address: "Example Street",
      } });
      assert.equal(result.record.status, i <= 30 ? "confirmed" : "waitlisted");
      assert.equal(result.event.seatsTaken, Math.min(i, 30));
    }
    await button("Open Christmas event").click();
    await page.getByRole("table", { name: "Waiting" }).getByRole("cell", { name: "Guest 31", exact: true }).waitFor();
    await page.getByRole("region", { name: "Waitlist" }).scrollIntoViewIfNeeded();
    await page.emulateMedia({ colorScheme: "dark" });
    await pause(600);
    await shot("chat-waitlist-guest");
    assert.equal(replies.length, 0);
    console.log("Chat waitlist verification passed", browser.version(), cast ? frames + " frames" : "");
    await context.close();
  } finally {
    await browser.close();
    model.close();
  }
}
verify().catch(e => { console.error(e); process.exitCode = 1; });
