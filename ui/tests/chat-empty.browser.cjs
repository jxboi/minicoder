// Run against a clean, unseeded --memory server, without inherited credentials.
const assert = require("node:assert/strict");
const { once } = require("node:events");
const { createServer } = require("node:http");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const base = process.argv[2];
assert.equal(new URL(base).hostname, "127.0.0.1");

async function api(name, body = {}) {
  const response = await fetch(base + "/api/" + name, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body),
  });
  assert.ok(response.ok, name);
  return response.json();
}

async function verify() {
  assert.deepEqual(await api("workflow_list"), []);
  const browser = await chromium.launch({ channel: "chrome" });
  let holdChat = true;
  const model = createServer(async (req, res) => {
    for await (const _ of req) { /* Drain the synthetic prompt. */ }
    // Ollama metadata probes must neither signal cancellation readiness nor consume the reply.
    if (req.url !== "/api/chat") return res.writeHead(404).end();
    if (holdChat) {
      model.emit("chatStarted");
      return;
    }
    res.writeHead(200, { "content-type": "application/x-ndjson" });
    res.end(JSON.stringify({ message: { role: "assistant", content: JSON.stringify({
      reply: "Which workshop do you mean?", operations: [],
    }) }, done: true }) + "\n");
  });
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(6000);
    const button = name => page.getByRole("button", { name, exact: true });
    const composer = page.getByLabel("Message Chat");
    const loaded = page.waitForResponse(r => r.url().endsWith("/api/workflow_list"));
    await page.goto(base);
    await composer.waitFor();
    await loaded;
    assert.deepEqual(await api("workflow_list"), []);
    await button("Mini apps").click();
    const form = page.getByLabel("Describe mini app");
    await form.fill("Build a feedback form.");
    await form.press("Enter");
    await button("AI settings").waitFor();
    assert.match(await page.getByRole("alert").innerText(), /API key/i);
    assert.equal(await form.inputValue(), "Build a feedback form.");
    assert.deepEqual(await api("mini_app_list"), []);
    await button("Chat").click();
    await composer.fill("Build a feedback form.");
    await button("Send message").click();
    await button("AI settings").waitFor();
    assert.match(await page.getByRole("alert").innerText(), /API key/i);
    assert.equal(await composer.inputValue(), "Build a feedback form.");

    model.listen(0, "127.0.0.1");
    await once(model, "listening");
    const settings = await api("ai_settings");
    await api("ai_save_settings", { settings: { ...settings, defaultProvider: "ollama",
      ollamaModel: "fixture", ollamaUrl: "http://127.0.0.1:" + model.address().port } });
    await Promise.all([
      once(model, "chatStarted", { signal: AbortSignal.timeout(6000) }),
      button("Send message").click(),
    ]);
    await button("Stop").click();
    await page.getByText(/Cancelled\./).waitFor();
    assert.deepEqual(await api("mini_app_list"), []);
    assert.deepEqual(await api("chat", { input: { action: "list" } }), []);

    holdChat = false;
    await composer.fill("Change the workshop.");
    await button("Send message").click();
    await page.getByText("Which workshop do you mean?").waitFor();
    assert.deepEqual(await api("event_list"), []);
    await page.getByTitle("New workflow (⌘N)").click();
    await page.getByRole("button", { name: /Describe a workflow/ }).waitFor();
    assert.equal((await api("workflow_list")).length, 1);
    console.log("Empty startup, missing key, cancellation, clarification and manual creation passed.");
  } finally {
    model.closeAllConnections();
    model.close();
    await browser.close();
  }
}
verify().catch(e => { console.error(e); process.exitCode = 1; });
