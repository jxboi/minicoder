// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/event-form-title-402.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #402: Create sign-up form on a saved event opens the gallery with the
// form named after the event, still editable; the general gallery keeps
// the template's name, and a later rename doesn't touch the event.
const assert = require("node:assert/strict");
const { mkdirSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15392", mediaDir, framesDir] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");

async function api(command, body = {}) {
  const response = await fetch(`${base}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const data = await response.json();
  assert.ok(response.ok, `${command}: ${JSON.stringify(data)}`);
  return data;
}

const future = (days) => new Date(Date.now() + days * 86_400_000).toISOString().slice(0, 16);

async function verify() {
  assert.deepEqual(await api("mini_app_list"), [], "expected a fresh profile");
  const event = await api("event_save", {
    event: { name: "Spring pottery workshop", starts: future(14), ends: future(14.2), timeZone: "UTC", quota: 12 },
  });

  const browser = await chromium.launch({ channel: "chrome" });
  const context = await browser.newContext({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2, locale: "en-GB" });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
  const shot = async (filename) => {
    if (mediaDir) await page.screenshot({ path: join(mediaDir, filename), quality: 85, animations: "disabled" });
  };

  let cdp = null;
  const frames = [];
  if (framesDir) {
    mkdirSync(framesDir, { recursive: true });
    cdp = await context.newCDPSession(page);
    cdp.on("Page.screencastFrame", async ({ data, metadata, sessionId }) => {
      const file = join(framesDir, `f${String(frames.length).padStart(5, "0")}.jpg`);
      writeFileSync(file, Buffer.from(data, "base64"));
      frames.push({ file, t: metadata.timestamp });
      await cdp.send("Page.screencastFrameAck", { sessionId }).catch(() => {});
    });
  }
  const pause = (ms) => (framesDir ? page.waitForTimeout(ms * 2) : Promise.resolve());
  const gallery = page.getByRole("dialog", { name: "New mini app" });
  const nameInput = gallery.locator("[data-gallery-name]");

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });

    // The general gallery keeps the template's name.
    await button("Mini apps").click();
    await button(/New mini app/).first().click();
    await gallery.waitFor();
    await gallery.getByRole("button", { name: /^Event sign-up/ }).first().click();
    assert.equal(await nameInput.inputValue(), "Event sign-up");
    await pause(1200);
    await page.keyboard.press("Escape");
    await gallery.waitFor({ state: "hidden" });

    // From the saved event, the form starts named after it.
    await button("Events").click();
    await page.locator("nav[aria-label='Events']").getByRole("button", { name: /Spring pottery workshop/ }).click();
    const forms = page.locator("[data-event-forms]");
    await forms.getByText(/No sign-up form is linked/).waitFor();
    await pause(1000);
    await forms.locator("[data-create-signup-form]").click();
    await gallery.waitFor();
    await page.waitForFunction(() => document.querySelector("[data-gallery-name]")?.value === "Spring pottery workshop");
    assert.equal(await nameInput.inputValue(), "Spring pottery workshop");
    assert.equal(await gallery.getByLabel(/Which event is it for/).inputValue(), event.id);
    await pause(1500);
    await shot("p402-01-gallery-named-after-event.jpg");

    // Still editable.
    await nameInput.click();
    await nameInput.press("End");
    if (framesDir) await nameInput.pressSequentially(" — sign-up", { delay: 80 });
    else await nameInput.type(" — sign-up");
    assert.equal(await nameInput.inputValue(), "Spring pottery workshop — sign-up");
    await pause(1000);
    await gallery.locator("[data-gallery-create]").click();
    await gallery.waitFor({ state: "hidden" });
    await page.getByRole("heading", { name: "Spring pottery workshop — sign-up" }).waitFor();
    const [app] = await api("mini_app_list");
    assert.equal(app.name, "Spring pottery workshop — sign-up");
    const saved = await api("mini_app_get", { id: app.id });
    assert.equal(saved.settings.event.eventId, event.id);
    await pause(1500);
    await shot("p402-02-form-created.jpg");

    // A later rename of the event leaves the form's name alone.
    await api("event_save", { event: { ...(await api("event_get", { id: event.id })), name: "Spring pottery night" } });
    assert.equal((await api("mini_app_get", { id: app.id })).name, "Spring pottery workshop — sign-up");

    // Dark theme: the same entry point, unedited.
    await page.emulateMedia({ colorScheme: "dark" });
    await button("Events").click();
    await page.locator("nav[aria-label='Events']").getByRole("button", { name: /Spring pottery night/ }).click();
    await page.locator("[data-event-forms]").locator("[data-create-signup-form]").click();
    await gallery.waitFor();
    await page.waitForFunction(() => document.querySelector("[data-gallery-name]")?.value === "Spring pottery night");
    await pause(1500);
    await shot("p402-03-gallery-dark.jpg");
    await page.keyboard.press("Escape");
    await pause(600);
    console.log("PASS #402");
  } finally {
    if (cdp) {
      await cdp.send("Page.stopScreencast").catch(() => {});
      const list = frames
        .map((f, i) => `file '${f.file}'\nduration ${Math.max(0.02, (frames[i + 1]?.t ?? f.t + 0.5) - f.t).toFixed(3)}`)
        .join("\n");
      writeFileSync(join(framesDir, "frames.txt"), `${list}\nfile '${frames.at(-1)?.file}'\n`);
    }
    await browser.close();
  }
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
