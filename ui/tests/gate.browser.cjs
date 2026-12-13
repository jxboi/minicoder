// Who can submit (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 3) in Chrome against
// the real backend: a *Members only* form refuses an email that isn't on
// its list, then accepts it once the person is added on the Lists page.
// Usage: node ui/tests/gate.browser.cjs UI_URL EVIDENCE_DIR
// MINICODER_SCREENCAST=1 also saves DevTools screencast frames to EVIDENCE_DIR/frames.
const assert = require("node:assert/strict");
const { mkdir, writeFile } = require("node:fs/promises");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const [base, media] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");
async function api(command, args = {}) {
  const response = await fetch(base + "/api/" + command, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args),
  });
  const value = await response.json();
  assert.ok(response.ok, command + ": " + JSON.stringify(value));
  return value;
}
const field = (name, label, type, required = false) => ({ name, label, type, required });

async function setup() {
  const members = await api("list_save", { name: "Members", ordered: false });
  for (const email of ["mei.ling@example.test", "ravi@example.test"]) {
    await api("list_add", { id: members.id, who: { by: "email", value: email } });
  }
  const form = await api("mini_app_save", { app: {
    id: null, name: "Members only", slug: "",
    fields: [field("name", "Name", "text", true), field("email", "Email", "email", true)],
    settings: {
      description: "Book the members' preview night.", submitLabel: "Book", respond: "right away", accessCode: "", maxPerMinute: 0,
      thanks: "You're booked. Your confirmation number is {{confirmation}}.", confirmation: { prefix: "MEM", style: "in_order" }, countBy: null,
      event: { mode: "none", eventId: null, eventIds: [], whenFull: "tell" }, people: { matchBy: "email", customerId: false },
      gate: { listId: members.id, message: "Sorry, the preview night is for members only. Ask at the front desk to join." },
    },
  } });
  return { members, form };
}

async function verify() {
  const data = await setup();
  const browser = await chromium.launch({ channel: "chrome" });
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2 });
    const page = await context.newPage();
    page.setDefaultTimeout(9000);
    page.on("pageerror", (error) => console.error(error.message));
    const cast = process.env.MINICODER_SCREENCAST;
    let frames = 0;
    if (cast) {
      await mkdir(join(media, "frames"), { recursive: true });
      const cdp = await context.newCDPSession(page);
      cdp.on("Page.screencastFrame", async ({ data, sessionId, metadata }) => {
        const n = String(++frames).padStart(5, "0");
        await writeFile(join(media, "frames", `${n}-${Math.round(metadata.timestamp * 1000)}.jpg`), Buffer.from(data, "base64"));
        await cdp.send("Page.screencastFrameAck", { sessionId }).catch(() => {});
      });
      await cdp.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810 });
    }
    const pause = (ms) => cast ? page.waitForTimeout(ms) : Promise.resolve();
    const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
    const shot = async (name) => {
      await page.screenshot({ path: join(media, name + ".jpg"), quality: 85, animations: "disabled" });
      await writeFile(join(media, name + ".aria"), await page.locator("body").ariaSnapshot());
      await pause(2500);
    };
    await page.goto(base);
    await button("Greet").waitFor();
    await pause(600);

    // The form's Who can submit.
    await button("Mini apps").click();
    await page.getByRole("button", { name: /^Members only/ }).first().click();
    await page.getByRole("tab", { name: "Settings" }).click();
    const gate = page.locator("fieldset[data-gate-settings]");
    await gate.scrollIntoViewIfNeeded();
    assert.equal(await gate.getByLabel("Who can submit").inputValue(), data.members.id);
    await shot("people-p3-01-settings");

    // Someone not on the list is refused, and nothing is saved.
    const tryIt = async (name, email) => {
      await button("Test form").click();
      const form = page.getByRole("complementary", { name: "Test form" });
      await form.getByRole("textbox", { name: /^Name/ }).fill(name);
      await form.getByRole("textbox", { name: /^Email/ }).pressSequentially(email, { delay: cast ? 35 : 0 });
      await button("Save practice submission", form).click();
      return form;
    };
    let form = await tryIt("Sofia Rossi", "sofia@example.test");
    await form.getByText("Sorry, the preview night is for members only. Ask at the front desk to join.").waitFor();
    await pause(400);
    await shot("people-p3-02-refused");
    assert.equal((await api("mini_app_records", { id: data.form.id })).records.length, 0);
    await form.getByTitle("Close", { exact: true }).click();

    // Add her to the list; the same answer is accepted straight away.
    await button("Lists").click();
    await button(/^Members/, page.getByRole("navigation", { name: "Lists" })).click();
    await page.getByLabel("Add people").pressSequentially("sofia@example.test", { delay: cast ? 35 : 0 });
    await page.getByRole("option", { name: /Add sofia@example.test/ }).click();
    await page.getByRole("table", { name: "Members" }).getByRole("cell", { name: "sofia@example.test", exact: true }).waitFor();
    await shot("people-p3-03-added");
    await button("Mini apps").click();
    await page.getByRole("button", { name: /^Members only/ }).first().click();
    form = await tryIt("Sofia Rossi", "sofia@example.test");
    await form.getByText(/You're booked/).waitFor();
    await pause(400);
    await shot("people-p3-04-accepted");
    assert.equal((await api("mini_app_records", { id: data.form.id })).records.length, 1);
    await form.getByTitle("Close", { exact: true }).click();

    await page.emulateMedia({ colorScheme: "dark" });
    await page.getByRole("tab", { name: "Settings" }).click();
    await page.locator("fieldset[data-gate-settings]").scrollIntoViewIfNeeded();
    await pause(500);
    await shot("people-p3-05-dark");
    console.log("Gate verification passed", browser.version(), cast ? frames + " frames" : "");
    await context.close();
  } finally {
    await browser.close();
  }
}
verify().catch((e) => { console.error(e); process.exitCode = 1; });
