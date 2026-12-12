// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/preview-typed-name-416.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #416: in New mini app, the preview's heading follows the Name box while
// the template list still says Contact; the created form keeps that name.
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

async function verify() {
  assert.deepEqual(await api("mini_app_list"), [], "expected a fresh profile");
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
  const pause = (ms) => (framesDir ? page.waitForTimeout(ms * 3) : Promise.resolve());
  const gallery = page.getByRole("dialog", { name: "New mini app" });
  const nameInput = gallery.locator("[data-gallery-name]");
  const heading = gallery.locator("[data-gallery-preview-title]");

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
    await button("Mini apps").click();
    await button(/New mini app/).first().click();
    await gallery.waitFor();
    await gallery.getByRole("button", { name: /^Contact/ }).first().click();
    assert.equal(await heading.innerText(), "Contact");
    await pause(800);

    await nameInput.fill("");
    if (framesDir) await nameInput.pressSequentially("Pottery workshop questions", { delay: 70 });
    else await nameInput.fill("Pottery workshop questions");
    assert.equal(await heading.innerText(), "Pottery workshop questions");
    // The list still says which template is picked.
    await gallery.getByRole("button", { name: /^Contact/ }).first().waitFor();
    await gallery.getByRole("button", { name: "Create from Contact" }).waitFor();
    await pause(1500);
    await shot("p416-01-preview-follows-name.jpg");

    // Clearing the box falls back to the template's name.
    await nameInput.fill("");
    assert.equal(await heading.innerText(), "Contact");
    await pause(700);
    if (framesDir) await nameInput.pressSequentially("Pottery workshop questions", { delay: 40 });
    else await nameInput.fill("Pottery workshop questions");

    await gallery.locator("[data-gallery-create]").click();
    await gallery.waitFor({ state: "hidden" });
    await page.getByRole("heading", { name: "Pottery workshop questions" }).first().waitFor();
    const [app] = await api("mini_app_list");
    assert.equal(app.name, "Pottery workshop questions");
    await pause(1200);
    await shot("p416-02-form-created.jpg");

    await page.emulateMedia({ colorScheme: "dark" });
    await button(/New mini app/).first().click();
    await gallery.waitFor();
    await gallery.getByRole("button", { name: /^Contact/ }).first().click();
    await nameInput.click();
    await nameInput.press("End");
    if (framesDir) await nameInput.pressSequentially(" — spring", { delay: 70 });
    else await nameInput.fill("Contact — spring");
    assert.equal(await heading.innerText(), "Contact — spring");
    await pause(1500);
    await shot("p416-03-preview-dark.jpg");
    await page.keyboard.press("Escape");
    await pause(500);
    console.log("PASS #416");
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
