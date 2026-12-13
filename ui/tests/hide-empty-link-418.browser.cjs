// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/hide-empty-link-418.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #418: on Share, a published form with no events and Wi-Fi sharing off
// shows step 2's message and Settings button but no empty Link section;
// Just me shows the link with Open and Copy; unpublished, the inactive
// preview still shows.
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
  const settings = await api("routine_settings");
  assert.equal(settings.localNetwork, false, "expected LAN sharing off");
  await api("routine_save_settings", { settings: { ...settings, publicUrl: "" } });
  const app = await api("mini_app_save", {
    app: {
      name: "Pottery questions",
      fields: [
        { name: "name", label: "Name", type: "text", required: true },
        { name: "question", label: "Question", type: "long_text", required: true },
      ],
      settings: {},
    },
  });
  await api("mini_app_publish", { id: app.id, published: true });

  const browser = await chromium.launch({ channel: "chrome" });
  const context = await browser.newContext({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2, locale: "en-GB" });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
  const tab = (name) => page.getByRole("tab", { name, exact: typeof name === "string" });
  const radio = (name) => page.getByRole("radio", { name: new RegExp(`^${name}`) });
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
  const linkSection = page.locator("[data-share-link-section]");

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
    await button("Mini apps").click();
    await page.getByRole("navigation", { name: "Mini apps" }).getByRole("button", { name: /^Pottery questions/ }).click();
    await tab(/^Share/).click();
    await page.getByRole("radiogroup", { name: "Who should open the link?" }).waitFor();
    await pause(800);

    // Wi-Fi with sharing off: step 2 says what's missing; no empty Link section.
    await radio("People on my Wi-Fi").click();
    await page.getByRole("heading", { name: "To share with people on your Wi-Fi: 1 step left" }).waitFor();
    const setup = page.locator('[data-share-step="setup"]');
    await setup.getByText("Let people on your Wi-Fi open it").waitFor();
    await button("Open Local network setting", setup).waitFor();
    assert.equal(await linkSection.count(), 0, "no empty Link section");
    assert.equal(await page.getByText("The link appears here once step 2 is done.").count(), 0);
    assert.equal(await page.locator("[data-share-link]").count(), 0);
    await pause(1800);
    await shot("p418-01-wifi-no-empty-link.jpg");

    // Just me: a real link with Open and Copy.
    await radio("Just me").click();
    await linkSection.waitFor();
    await page.locator("[data-share-link]").waitFor();
    assert.match(await page.locator("[data-share-link]").innerText(), /^http:\/\/127\.0\.0\.1:\d+\/apps\//);
    await page.getByRole("link", { name: "Open", exact: true }).waitFor();
    await button(/Copy link/).waitFor();
    await pause(1800);
    await shot("p418-02-just-me-link.jpg");

    // Unpublished: the inactive preview still has its place.
    await page.getByTitle("Stop taking answers on the page", { exact: true }).click();
    await page.locator("[data-share-inactive]").waitFor();
    await page.locator("[data-share-preview-inactive]").waitFor();
    assert.equal(await linkSection.count(), 1);
    await pause(1200);

    await page.emulateMedia({ colorScheme: "dark" });
    await radio("People on my Wi-Fi").click();
    await page.getByRole("heading", { name: /To share with people on your Wi-Fi/ }).waitFor();
    assert.equal(await linkSection.count(), 0, "still no empty Link section");
    await pause(1800);
    await shot("p418-03-wifi-dark.jpg");
    console.log("PASS #418");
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
