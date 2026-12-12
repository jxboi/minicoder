// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/duplicate-form-400.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #400: Duplicate makes one separate copy of a published form from its own
// header, with no template and no gallery. Questions and wording come
// across; records, the link, publication and the access code don't; the
// event link is kept only when asked, and nothing is left under Yours.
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
    event: { name: "Spring workshop", starts: future(14), ends: future(15), timeZone: "UTC", quota: 20 },
  });
  const fields = [
    { label: "Name", name: "name", type: "text", required: true },
    { label: "Email", name: "email", type: "email", required: true },
    { label: "Session", name: "session", type: "event", required: true },
    { label: "Dietary needs", name: "dietary", type: "long_text" },
  ];
  const original = await api("mini_app_save", {
    app: {
      name: "Workshop sign-up",
      fields,
      settings: {
        description: "Bring an apron.",
        submitLabel: "Save my seat",
        thanks: "See you there. Your number is {{confirmation}}.",
        accessCode: "clay-2027",
        event: { mode: "guest_picks", eventId: null, eventIds: [event.id], whenFull: "tell" },
      },
    },
  });
  await api("mini_app_publish", { id: original.id, published: true });
  await api("mini_app_submit", { id: original.id, values: { name: "Riley Example", email: "riley@example.test", session: event.id } });
  assert.equal((await api("mini_app_get", { id: original.id })).records, 1);

  const browser = await chromium.launch({ channel: "chrome" });
  const context = await browser.newContext({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2, locale: "en-GB" });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
  const tab = (name) => page.getByRole("tab", { name, exact: typeof name === "string" });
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
  const type = async (locator, text) => {
    await locator.fill("");
    if (framesDir) await locator.pressSequentially(text, { delay: 60 });
    else await locator.fill(text);
  };
  const apps = page.getByRole("navigation", { name: "Mini apps" });

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
    await button("Mini apps").click();
    await apps.getByRole("button", { name: /^Workshop sign-up/ }).click();
    await tab("Fields").click();
    await page.locator("[data-duplicate-app]").waitFor();
    await pause(1000);
    await shot("p400-01-duplicate-button.jpg");

    await page.locator("[data-duplicate-app]").click();
    const dialog = page.getByRole("dialog", { name: "Duplicate Workshop sign-up" });
    await dialog.waitFor();
    const nameInput = dialog.getByLabel("Name of the copy");
    assert.equal(await nameInput.inputValue(), "Workshop sign-up (copy)");
    await dialog.getByText("Keep taking sign-ups for “Spring workshop”").waitFor();
    await dialog.getByText("The access code").waitFor();
    await pause(1000);
    await type(nameInput, "Workshop sign-up — May");
    await dialog.getByRole("checkbox").uncheck();
    await dialog.getByText("The copy asks for an event before guests can sign up.").waitFor();
    await pause(900);
    await shot("p400-02-duplicate-dialog.jpg");
    await button("Duplicate", dialog).click();
    await dialog.waitFor({ state: "hidden" });
    await page.getByText("Made “Workshop sign-up — May”, unpublished, with no records.").waitFor();

    // The copy is open, unpublished, with the same questions and its own link.
    await page.waitForFunction(() => document.querySelector(".mini-app-name")?.value === "Workshop sign-up — May");
    assert.equal(await page.locator(".mini-app-name").inputValue(), "Workshop sign-up — May");
    const listed = (await api("mini_app_list")).find((a) => a.name === "Workshop sign-up — May");
    assert.ok(listed, "the copy exists");
    const copy = await api("mini_app_get", { id: listed.id });
    assert.equal(copy.published, false);
    assert.equal(copy.records, 0);
    assert.notEqual(copy.slug, original.slug);
    assert.deepEqual(copy.fields.map((f) => [f.name, f.label, f.type]), fields.map((f) => [f.name, f.label, f.type]));
    assert.equal(copy.settings.description, "Bring an apron.");
    assert.equal(copy.settings.submitLabel, "Save my seat");
    assert.equal(copy.settings.thanks, "See you there. Your number is {{confirmation}}.");
    assert.equal(copy.settings.accessCode, "");
    assert.equal(copy.settings.event.mode, "guest_picks");
    assert.deepEqual(copy.settings.event.eventIds, []);
    await pause(1000);
    await shot("p400-03-copy-fields.jpg");

    // Share asks for an event before guests can sign up; the original is unchanged.
    await tab(/^Share/).click();
    await page.locator("[data-share-not-ready]").waitFor();
    await pause(1000);
    await shot("p400-04-copy-share-not-ready.jpg");
    const after = await api("mini_app_get", { id: original.id });
    assert.equal(after.published, true);
    assert.equal(after.settings.accessCode, "clay-2027");
    assert.deepEqual(after.settings.event.eventIds, [event.id]);
    assert.deepEqual((await api("mini_app_template_list")).yours, [], "no template was left behind");

    // Keeping the event link: both forms fill the same seats.
    await apps.getByRole("button", { name: /^Workshop sign-up\b(?! —)/ }).first().click();
    await page.emulateMedia({ colorScheme: "dark" });
    await page.locator("[data-duplicate-app]").click();
    const again = page.getByRole("dialog", { name: "Duplicate Workshop sign-up" });
    await again.waitFor();
    await again.getByText("Both forms then fill the same seats.").waitFor();
    await pause(900);
    await shot("p400-05-dialog-dark.jpg");
    await button("Duplicate", again).click();
    await again.waitFor({ state: "hidden" });
    const second = (await api("mini_app_list")).find((a) => a.name === "Workshop sign-up (copy)");
    assert.ok(second, "the second copy exists");
    assert.deepEqual((await api("mini_app_get", { id: second.id })).settings.event.eventIds, [event.id]);
    await apps.getByRole("button", { name: /^Workshop sign-up \(copy\)/ }).waitFor();
    await pause(1500);
    await shot("p400-06-list-dark.jpg");
    console.log("PASS #400");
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
