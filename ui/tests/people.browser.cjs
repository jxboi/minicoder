// People and customer IDs (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 1) in Chrome
// against the real backend: two forms share a guest, a run adds a record,
// and **Forget this person** wipes them while seats stay counted.
// Usage: node ui/tests/people.browser.cjs UI_URL EVIDENCE_DIR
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
  assert.deepEqual(await api("people_list"), [], "an empty store has nobody");
  const event = await api("event_save", { event: {
    id: null, name: "Christmas event", starts: "2026-12-15", ends: "2026-12-30", allDay: true,
    timeZone: "Asia/Singapore", quota: 30, seatsBy: "guests", description: "", location: "Town hall",
    opens: null, closes: null, closed: false,
  } });
  const settings = (people, link, prefix = "XMAS") => ({
    description: "", submitLabel: "Register", respond: "right away", accessCode: "", maxPerMinute: 0,
    thanks: "Thanks! Your customer ID is {{customer_id}} and your confirmation number is {{confirmation}}.",
    confirmation: { prefix, style: "in_order" }, countBy: null,
    event: link ?? { mode: "none", eventId: null, eventIds: [], whenFull: "tell" }, people,
  });
  const christmas = await api("mini_app_save", { app: {
    id: null, name: "Christmas registration", slug: "",
    fields: [field("name", "Name", "text", true), field("phone", "Phone", "phone"), field("email", "Email", "email", true),
      field("address", "Address", "long_text"), field("guests", "Guests", "number")],
    settings: settings({ matchBy: "email", customerId: true }, { mode: "one", eventId: event.id, eventIds: [], whenFull: "tell" }),
  } });
  const newsletter = await api("mini_app_save", { app: {
    id: null, name: "Newsletter", slug: "",
    fields: [field("name", "Name", "text"), field("email", "Email", "email", true)],
    settings: settings({ matchBy: "email", customerId: false }, undefined, "NEWS"),
  } });
  const guests = [
    ["Mei Ling Goh", "+65 8111 2222", "meiling@example.test", "2 Pine Road", 2],
    ["Ravi Kumar", "+65 8333 4444", "ravi@example.test", "9 Cedar Way", 1],
    ["Sofia Rossi", "+65 8555 6666", "sofia@example.test", "4 Elm Street", 3],
  ];
  const day = Date.parse("2026-12-01T09:00:00Z");
  await api("mini_app_import", { id: christmas.id, records: guests.map(([name, phone, email, address, guests], i) => ({
    values: { name, phone, email, address, guests }, receivedAt: day + i * 3_600_000,
  })) });
  // A run adds Ann's sign-up, as a workflow's Add to mini app does.
  const wf = await api("workflow_create", { name: "Add guest" });
  wf.nodes = [
    { id: "start", kind: "trigger.manual", label: null, position: { x: 0, y: 0 }, config: {} },
    { id: "add", kind: "output.mini_app_add", label: null, position: { x: 280, y: 0 }, config: { miniApp: christmas.slug } },
  ];
  wf.edges = [{ id: "e", source: "start", sourcePort: "out", target: "add", targetPort: "values" }];
  await api("workflow_save", { workflow: wf });
  await api("run_workflow", { workflowId: wf.id, input: {
    name: "Ann Lee", phone: "+65 9123 4567", email: "ann.lee@example.test", address: "1 Holly Lane", guests: 2,
  } });
  let records = [];
  for (let i = 0; i < 50 && records.length < 4; i++) {
    await new Promise((r) => setTimeout(r, 100));
    records = (await api("mini_app_records", { id: christmas.id })).records;
  }
  assert.equal(records.length, 4, "the run added Ann's record");
  await api("mini_app_import", { id: newsletter.id, records: [
    { values: { name: "Ann Lee", email: "ANN.LEE@example.test" }, receivedAt: Date.now() - 60_000 },
  ] });
  const people = await api("people_list");
  assert.deepEqual(people.map((p) => p.customerId).sort(), ["C-0001", "C-0002", "C-0003", "C-0004"]);
  const ann = people.find((p) => p.email === "ann.lee@example.test");
  assert.equal(ann.records, 2, "two forms that share an email share one person");
  const annRecord = records.find((r) => r.values.name === "Ann Lee");
  assert.equal(annRecord.values.customer_id, ann.customerId);
  assert.equal((await api("event_list"))[0].seatsTaken, 8);
  return { christmas, event, ann, annRecord, wf };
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
    const button = (name) => page.getByRole("button", { name, exact: typeof name === "string" });
    const shot = async (name) => {
      await page.screenshot({ path: join(media, name + ".jpg"), quality: 85, animations: "disabled" });
      await writeFile(join(media, name + ".aria"), await page.locator("body").ariaSnapshot());
      await pause(2500);
    };
    await page.goto(base);
    await button("Greet").waitFor();
    await pause(800);

    // People: everyone across forms, with their customer IDs.
    await button("People").click();
    const list = page.getByRole("navigation", { name: "People" });
    await list.getByText("C-0004").waitFor();
    await pause(600);
    await list.getByRole("button", { name: /Ann Lee/ }).click();
    const person = page.locator("[data-person-page]");
    await person.getByText("ann.lee@example.test").waitFor();
    await person.getByRole("cell", { name: "Newsletter" }).waitFor();
    await person.getByRole("cell", { name: "Christmas registration" }).waitFor();
    await shot("people-p1-01-person");

    // Search narrows the list.
    await page.getByLabel("Search people").pressSequentially("ravi", { delay: cast ? 60 : 0 });
    await list.getByRole("button", { name: /Sofia Rossi/ }).waitFor({ state: "detached" });
    assert.equal(await list.getByRole("button").count(), 1);
    await list.getByRole("button", { name: /Ravi Kumar/ }).waitFor();
    await pause(800);
    await page.getByLabel("Search people").fill("");
    await list.getByText("C-0004").waitFor();

    // Forget Ann: the confirmation says what goes.
    await list.getByRole("button", { name: /Ann Lee/ }).click();
    await button("Forget this person").click();
    const dialog = page.getByRole("dialog", { name: "Forget Ann Lee" });
    await dialog.getByText("This wipes 2 records and 1 run.").waitFor();
    await shot("people-p1-02-forget");
    await dialog.getByRole("button", { name: "Forget this person" }).click();
    await page.getByText(/Forgot C-000\d: 2 records and 1 run wiped/).waitFor();
    await pause(500);
    await shot("people-p1-03-forgotten");
    const left = await api("people_list");
    assert.equal(left.length, 3);
    assert.ok(!left.some((p) => p.customerId === data.ann.customerId));
    const forgotten = await api("mini_app_records", { id: data.christmas.id });
    const blank = forgotten.records.find((r) => r.id === data.annRecord.id);
    assert.equal(blank.confirmation, "forgotten");
    assert.deepEqual(blank.values, { guests: 2 });
    assert.equal((await api("event_list"))[0].seatsTaken, 8, "seats stay counted");
    const runs = await api("run_list", { workflowId: data.wf.id });
    assert.equal(runs[0].status, "succeeded");
    const run = await api("run_load", { id: runs[0].id });
    assert.equal(run.input, "[forgotten]");
    assert.ok(!JSON.stringify(run).includes("ann.lee@example.test"));

    // A form's People settings.
    await button("Mini apps").click();
    await page.getByRole("button", { name: /^Christmas registration/ }).first().click();
    await page.getByRole("tab", { name: "Settings" }).click();
    const fieldset = page.locator("fieldset[data-people-settings]");
    await fieldset.scrollIntoViewIfNeeded();
    await fieldset.getByText("Customer ID", { exact: true }).waitFor();
    await shot("people-p1-04-form-settings");

    // Settings › People: the format is locked once IDs are given out.
    await page.getByRole("button", { name: "Settings" }).last().click();
    await page.getByRole("dialog", { name: "Settings" }).getByRole("button", { name: "People" }).click();
    await page.locator("[data-customer-id-example]").getByText(/next is C-0005/).waitFor();
    await shot("people-p1-05-settings");
    await page.keyboard.press("Escape");

    await page.emulateMedia({ colorScheme: "dark" });
    await button("People").click();
    await list.getByRole("button", { name: /Sofia Rossi/ }).click();
    await page.locator("[data-person-page]").getByText("sofia@example.test").waitFor();
    await pause(500);
    await shot("people-p1-06-dark");
    console.log("People verification passed", browser.version(), cast ? frames + " frames" : "");
    await context.close();
  } finally {
    await browser.close();
  }
}
verify().catch((e) => { console.error(e); process.exitCode = 1; });
