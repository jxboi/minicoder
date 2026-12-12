// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/connections-intro-406.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #406: Settings → Connections opens with a short app-level intro and the
// app sign-ins; the HTTP credential syntax and hosts sit with the custom API
// connection; Notion's own access disclosure is unchanged.
const assert = require("node:assert/strict");
const { mkdirSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15392", mediaDir, framesDir] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");

async function verify() {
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

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
    await pause(600);
    await button("Settings").click();
    await button("Connections").click();
    const apps = page.locator("[data-connect-apps]");
    await apps.waitFor();

    // The intro is short and about apps; nothing technical before the sign-ins.
    const intro = page.getByText(/^Connect the apps your workflows read from and write to\./);
    await intro.waitFor();
    const introText = await intro.innerText();
    assert.doesNotMatch(introText, /HTTP|secrets|header|host/i);
    const beforeApps = await page.evaluate(() => {
      const appsEl = document.querySelector("[data-connect-apps]");
      const pane = appsEl.parentElement;
      let text = "";
      for (const el of pane.children) {
        if (el === appsEl) break;
        text += el.textContent;
      }
      return text;
    });
    assert.doesNotMatch(beforeApps, /secrets\.name|headers|hosts you list|HTTP node/);
    for (const name of ["Connect Outlook", "Connect Gmail", "Connect Notion"]) await button(new RegExp(name)).waitFor();
    await pause(1500);
    await shot("p406-01-connections-intro.jpg");

    // The HTTP details sit with the custom API connection.
    const help = page.locator("[data-custom-help]");
    await help.scrollIntoViewIfNeeded();
    const helpText = await help.innerText();
    assert.match(helpText, /\{\{ secrets\.name \}\}/);
    assert.match(helpText, /HTTP node's Auth field/);
    assert.match(helpText, /only ever sent to the hosts you list/);
    assert.match(helpText, /masked in run traces/);
    await button(/Add custom API connection/).click();
    await page.getByText("Allowed hosts").waitFor();
    await pause(1500);
    await shot("p406-02-custom-connection-help.jpg");

    // Notion keeps its own read/write disclosure.
    await page.locator("[data-connect-notion]").scrollIntoViewIfNeeded();
    await page.locator("[data-connect-notion]").click();
    await page.locator("[data-notion-access]").waitFor();
    await page.locator("[data-notion-access]").scrollIntoViewIfNeeded();
    await page.emulateMedia({ colorScheme: "dark" });
    await pause(1500);
    await shot("p406-03-notion-dark.jpg");
    console.log("PASS #406");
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
