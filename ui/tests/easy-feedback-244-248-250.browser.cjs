// Run against a fresh disposable Rust backend (e.g. `pnpm dev:ui -- --memory` or `minicoder-cli`).
// Verifies #244, #248, #250 in real Chrome and captures PR media + screencast frames.
// Usage: node ui/tests/easy-feedback-244-248-250.browser.cjs BASE_URL API_URL [MEDIA_DIR] [FRAMES_DIR]
const assert = require("node:assert/strict");
const { mkdir, writeFile } = require("node:fs/promises");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [base, apiBaseArg, mediaDir, framesDir] = process.argv.slice(2);
const apiBase = apiBaseArg || base;
for (const u of [base, apiBase]) {
  const host = new URL(u).hostname;
  assert.ok(host === "127.0.0.1" || host === "localhost", `Expected loopback URL: ${u}`);
}

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function api(command, body = {}, expected = true) {
  const response = await fetch(`${apiBase}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const text = await response.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = text;
  }
  assert.equal(response.ok, expected, `${command} (${response.status}): ${text}`);
  return data;
}

async function seedMiniApps() {
  const contact = await api("mini_app_save", {
    app: {
      name: "Contact",
      fields: [
        { name: "name", label: "Name", type: "text", required: true },
        { name: "email", label: "Email", type: "email", required: true },
      ],
      settings: {
        submitLabel: "Send",
        thanks: "Thanks, we got your message",
        respond: "thank you",
        accessCode: "",
        contact: "",
      },
    },
  });
  await api("mini_app_submit", {
    id: contact.id,
    values: { name: "Taylor Reed", email: "taylor@example.test" },
  });
  await api("mini_app_submit", {
    id: contact.id,
    values: { name: "Jordan Lee", email: "jordan@example.test" },
  });

  const feedback = await api("mini_app_save", {
    app: {
      name: "Feedback Box",
      fields: [
        { name: "name", label: "Name", type: "text", required: true },
        { name: "note", label: "Note", type: "text", required: false },
      ],
      settings: {
        submitLabel: "Submit",
        thanks: "Thank you for your feedback",
        respond: "thank you",
        accessCode: "",
        contact: "",
      },
    },
  });
  await api("mini_app_submit", {
    id: feedback.id,
    values: { name: "Samira Patel", note: "Fast check-in" },
  });

  return { contact, feedback };
}

async function verify() {
  if (mediaDir) await mkdir(mediaDir, { recursive: true });
  if (framesDir) await mkdir(framesDir, { recursive: true });

  const { contact, feedback } = await seedMiniApps();

  const browser = await chromium.launch(
    process.env.PLAYWRIGHT_BROWSERS_PATH ? { args: ["--disable-gpu"] } : { channel: "chrome" },
  );
  const context = await browser.newContext({
    viewport: { width: 1440, height: 810 },
    deviceScaleFactor: 2,
    locale: "en-GB",
  });
  const page = await context.newPage();
  page.setDefaultTimeout(20000);

  const cdp = framesDir ? await context.newCDPSession(page) : null;
  const frames = [];
  if (cdp) {
    cdp.on("Page.screencastFrame", async (ev) => {
      const idx = frames.length;
      const file = join(framesDir, `frame-${String(idx).padStart(5, "0")}.jpg`);
      const ts = ev.metadata?.timestamp ?? Date.now() / 1000;
      frames.push({ file, ts });
      await writeFile(file, Buffer.from(ev.data, "base64"));
      await cdp.send("Page.screencastFrameAck", { sessionId: ev.sessionId }).catch(() => {});
    });
    await cdp.send("Page.startScreencast", { format: "jpeg", quality: 90, everyNthFrame: 1 });
  }

  const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
  const tab = (name, scope = page) => scope.getByRole("tab", { name, exact: typeof name === "string" });

  const fitIfCanvas = async () => {
    const overlay = await page.locator("dialog[open], .routine-popover, .copilot-dock").count();
    const fit = page.getByTitle("Fit view (F)", { exact: true });
    if (!overlay && (await fit.isVisible().catch(() => false))) {
      await fit.click();
      await pause(260);
    }
  };

  const shot = async (filename, dwellMs = 1500) => {
    await fitIfCanvas();
    if (framesDir) await pause(dwellMs);
    if (mediaDir) {
      await page.screenshot({
        path: join(mediaDir, filename),
        type: "jpeg",
        quality: 85,
        animations: "disabled",
      });
    }
  };

  try {
    await page.goto(base);
    await button("Greet").waitFor();

    // -----------------------------------------------------------------------
    // #248: Open no-setup template directly on runnable Preview
    // -----------------------------------------------------------------------
    await page.getByTitle("New from template", { exact: true }).click();
    const gallery = page.getByRole("dialog", { name: "New from template" });
    await gallery.waitFor();
    await gallery.locator('[data-template="workshop-signup"]').click();
    await gallery.waitFor({ state: "hidden" });

    assert.equal(await page.getByRole("dialog", { name: "Import summary" }).count(), 0, "No-setup template must not show Import summary");

    const notice = page.locator("[data-template-created]");
    await notice.waitFor();
    await notice.getByText("Created from template", { exact: true }).waitFor();
    await notice.getByText(/Workshop sign-up/).waitFor();
    const editorTab = button("Editor");
    await editorTab.waitFor();

    // Verify landed in runnable Preview without auto-running or auto-publishing.
    await page.getByText("Ready to run", { exact: true }).waitFor();
    await button("Publish").waitFor();
    assert.equal(await page.locator(".history-row").count(), 0, "Template must not auto-run");
    await shot("ef-248-template-preview.jpg", 1800);

    // Run a synthetic booking directly from the Preview we landed on.
    await page.getByTitle("Run with these inputs (⌘↵)", { exact: true }).click();
    await page
      .getByText("Ada Lovelace <ada@example.com> booked Morning (9–12) for 2 people. Subscribed to future workshops.", {
        exact: true,
      })
      .waitFor();
    await shot("ef-248-template-run.jpg", 1700);

    // Return to the editor from Preview.
    await editorTab.click();
    await page.getByTitle("Fit view (F)", { exact: true }).waitFor();
    await fitIfCanvas();
    await pause(800);

    // Companion workflow template (Greet -> Shout) keeps the Import summary checklist.
    await page.getByTitle("New from template", { exact: true }).click();
    await gallery.waitFor();
    await gallery.locator('[data-template="greet"]').click();
    const importSummary = page.getByRole("dialog", { name: "Import summary" });
    await importSummary.waitFor();
    await importSummary.getByText(/Saved with the workflow it calls: “Shout/).waitFor();
    await shot("ef-248-checklist-kept.jpg", 1500);
    await button("Open workflow", importSummary).click();
    await importSummary.waitFor({ state: "hidden" });
    console.log("PASS #248");

    // -----------------------------------------------------------------------
    // #244: Retain Mini App Records search/filters within one Mini App
    // -----------------------------------------------------------------------
    await button("Mini apps").click();
    const appNav = page.getByRole("navigation", { name: "Mini apps" });
    await appNav.getByRole("button", { name: new RegExp(`^${contact.name}`) }).click();
    await tab(/^Records/).click();
    await page.getByRole("cell", { name: "Taylor Reed", exact: true }).waitFor();
    await page.getByRole("cell", { name: "Jordan Lee", exact: true }).waitFor();

    const searchBox = page.getByLabel("Search records", { exact: true });
    const sourceSelect = page.getByRole("combobox", { name: "Source" });
    await searchBox.fill("Taylor");
    await sourceSelect.selectOption("practice");
    await page.locator("[data-records-total]").getByText("1 record matches", { exact: true }).waitFor();
    assert.equal(await page.getByRole("cell", { name: "Jordan Lee", exact: true }).count(), 0);
    await shot("ef-244-records-filtered.jpg", 1600);

    // Switch to Fields tab and return to Records -> filters & count stay intact.
    await tab("Fields").click();
    await page.locator("[data-builder]").waitFor();
    await pause(600);
    await tab(/^Records/).click();
    await page.locator("[data-records-total]").getByText("1 record matches", { exact: true }).waitFor();
    assert.equal(await searchBox.inputValue(), "Taylor");
    assert.equal(await sourceSelect.inputValue(), "practice");
    await button("Clear").waitFor();
    await shot("ef-244-records-retained.jpg", 1700);

    // Switch to another Mini App (Feedback Box) -> search and filters do NOT carry over.
    await appNav.getByRole("button", { name: new RegExp(`^${feedback.name}`) }).click();
    await tab(/^Records/).click();
    await page.getByRole("cell", { name: "Samira Patel", exact: true }).waitFor();
    assert.equal(await searchBox.inputValue(), "");
    assert.equal(await sourceSelect.inputValue(), "");
    assert.equal(await button("Clear").count(), 0);
    await shot("ef-244-other-app-clean.jpg", 1500);

    // Switch back to Contact -> Clear restores both records.
    await appNav.getByRole("button", { name: new RegExp(`^${contact.name}`) }).click();
    await tab(/^Records/).click();
    assert.equal(await searchBox.inputValue(), "Taylor");
    await button("Clear").click();
    await page.getByRole("cell", { name: "Jordan Lee", exact: true }).waitFor();
    console.log("PASS #244");

    // -----------------------------------------------------------------------
    // #250: Share -> direct path to focused Local network setting & return
    // -----------------------------------------------------------------------
    await tab("Share").click();
    await page.getByTitle("Publish the page", { exact: true }).click();
    await page.getByText("Contact is published").waitFor();

    const localNetRadio = page.getByRole("radio", { name: /^People on my Wi-Fi/ });
    await localNetRadio.click();
    const shareBlocked = page.locator("[data-share-blocked]");
    await shareBlocked.waitFor();
    await shareBlocked.getByText(/anyone on the same Wi-Fi/i).waitFor();
    await shareBlocked.getByText(/unencrypted HTTP/i).waitFor();
    await shareBlocked.getByText(/access code/i).waitFor();
    const openSettingBtn = button("Open Local network setting", shareBlocked);
    await openSettingBtn.waitFor();
    await shot("ef-250-share-local-network.jpg", 1800);

    // Click Open Local network setting -> opens Settings -> Routines directly on the focused, still-off switch.
    await openSettingBtn.click();
    const settingsDialog = page.getByRole("dialog", { name: "Settings" });
    await settingsDialog.waitFor();
    const localNetCard = settingsDialog.locator("[data-local-network]");
    await localNetCard.waitFor();
    assert.equal(await localNetCard.getAttribute("data-focused-setting"), "true");
    const localNetSwitch = settingsDialog.locator("#setting-local-network-switch");
    assert.equal(await localNetSwitch.getAttribute("aria-checked"), "false", "Must never silently turn on LAN sharing");
    await page.waitForFunction(() => document.activeElement?.id === "setting-local-network-switch");
    await localNetCard.locator("[data-local-network-exposure]").waitFor();
    await shot("ef-250-settings-focused.jpg", 1800);

    // Close without enabling -> returns to the same Mini App, Share tab, Local network selected, button focused.
    await page.keyboard.press("Escape");
    await settingsDialog.waitFor({ state: "hidden" });
    assert.equal(await localNetRadio.getAttribute("aria-checked"), "true");
    await openSettingBtn.waitFor();
    await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "Open Local network setting");

    // Verify Dark theme on Share Local network
    await page.emulateMedia({ colorScheme: "dark" });
    await page.locator("html.dark").waitFor();
    await pause(500);
    await shot("ef-250-share-dark.jpg", 2000);

    // Stop screencast before toggling real LAN sharing so the machine's LAN IP never enters recorded media.
    if (cdp && framesDir && frames.length > 0) {
      await pause(800);
      await cdp.send("Page.stopScreencast").catch(() => {});
      const lines = ["ffconcat version 1.0"];
      for (let i = 0; i < frames.length; i++) {
        const cur = frames[i];
        const nextTs = i + 1 < frames.length ? frames[i + 1].ts : cur.ts + 1.2;
        const dur = Math.min(2.2, Math.max(0.04, nextTs - cur.ts));
        lines.push(`file '${cur.file}'`);
        lines.push(`duration ${dur.toFixed(4)}`);
      }
      lines.push(`file '${frames[frames.length - 1].file}'`);
      await writeFile(join(framesDir, "frames.ffconcat"), lines.join("\n"));
      const total = frames.reduce(
        (acc, f, idx) => acc + Math.min(2.2, Math.max(0.04, (idx + 1 < frames.length ? frames[idx + 1].ts : f.ts + 1.2) - f.ts)),
        0,
      );
      console.log(`Recorded ${frames.length} screencast frames (~${total.toFixed(1)}s)`);
    }

    // Verify explicit enable updates Share immediately on return and stays on Local network.
    await openSettingBtn.click();
    await settingsDialog.waitFor();
    await localNetSwitch.click();
    await settingsDialog.locator('#setting-local-network-switch[aria-checked="true"]').waitFor();
    await page.keyboard.press("Escape");
    await settingsDialog.waitFor({ state: "hidden" });
    // Share immediately refreshes out of the "Local network sharing is off" state and stays on Local network.
    await openSettingBtn.waitFor({ state: "hidden" });
    assert.equal(await localNetRadio.getAttribute("aria-checked"), "true");

    // Reset Local network back to off and theme back to light cleanly.
    const curSettings = await api("routine_settings");
    await api("routine_save_settings", { settings: { ...curSettings, localNetwork: false } });
    await page.emulateMedia({ colorScheme: "light" });
    await page.locator("html:not(.dark)").waitFor();
    console.log("PASS #250");
  } finally {
    // Clean up temporary created workflows/mini apps in case backend is reused.
    const workflows = await api("workflow_list").catch(() => []);
    for (const w of workflows) {
      if (w.name.startsWith("Workshop sign-up (") || w.name.startsWith("Greet (") || w.name.startsWith("Shout (")) {
        await api("workflow_delete", { id: w.id }).catch(() => {});
      }
    }
    await api("mini_app_delete", { id: contact.id, confirmed: { records: 2, issued: 0 } }).catch(() => {});
    await api("mini_app_delete", { id: feedback.id, confirmed: { records: 1, issued: 0 } }).catch(() => {});
    await context.close();
    await browser.close();
  }
}

verify().catch((err) => {
  console.error(err);
  process.exit(1);
});
