// Run against a fresh, disposable Rust backend and its published runner:
//   node ui/tests/share-audience-396.browser.cjs <ui> <runner> [mediaDir] [framesDir]
// #396: Share starts with who should open the link. Publishing is step 1 of
// that audience's checklist, never its end; a Wi-Fi or elsewhere link
// appears only once its own step is done, and LAN sharing is turned on only
// by the user in Settings. Media stops before LAN sharing goes on, so this
// computer's network address never enters a screenshot or the recording.
const assert = require("node:assert/strict");
const { mkdirSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15392", runner = "http://127.0.0.1:15319", mediaDir, framesDir] = process.argv.slice(2);
for (const url of [base, runner]) assert.equal(new URL(url).hostname, "127.0.0.1");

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
      name: "Pottery night",
      fields: [
        { name: "name", label: "Name", type: "text", required: true },
        { name: "email", label: "Email", type: "email", required: true },
      ],
      settings: {},
    },
  });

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
  const stopCast = async () => {
    if (!cdp) return;
    await page.waitForTimeout(1500);
    await cdp.send("Page.stopScreencast").catch(() => {});
    const list = frames
      .map((f, i) => `file '${f.file}'\nduration ${Math.max(0.02, (frames[i + 1]?.t ?? f.t + 0.5) - f.t).toFixed(3)}`)
      .join("\n");
    writeFileSync(join(framesDir, "frames.txt"), `${list}\nfile '${frames.at(-1)?.file}'\n`);
    cdp = null;
  };
  const pause = (ms) => (framesDir ? page.waitForTimeout(ms * 2) : Promise.resolve());
  const openShare = async () => {
    await page.getByRole("navigation", { name: "Mini apps" }).getByRole("button", { name: /^Pottery night/ }).click();
    await tab(/^Share/).click();
  };

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
    await button("Mini apps").click();
    await openShare();

    // Nothing is picked, so no this-computer-only link is offered by default.
    const group = page.getByRole("radiogroup", { name: "Who should open the link?" });
    await group.waitFor();
    assert.equal(await group.locator('[aria-checked="true"]').count(), 0);
    await page.locator("[data-share-choose-audience]").waitFor();
    assert.equal(await page.locator("[data-share-link-section]").count(), 0);
    await pause(1000);
    await shot("p396-01-who-opens.jpg");

    // Wi-Fi: two steps, and publishing leaves one.
    await radio("People on my Wi-Fi").click();
    await page.getByRole("heading", { name: "To share with people on your Wi-Fi: 2 steps left" }).waitFor();
    const setup = page.locator('[data-share-step="setup"]');
    await setup.getByText("Let people on your Wi-Fi open it").waitFor();
    await button("Open Local network setting", setup).waitFor();
    await pause(1000);
    await shot("p396-02-wifi-steps.jpg");

    await page.getByTitle("Publish the page", { exact: true }).click();
    await page.getByText("Pottery night is published. One step left before people on your Wi-Fi can open it.").waitFor();
    await page.getByRole("heading", { name: "To share with people on your Wi-Fi: 1 step left" }).waitFor();
    await page.locator('[data-share-step="publish"][data-done]').waitFor();
    await page.locator('[data-share-reachability="ready"]').getByText(/isn't open to people on your Wi-Fi/).waitFor();
    assert.equal(await page.locator("[data-share-link-section]").count(), 0, "no empty Link section (#418)");
    assert.equal(await page.locator("[data-share-link]").count(), 0, "no link to copy for a phone yet");
    assert.equal(await page.getByRole("link", { name: "Open", exact: true }).count(), 0);
    await pause(1200);
    await shot("p396-03-published-one-step-left.jpg");

    // The setting opens focused and still off; closing it changes nothing.
    await button("Open Local network setting", setup).click();
    const dialog = page.getByRole("dialog", { name: "Settings" });
    await dialog.waitFor();
    assert.equal(await dialog.locator("#setting-local-network-switch").getAttribute("aria-checked"), "false");
    await pause(1200);
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden" });
    assert.equal((await api("routine_settings")).localNetwork, false, "never turned on for the user");

    // Elsewhere: the address step, then the link with a QR code and Test link.
    await radio("People elsewhere").click();
    await page.getByRole("heading", { name: "To share with people elsewhere: 1 step left" }).waitFor();
    await setup.getByText("Give it an address people elsewhere can reach").waitFor();
    await button("Open Settings → Routines", setup).waitFor();
    await pause(1200);
    // The user's tunnel address; a loopback stand-in to the runner here.
    await api("routine_save_settings", { settings: { ...(await api("routine_settings")), publicUrl: runner } });
    await tab("Fields").click();
    await tab(/^Share/).click();
    await page.getByRole("heading", { name: "Ready for people elsewhere" }).waitFor();
    assert.equal(await radio("People elsewhere").getAttribute("aria-checked"), "true", "the choice carries over");
    await page.locator('[data-share-step="setup"][data-done]').waitFor();
    await page.locator("[data-qr]").waitFor();
    assert.equal(await page.locator("[data-share-link]").textContent(), `${runner}/apps/${app.slug}`);
    await button("Test link").click();
    await page.locator("[data-share-test]").getByText("The link opens this Mini App's form for guests.").waitFor();
    await pause(1200);
    await shot("p396-04-elsewhere-ready.jpg");

    // Just me: the local link, said to be for this computer only.
    await radio("Just me").click();
    await page.getByRole("heading", { name: "Ready for just you" }).waitFor();
    await page.locator("[data-share-no-qr]").waitFor();
    assert.equal(await page.locator('[data-share-step="setup"]').count(), 0);
    await pause(1200);
    await shot("p396-05-just-me.jpg");

    // The choice is remembered for this app.
    await page.reload();
    await button("Mini apps").click();
    await openShare();
    assert.equal(await radio("Just me").getAttribute("aria-checked"), "true");

    await page.emulateMedia({ colorScheme: "dark" });
    await radio("People on my Wi-Fi").click();
    await page.getByRole("heading", { name: "To share with people on your Wi-Fi: 1 step left" }).waitFor();
    await pause(1200);
    await shot("p396-06-wifi-dark.jpg");
    await stopCast();

    // Only the user turns LAN sharing on. Not recorded: the link shows this computer's network address.
    await button("Open Local network setting", setup).click();
    await dialog.waitFor();
    await dialog.locator("#setting-local-network-switch").click();
    await dialog.locator('#setting-local-network-switch[aria-checked="true"]').waitFor();
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden" });
    const share = await api("mini_app_share", { id: app.id });
    if (share.networkUrl) {
      await page.getByRole("heading", { name: "Ready for people on your Wi-Fi" }).waitFor();
      await page.locator("[data-qr]").waitFor();
    } else {
      await setup.getByText("This computer isn't on a network right now").waitFor();
    }
    await api("routine_save_settings", { settings: { ...(await api("routine_settings")), localNetwork: false, publicUrl: "" } });
    console.log("PASS #396");
  } finally {
    await stopCast();
    await browser.close();
  }
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
