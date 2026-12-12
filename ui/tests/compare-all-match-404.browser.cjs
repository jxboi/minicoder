// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/compare-all-match-404.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #404: run Shout twice with the same input and compare: every step matches,
// so the steps fold behind "Show all N matching steps", one click away.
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
  page.setDefaultTimeout(10000);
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
  const picks = page.getByRole("checkbox", { name: "Pick for comparison" });
  const toggle = page.locator("[data-compare-unchanged]");

  try {
    await page.goto(base);
    await button("Shout").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
    await button("Shout").click();
    await button("Preview").click();
    const run = page.getByTitle("Run with these inputs (⌘↵)");
    for (let i = 1; i <= 2; i++) {
      await run.click();
      await page.waitForFunction((n) => document.querySelectorAll('[title="Pick for comparison"]').length >= n, i);
      await page.getByText("HELLO!").first().waitFor();
      await pause(700);
    }
    await picks.nth(0).click();
    await picks.nth(1).click();
    await pause(600);
    await button(/Compare runs/).click();
    await page.getByText("Same outcome everywhere").waitFor();
    await toggle.waitFor();
    assert.equal((await toggle.innerText()).trim(), "Show all 3 matching steps");
    assert.equal(await toggle.getAttribute("aria-expanded"), "false");
    const stepRows = page.locator("[data-compare-unchanged] ~ div");
    assert.equal(await stepRows.count(), 0, "no step rows before expanding");
    await page.getByText("Earlier", { exact: true }).waitFor();
    await page.getByText("Later", { exact: true }).waitFor();
    await pause(1500);
    await shot("p404-01-all-matching-folded.jpg");

    // One click shows them all, and hides them again.
    await toggle.click();
    assert.equal(await toggle.getAttribute("aria-expanded"), "true");
    assert.equal((await toggle.innerText()).trim(), "Hide all 3 matching steps");
    await page.getByText("Upper-case").last().waitFor();
    assert.equal(await stepRows.count(), 3);
    await pause(1500);
    await shot("p404-02-matching-expanded.jpg");
    await toggle.click();
    await page.waitForFunction(() => document.querySelectorAll("[data-compare-unchanged] ~ div").length === 0);
    await pause(800);

    await page.emulateMedia({ colorScheme: "dark" });
    await pause(1200);
    await shot("p404-03-folded-dark.jpg");
    console.log("PASS #404");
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
