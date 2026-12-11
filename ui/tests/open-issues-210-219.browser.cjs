// Run against a fresh, disposable Rust backend seeded with docs/examples/cli.
// Verifies #210, #211, #214, #215, #217, #218, #219 in real Chrome.
const assert = require("node:assert/strict");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15317", mediaDir] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");

async function api(command, body = {}, ok = true) {
  const response = await fetch(`${base}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const data = await response.json();
  assert.equal(response.ok, ok, `${command}: ${JSON.stringify(data)}`);
  return data;
}

async function verify() {
  const browser = await chromium.launch({ channel: "chrome" });
  let failures = 0;

  async function check(id, run) {
    const context = await browser.newContext({
      viewport: { width: 1440, height: 810 },
      deviceScaleFactor: 2,
      locale: "en-GB",
    });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
    const tab = (name) => page.getByRole("tab", { name, exact: typeof name === "string" });
    const shot = async (filename) => {
      const overlay = await page.locator("dialog[open], .routine-popover, .copilot-dock").count();
      const fit = page.getByTitle("Fit view (F)", { exact: true });
      if (!overlay && (await fit.isVisible())) await fit.click();
      if (mediaDir) {
        await page.screenshot({ path: `${mediaDir}/${filename}`, quality: 85, animations: "disabled" });
      }
    };
    try {
      await page.goto(base);
      await button("Greet").waitFor();
      await run({ page, button, tab, shot });
      console.log(`PASS #${id}`);
    } catch (error) {
      failures++;
      console.error(`FAIL #${id}`, error);
      if (mediaDir) await page.screenshot({ path: `${mediaDir}/failed-${id}.jpg`, quality: 80 }).catch(() => {});
    } finally {
      await context.close();
    }
  }

  try {
    // #210: Share address radio buttons respond to arrow keys & use roving tabIndex.
    await check(210, async ({ page, button, tab, shot }) => {
      const app = await api("mini_app_save", {
        app: {
          name: "Share Keyboard Check",
          fields: [{ name: "name", label: "Name", type: "text", required: true }],
          settings: {},
        },
      });
      await page.reload();
      await button("Mini apps").click();
      await page.getByRole("navigation", { name: "Mini apps" }).getByRole("button", { name: new RegExp(`^${app.name}`) }).click();
      await tab("Share").click();
      const group = page.getByRole("radiogroup", { name: "Address" });
      const radios = group.getByRole("radio");
      await radios.nth(0).waitFor();
      assert.equal(await radios.nth(0).getAttribute("tabindex"), "0");
      assert.equal(await radios.nth(1).getAttribute("tabindex"), "-1");
      assert.equal(await radios.nth(2).getAttribute("tabindex"), "-1");
      await radios.nth(0).focus();
      await page.keyboard.press("ArrowRight");
      assert.equal(await radios.nth(1).getAttribute("aria-checked"), "true");
      assert.equal(await radios.nth(1).evaluate((el) => el === document.activeElement), true);
      await shot("i210-share-radio-keys.jpg");
      await page.keyboard.press("ArrowRight");
      assert.equal(await radios.nth(2).getAttribute("aria-checked"), "true");
      await page.keyboard.press("ArrowLeft");
      assert.equal(await radios.nth(1).getAttribute("aria-checked"), "true");
      await api("mini_app_delete", { id: app.id, confirmed: { records: 0, issued: 0 } });
    });

    // #211: Event sign-up template without events disables Create and offers Create an event.
    await check(211, async ({ page, button, shot }) => {
      const existing = await api("event_list", {});
      assert.equal(existing.length, 0, "Expected fresh profile with 0 events for #211");
      await button("Mini apps").click();
      await button("New mini app").first().click();
      const dialog = page.getByRole("dialog", { name: "New mini app" });
      await dialog.locator('[data-template="event_signup"]').click();
      await dialog.getByText("No events yet. Create an event first, then come back to create this form.").waitFor();
      assert.equal(await dialog.locator("[data-gallery-create]").isDisabled(), true);
      await shot("i211-event-signup-no-events.jpg");
      await dialog.locator("[data-gallery-create-event]").click();
      await dialog.waitFor({ state: "hidden" });
      await page.getByRole("heading", { name: "Events", exact: true }).waitFor();
      await page.getByRole("textbox", { name: "Name", exact: true }).waitFor();
    });

    // #214: First-run Describe & Settings explain optional AI, key purpose, setup links, and no-key example shortcut.
    await check(214, async ({ page, button, shot }) => {
      await page.getByTitle("New workflow (⌘N)").click();
      await button(/Describe a workflow/).click();
      const callout = page.locator("[data-missing-key-callout]");
      await callout.waitFor();
      await callout.getByText("AI drafting is optional.").waitFor();
      await callout.getByRole("button", { name: "Try an example without AI", exact: true }).waitFor();
      await shot("i214-describe-beginner-help.jpg");
      await callout.getByRole("button", { name: "Add key", exact: true }).click();
      const settings = page.getByRole("dialog", { name: "Settings" });
      await settings.locator("[data-ai-optional-callout]").waitFor();
      await settings.getByText("openrouter.ai/keys").waitFor();
      await shot("i214-settings-key-setup.jpg");
      await settings.getByRole("button", { name: "Try an example without AI", exact: true }).click();
      await settings.waitFor({ state: "hidden" });
      await page.getByRole("dialog", { name: "New from template" }).waitFor();
    });

    // #215: Replaying a run keeps Preview Inputs intact and shows the replayed inputs beside the result.
    await check(215, async ({ page, button, shot }) => {
      await button("Greet").click();
      await button("Preview").click();
      const nameBox = page.getByRole("textbox", { name: /^Name/ });
      const runBtn = page.getByTitle("Run with these inputs (⌘↵)", { exact: true });
      await nameBox.fill("Maya");
      await runBtn.click();
      await page.getByText("HELLO, MAYA!", { exact: true }).waitFor();
      await nameBox.fill("Noah");
      await runBtn.click();
      await page.getByText("HELLO, NOAH!", { exact: true }).waitFor();
      const mayaRow = page.locator(".history-row").filter({ hasText: "name: Maya" }).first();
      await mayaRow.hover();
      await mayaRow.getByTitle("Replay with the same input", { exact: true }).click();
      await page.getByText("HELLO, MAYA!", { exact: true }).waitFor();
      assert.equal(await nameBox.inputValue(), "Noah");
      const inputsBanner = page.locator("[data-run-inputs]");
      await inputsBanner.waitFor();
      await inputsBanner.getByText("Inputs used for this replayed run").waitFor();
      await inputsBanner.getByText("Maya", { exact: true }).waitFor();
      await shot("i215-replay-inputs.jpg");
      await page.getByTitle("Dark", { exact: true }).click();
      await shot("i215-replay-dark.jpg");
      await page.getByTitle("Light", { exact: true }).click();
      await inputsBanner.getByRole("button", { name: "Use in Inputs", exact: true }).click();
      assert.equal(await nameBox.inputValue(), "Maya");
      assert.equal(await inputsBanner.getByRole("button", { name: "Use in Inputs", exact: true }).count(), 0);
      assert.equal(await inputsBanner.getByText("Differs from the Inputs form").count(), 0);
    });

    // #217: Published workflow form labels local link 'This computer only' with sharing guidance.
    await check(217, async ({ page, button, shot }) => {
      await page.getByTitle("New from template").click();
      const gallery = page.getByRole("dialog", { name: "New from template" });
      await gallery.locator('[data-template="workshop-signup"]').click();
      await gallery.waitFor({ state: "hidden" });
      assert.equal(await page.getByRole("dialog", { name: "Import summary" }).count(), 0);
      await page.locator("[data-template-created]").waitFor();
      await page.locator("[data-template-editor-link]").click();
      await page.getByTitle("Fit view (F)", { exact: true }).click();
      await button("Publish").click();
      await page.locator(".routine-popover").getByRole("button", { name: "Publish", exact: true }).click();
      await page.locator("[data-local-only-badge]").waitFor();
      await page.locator("[data-form-local-note]").waitFor();
      await shot("i217-workflow-form-local-only.jpg");
      const list = await api("workflow_list", {});
      const copy = list.find((w) => w.name.startsWith("Workshop sign-up ("));
      if (copy) {
        await api("routine_unpublish", { workflowId: copy.id }).catch(() => {});
        await api("workflow_delete", { id: copy.id }).catch(() => {});
      }
    });

    // #218 & #219: Records spells out month names and flags invalid From > To range without saying 'No records match'.
    await check("218-219", async ({ page, button, tab, shot }) => {
      const app = await api("mini_app_save", {
        app: {
          name: "Date Filter Check",
          fields: [{ name: "name", label: "Name", type: "text", required: true }],
          settings: {},
        },
      });
      const imported = await api("mini_app_import", {
        id: app.id,
        records: [{ values: { name: "Grace Example" }, receivedAt: Date.parse("2026-12-08T09:00:00Z") }],
      });
      assert.equal(imported.added.length, 1, JSON.stringify(imported));
      await page.reload();
      await button("Mini apps").click();
      await page.getByRole("navigation", { name: "Mini apps" }).getByRole("button", { name: new RegExp(`^${app.name}`) }).click();
      await tab(/^Records/).click();
      await page.getByRole("cell", { name: "Grace Example", exact: true }).waitFor();

      const fromInput = page.getByLabel("From", { exact: true });
      const toInput = page.getByLabel("To", { exact: true });
      await fromInput.fill("2026-12-08");
      await fromInput.press("Enter");
      await toInput.fill("2026-12-09");
      await toInput.press("Enter");
      // #361: the pickers themselves spell the dates out; no repeated summary.
      if (!(await fromInput.inputValue()).includes("8 Dec 2026")) throw new Error("From should read 8 Dec 2026");
      if (await page.locator("[data-date-summary]").count()) throw new Error("the date summary should be gone");
      await shot("i219-records-month-names.jpg");

      await fromInput.fill("2026-12-09");
      await fromInput.press("Enter");
      await toInput.fill("2026-12-08");
      await toInput.press("Enter");
      await page.locator("[data-date-range-error]").getByText(/From \(9 Dec 2026\) is after To \(8 Dec 2026\)/).waitFor();
      assert.equal(await fromInput.getAttribute("aria-invalid"), "true");
      assert.equal(await toInput.getAttribute("aria-invalid"), "true");
      assert.equal(await page.getByText("No records match", { exact: false }).count(), 0);
      assert.equal(await button("Download submissions CSV").isDisabled(), true);
      await shot("i218-records-invalid-range.jpg");

      await button("Clear").click();
      await page.getByRole("cell", { name: "Grace Example", exact: true }).waitFor();
      await api("mini_app_delete", { id: app.id, confirmed: { records: 1, issued: 1 } });
    });
  } finally {
    await browser.close();
  }

  if (failures > 0) process.exitCode = 1;
}

verify().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
