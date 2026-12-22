// Run with a disposable, seeded Rust server as in chat.browser.cjs.
// node ui/tests/motion.browser.cjs http://127.0.0.1:15317
const assert = require("node:assert/strict");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const base = process.argv[2];
assert.equal(new URL(base).hostname, "127.0.0.1");

async function verify() {
  const browser = await chromium.launch(process.env.PLAYWRIGHT_BROWSERS_PATH ? {} : { channel: "chrome" });
  try {
    // The compact toolbar exposes the workflow actions dropdown.
    const page = await browser.newPage({ viewport: { width: 1120, height: 810 } });
    page.setDefaultTimeout(9000);
    const button = name => page.getByRole("button", { name, exact: true });
    const trigger = button("More workflow actions");
    const menu = page.locator(".topbar-overflow-menu");
    const animation = selector => page.locator(selector).first().evaluate(el => getComputedStyle(el).animationName);
    await page.goto(base);
    for (const reducedMotion of ["no-preference", "reduce"]) {
      const reduced = reducedMotion === "reduce";
      await page.emulateMedia({ reducedMotion });
      await button("New chat").click();
      await button("Build a form").hover();
      await page.mouse.down();
      const pressed = await page.locator(".chat-examples button:active").evaluate(async el => {
        await Promise.all(el.getAnimations().map(a => a.finished));
        return getComputedStyle(el).scale;
      });
      await page.mouse.up();
      assert.equal(pressed, reduced ? "none" : "0.97");

      await button("Greet").click();
      await trigger.click();
      await menu.waitFor();
      await page.keyboard.press("Escape");
      assert.ok(await trigger.evaluate(el => el === document.activeElement));
      assert.ok(await menu.evaluate(el => el.inert));
      // Reverse a pending dismissal, then close again without a timer.
      await trigger.press("Enter");
      await page.getByRole("menu", { name: "Workflow actions" }).waitFor();
      await page.keyboard.press("Escape");
      await menu.waitFor({ state: "hidden" });

      await page.getByTitle(/^Publish: keep/).click();
      assert.equal(await animation(".routine-popover"), reduced ? "none" : "dropdown-enter");
      await page.keyboard.press("Escape");
      await page.locator("[data-top-run]").click();
      await page.getByText(/^Succeeded/).first().waitFor();
      assert.equal(await animation('.run-mark[data-status="done"]'), reduced ? "none" : "mark-pop");
      console.log("Motion checks passed", reducedMotion);
    }
  } finally {
    await browser.close();
  }
}
verify().catch(error => { console.error(error); process.exitCode = 1; });
