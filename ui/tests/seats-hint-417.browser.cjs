// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/seats-hint-417.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #417: with no saved events, Event sign-up's inline Seats box has one hint
// beside it, "Leave blank for no limit."; no placeholder repeats it, and the
// note keeps only where the event is saved. Seat rules are unchanged.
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
  assert.deepEqual(await api("event_list"), [], "expected no saved events");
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
  const seats = gallery.locator("[data-gallery-event-seats]");
  const hint = gallery.locator("[data-gallery-seats-hint]");
  const note = gallery.locator("[data-gallery-new-event-note]");

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
    await button("Mini apps").click();
    await button(/New mini app/).first().click();
    await gallery.waitFor();
    await gallery.getByRole("button", { name: /^Event sign-up/ }).first().click();
    const nameInput = gallery.locator("[data-gallery-name]");
    await nameInput.fill("Pottery night");
    await seats.waitFor();

    // One hint, beside the box; no placeholder; the note is only about saving.
    assert.equal(await seats.getAttribute("placeholder"), null);
    assert.equal(await hint.innerText(), "Leave blank for no limit.");
    assert.equal(await seats.getAttribute("aria-describedby"), "gallery-seats-hint");
    assert.equal(await note.innerText(), "Saved under Events as “Pottery night”.");
    const [box, beside] = [await seats.boundingBox(), await hint.boundingBox()];
    assert.ok(beside.x >= box.x + box.width, "hint sits to the right of Seats");
    assert.ok(Math.abs(beside.y + beside.height / 2 - (box.y + box.height / 2)) < box.height, "on the same line");
    const noLimit = await gallery.evaluate((el) => (el.textContent.match(/no limit/gi) || []).length);
    assert.equal(noLimit, 1, "said once");
    await pause(1500);
    await shot("p417-01-seats-hint.jpg");

    // A number of seats (the box starts at 50): the hint stays put and the seat rule is unchanged.
    await seats.fill("");
    await seats.click();
    if (framesDir) await seats.pressSequentially("20", { delay: 150 });
    else await seats.fill("20");
    assert.equal(await hint.innerText(), "Leave blank for no limit.");
    await pause(1500);
    await shot("p417-02-seats-twenty.jpg");
    await gallery.locator("[data-gallery-create]").click();
    await gallery.waitFor({ state: "hidden" });
    const [ev] = await api("event_list");
    assert.equal(ev.name, "Pottery night");
    assert.equal(ev.quota, 20);
    await pause(1000);

    // Blank seats still means no limit.
    await page.emulateMedia({ colorScheme: "dark" });
    await button(/New mini app/).first().click();
    await gallery.waitFor();
    await gallery.getByRole("button", { name: /^Event sign-up/ }).first().click();
    const newEvent = gallery.locator("[data-gallery-new-event]");
    if (!(await seats.isVisible())) await newEvent.click();
    await seats.waitFor();
    await nameInput.fill("Open studio");
    await seats.fill("");
    await pause(1500);
    await shot("p417-03-seats-hint-dark.jpg");
    await gallery.locator("[data-gallery-create]").click();
    await gallery.waitFor({ state: "hidden" });
    const open = (await api("event_list")).find((e) => e.name === "Open studio");
    assert.equal(open.quota, null);
    await pause(800);
    console.log("PASS #417");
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
