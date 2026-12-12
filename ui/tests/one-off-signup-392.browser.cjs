// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/one-off-signup-392.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #392: a one-off sign-up starts in New mini app → Event sign-up with no
// events saved, makes its event there, opens on Share, is published by hand,
// and a guest's sign-up takes a seat from the quota typed in the gallery.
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

const pad = (n) => String(n).padStart(2, "0");
const day = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

async function verify() {
  assert.equal((await api("event_list")).length, 0, "expected a fresh profile with no events");
  const browser = await chromium.launch({ channel: "chrome" });
  const context = await browser.newContext({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2, locale: "en-GB" });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
  const tab = (name) => page.getByRole("tab", { name, exact: typeof name === "string" });
  const shot = async (filename) => {
    if (mediaDir) await page.screenshot({ path: join(mediaDir, filename), quality: 85, animations: "disabled" });
  };

  // DevTools screencast frames, joined with the system ffmpeg afterwards.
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
  const startCast = () => cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
  const pause = (ms) => (framesDir ? page.waitForTimeout(ms * 2) : Promise.resolve());
  // Typed visibly while recording, filled at once otherwise.
  const type = async (locator, text) => {
    if (!framesDir) return locator.fill(text);
    await locator.fill("");
    await locator.pressSequentially(text, { delay: 70 });
  };

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await startCast();
    await button("Mini apps").click();
    await pause(600);
    await button("New mini app").first().click();
    const dialog = page.getByRole("dialog", { name: "New mini app" });
    await dialog.locator('[data-template="event_signup"]').click();

    // The event is made here: no "Create an event first" hand-off.
    const fields = dialog.locator("[data-gallery-new-event-fields]");
    await fields.waitFor();
    assert.equal(await dialog.locator("[data-gallery-create-event]").count(), 0);
    assert.equal(await dialog.getByText("Create an event first").count(), 0);
    assert.equal(await dialog.locator("[data-gallery-create]").isDisabled(), false);
    await pause(800);

    await dialog.locator("[data-gallery-name]").fill("");
    await type(dialog.locator("[data-gallery-name]"), "Pottery night");
    const date = day(new Date(Date.now() + 14 * 86_400_000));
    await fields.locator("[data-gallery-event-date]").fill(date);
    await fields.locator("[data-gallery-event-time]").fill("18:30");
    await fields.locator("[data-gallery-event-seats]").fill("0");
    await button("Create event and form", dialog).click();
    await dialog.getByRole("alert").getByText("Seats must be 1 or more, or blank for no limit.").waitFor();
    assert.equal((await api("event_list")).length, 0, "a refused draft saves no event");
    await pause(900);
    await type(fields.locator("[data-gallery-event-seats]"), "12");
    await dialog.getByText("Saved under Events as “Pottery night”").waitFor();
    await pause(500);
    await shot("p392-01-gallery-new-event.jpg");
    await button("Create event and form", dialog).click();
    await dialog.waitFor({ state: "hidden" });

    // It opens on Share, still unpublished: publishing stays explicit.
    await page.locator('[role="tab"][aria-selected="true"]').filter({ hasText: "Share" }).waitFor();
    const events = await api("event_list");
    assert.equal(events.length, 1);
    const event = events[0];
    assert.equal(event.name, "Pottery night");
    assert.equal(event.starts, `${date}T18:30`);
    assert.equal(event.quota, 12);
    const apps = await api("mini_app_list");
    const listed = apps.find((a) => a.name === "Pottery night");
    assert.ok(listed, "the form was created");
    const app = await api("mini_app_get", { id: listed.id });
    assert.equal(app.settings.event.mode, "one");
    assert.equal(app.settings.event.eventId, event.id);
    assert.equal(await page.locator("[data-share-not-ready]").count(), 0, "the form is ready for guests");
    await page.getByTitle("Publish the page", { exact: true }).waitFor();
    await pause(900);
    await shot("p392-02-share-unpublished.jpg");

    await page.getByTitle("Publish the page", { exact: true }).click();
    // #396: Share asks who the link is for; this runner is on this computer.
    await page.getByRole("radio", { name: /^Just me/ }).click();
    const open = page.getByRole("link", { name: "Open", exact: true });
    await open.waitFor();
    await pause(900);
    await shot("p392-03-share-published.jpg");

    // A guest signs up through the published link, in the recorded tab.
    const link = await open.getAttribute("href");
    await page.goto(link);
    await type(page.getByLabel("Name"), "Riley Example");
    await type(page.getByLabel("Email"), "riley@example.test");
    await pause(600);
    await shot("p392-04-guest-form.jpg");
    await button("Sign up").click();
    await page.getByText(/You're signed up for Pottery night/).waitFor();
    await pause(1200);
    await shot("p392-05-guest-signed-up.jpg");
    await page.goto(base);
    await button("Greet").waitFor();

    const after = (await api("event_list")).find((e) => e.id === event.id);
    assert.equal(after.seatsTaken, 1);
    assert.equal(after.seatsLeft, 11);

    // The event stays reusable under Events.
    await button("Events").click();
    await page.getByText("1 of 12 seats").first().waitFor();
    await pause(1200);
    await shot("p392-06-events-seats.jpg");

    // Theme follows the system by default.
    await page.emulateMedia({ colorScheme: "dark" });
    await button("Mini apps").click();
    await button("New mini app").first().click();
    const again = page.getByRole("dialog", { name: "New mini app" });
    await again.locator('[data-template="event_signup"]').click();
    // With a saved event the picker is back, and New event is one click away.
    await again.locator("#gallery-event").waitFor();
    await button("New event", again).click();
    await again.locator("[data-gallery-new-event-fields]").waitFor();
    await again.locator("[data-gallery-pick-saved]").waitFor();
    await pause(900);
    await shot("p392-07-gallery-dark.jpg");
    await button("Use a saved event", again).click();
    await again.locator("#gallery-event").waitFor();
    await pause(1500);
    console.log("PASS #392");
  } finally {
    if (cdp) {
      await cdp.send("Page.stopScreencast").catch(() => {});
      const list = frames
        .map((f, i) => `file '${f.file}'\nduration ${Math.max(0.02, ((frames[i + 1]?.t ?? f.t + 0.5) - f.t)).toFixed(3)}`)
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
