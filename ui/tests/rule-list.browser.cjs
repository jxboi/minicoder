// Rule lists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 6) in Chrome against the
// real backend: *Members* follows the *Annual signup* form's Member? answer.
// A new Yes makes that person able to submit *Members only* at once; a later
// No takes them off, with one change in the history.
// Usage: node ui/tests/rule-list.browser.cjs UI_URL EVIDENCE_DIR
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
const field = (name, label, type, extra = {}) => ({ name, label, type, required: true, ...extra });
const settings = (gate) => ({
  description: "", submitLabel: "Submit", respond: "right away", accessCode: "", maxPerMinute: 0,
  thanks: "Thanks! Your confirmation number is {{confirmation}}.", confirmation: { prefix: "", style: "in_order" }, countBy: null,
  event: { mode: "none", eventId: null, eventIds: [], whenFull: "tell", carryOver: true },
  people: { matchBy: "email", customerId: false }, gate,
});

async function setup() {
  const members = await api("list_save", { name: "Members", ordered: false });
  const annual = await api("mini_app_save", { app: {
    id: null, name: "Annual signup", slug: "",
    fields: [field("name", "Name", "text"), field("email", "Email", "email"), field("member", "Member?", "select", { options: "Yes\nNo" })],
    settings: settings({ listId: null, message: "" }),
  } });
  const preview = await api("mini_app_save", { app: {
    id: null, name: "Members only", slug: "",
    fields: [field("name", "Name", "text"), field("email", "Email", "email")],
    settings: settings({ listId: members.id, message: "Members only: renew on the Annual signup first." }),
  } });
  const day = Date.parse("2026-12-01T09:00:00Z");
  await api("mini_app_import", { id: annual.id, records: [
    { values: { name: "Ann Lee", email: "ann@example.test", member: "Yes" }, receivedAt: day },
    { values: { name: "Bo Chen", email: "bo@example.test", member: "No" }, receivedAt: day + 3_600_000 },
  ] });
  return { members, annual, preview };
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

    // Members follow a rule over the Annual signup's Member? answer.
    const openMembers = async () => {
      await button("Lists").click();
      await button(/^Members/, page.getByRole("navigation", { name: "Lists" })).click();
    };
    await openMembers();
    const rule = page.locator("fieldset[data-list-rule]");
    await rule.getByLabel("A rule").check();
    await rule.getByLabel("Rule form").selectOption({ label: "Annual signup" });
    await rule.getByLabel("Rule field").selectOption({ label: "Member?" });
    await rule.getByLabel("Rule value").pressSequentially("Yes", { delay: cast ? 60 : 0 });
    await button("Save rule", rule).click();
    const members = page.getByRole("table", { name: "Members" });
    await members.getByRole("cell", { name: "Ann Lee", exact: true }).waitFor();
    assert.equal(await members.getByRole("cell", { name: "Bo Chen", exact: true }).count(), 0);
    assert.equal(await page.getByLabel("Add people").count(), 0, "nobody is added by hand");
    await shot("people-p6-01-rule");

    const tryIt = async (app, values) => {
      await button("Mini apps").click();
      await page.getByRole("button", { name: new RegExp(`^${app}`) }).first().click();
      await button("Test form").click();
      const form = page.getByRole("complementary", { name: "Test form" });
      for (const [label, value] of Object.entries(values)) {
        const box = form.getByRole("textbox", { name: new RegExp(`^${label}`) });
        if (await box.count()) await box.fill(value);
        else await form.getByLabel(new RegExp(`^${label}`)).first().selectOption(value).catch(() => form.getByRole("radio", { name: value }).check());
      }
      await button("Save practice submission", form).click();
      return form;
    };
    // Bo isn't a member yet: Members only refuses him.
    let form = await tryIt("Members only", { Name: "Bo Chen", Email: "bo@example.test" });
    await form.getByText("Members only: renew on the Annual signup first.").waitFor();
    await pause(400);
    await shot("people-p6-02-refused");
    await form.getByTitle("Close", { exact: true }).click();
    // He answers Yes on the Annual signup, and is let in straight away.
    form = await tryIt("Annual signup", { Name: "Bo Chen", Email: "bo@example.test", "Member?": "Yes" });
    await form.getByText(/Thanks!/).waitFor();
    await form.getByTitle("Close", { exact: true }).click();
    form = await tryIt("Members only", { Name: "Bo Chen", Email: "bo@example.test" });
    await form.getByText(/Thanks!/).waitFor();
    await pause(400);
    await shot("people-p6-03-accepted");
    await form.getByTitle("Close", { exact: true }).click();
    // Ann answers No: she's off the list, with one change.
    form = await tryIt("Annual signup", { Name: "Ann Lee", Email: "ann@example.test", "Member?": "No" });
    await form.getByText(/Thanks!/).waitFor();
    await form.getByTitle("Close", { exact: true }).click();
    await openMembers();
    await members.getByRole("cell", { name: "Bo Chen", exact: true }).waitFor();
    assert.equal(await members.getByRole("cell", { name: "Ann Lee", exact: true }).count(), 0);
    await button("History").click();
    const history = page.getByRole("complementary", { name: "Membership history" });
    await history.getByText("no longer eligible").waitFor();
    assert.equal(await history.getByText("no longer eligible").count(), 1);
    await pause(400);
    await shot("people-p6-04-history");

    await page.emulateMedia({ colorScheme: "dark" });
    await pause(600);
    await shot("people-p6-05-dark");
    console.log("Rule list verification passed", browser.version(), cast ? frames + " frames" : "");
    await context.close();
  } finally {
    await browser.close();
  }
}
verify().catch((e) => { console.error(e); process.exitCode = 1; });
