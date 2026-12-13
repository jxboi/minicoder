// Waitlists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 4) in Chrome against the
// real backend: a 3-seat Christmas event with a waitlist; past the quota a
// sign-up waits in line; deleting a confirmed record moves the first in line
// into the seat and fires List changed (promoted) once.
// Usage: node ui/tests/waitlist.browser.cjs UI_URL EVIDENCE_DIR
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
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const field = (name, label, type, required = false) => ({ name, label, type, required });

async function setup() {
  const waitlist = await api("list_save", { name: "Christmas waitlist", ordered: true });
  const event = await api("event_save", { event: {
    id: null, name: "Christmas event", starts: "2026-12-15", ends: "2026-12-30", allDay: true,
    timeZone: "Asia/Singapore", quota: 3, seatsBy: null, description: "", location: "Town hall",
    opens: null, closes: null, closed: false, overflowList: waitlist.id, strictOrder: false, carryOver: [],
  } });
  const form = await api("mini_app_save", { app: {
    id: null, name: "Christmas registration", slug: "",
    fields: [field("name", "Name", "text", true), field("email", "Email", "email", true)],
    settings: {
      description: "", submitLabel: "Register", respond: "right away", accessCode: "", maxPerMinute: 0,
      thanks: "You're in! Your confirmation number is {{confirmation}}.", confirmation: { prefix: "XMAS", style: "in_order" }, countBy: null,
      event: { mode: "one", eventId: event.id, eventIds: [], whenFull: "tell", carryOver: true },
      people: { matchBy: "email", customerId: true }, gate: { listId: null, message: "" },
    },
  } });
  const youreIn = await api("workflow_create", { name: "You're in" });
  youreIn.nodes = [
    { id: "promoted", kind: "trigger.list_changed", label: null, position: { x: 0, y: 0 }, config: { list: "Christmas waitlist", changes: "promoted" } },
    { id: "show", kind: "output.display", label: null, position: { x: 280, y: 0 }, config: { title: "Moved up" } },
  ];
  youreIn.edges = [{ id: "e", source: "promoted", sourcePort: "person", target: "show", targetPort: "in" }];
  await api("workflow_save", { workflow: youreIn });
  await api("triggers_enable", { workflowId: youreIn.id });
  const day = Date.parse("2026-12-01T09:00:00Z");
  const guests = [["Mei Ling Goh", "meiling"], ["Ravi Kumar", "ravi"], ["Sofia Rossi", "sofia"], ["Ann Lee", "ann"], ["Bo Chen", "bo"]];
  await api("mini_app_import", { id: form.id, records: guests.map(([name, email], i) => ({
    values: { name, email: `${email}@example.test` }, receivedAt: day + i * 3_600_000,
  })) });
  const statuses = (await api("mini_app_records", { id: form.id })).records.map((r) => r.status).sort();
  assert.deepEqual(statuses, ["confirmed", "confirmed", "confirmed", "waitlisted", "waitlisted"]);
  return { event, form, youreIn };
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

    // The event: 3 of 3 seats, two waiting in order, and its waitlist settings.
    const openEvent = async () => {
      await button("Events").click();
      await page.getByRole("navigation", { name: "Events" }).getByRole("button", { name: /Christmas event/ }).click();
    };
    await openEvent();
    const waiting = page.getByRole("table", { name: "Waiting" });
    await waiting.getByRole("cell", { name: "Ann Lee", exact: true }).waitFor();
    await page.getByRole("region", { name: "Waitlist" }).scrollIntoViewIfNeeded();
    await shot("people-p4-01-waitlist");
    const settings = page.locator("fieldset[data-waitlist-settings]");
    await settings.scrollIntoViewIfNeeded();
    assert.equal(await settings.getByLabel("When full, add to").inputValue(), data.event.overflowList);
    await shot("people-p4-02-settings");

    // A sixth sign-up from Test form waits at position 3.
    await button("Mini apps").click();
    await page.getByRole("button", { name: /^Christmas registration/ }).first().click();
    await button("Test form").click();
    const form = page.getByRole("complementary", { name: "Test form" });
    await form.getByRole("textbox", { name: /^Name/ }).fill("Dee Tan");
    await form.getByRole("textbox", { name: /^Email/ }).pressSequentially("dee@example.test", { delay: cast ? 35 : 0 });
    await button("Save practice submission", form).click();
    await form.getByText("Christmas event is full, so you're on the waitlist: number 3 in line.", { exact: false }).waitFor();
    await pause(400);
    await shot("people-p4-03-joined");
    await form.getByTitle("Close", { exact: true }).click();

    // Records show who's waiting; deleting a confirmed one promotes Ann.
    await page.getByRole("tab", { name: "Records" }).click();
    const records = page.getByRole("table", { name: "Records" });
    await records.getByText("waitlisted").first().waitFor();
    await shot("people-p4-04-records");
    const ravi = records.getByRole("row").filter({ hasText: "Ravi Kumar" });
    await ravi.getByTitle("Delete this record").click();
    await ravi.getByRole("button", { name: "Delete", exact: true }).click();
    await records.getByRole("row").filter({ hasText: "Ravi Kumar" }).waitFor({ state: "detached" });
    await records.getByRole("row").filter({ hasText: "Ann Lee" }).getByText("confirmed").waitFor();
    await pause(600);

    await openEvent();
    await waiting.getByRole("cell", { name: "Bo Chen", exact: true }).waitFor();
    assert.equal(await waiting.getByRole("cell", { name: "Ann Lee", exact: true }).count(), 0);
    assert.equal(await waiting.getByRole("row").nth(1).getByRole("cell").first().innerText(), "1", "Bo is now first");
    await page.getByRole("region", { name: "Waitlist" }).scrollIntoViewIfNeeded();
    await shot("people-p4-05-promoted");
    let runs = [];
    for (let i = 0; i < 40 && !runs.length; i++) {
      await sleep(100);
      runs = await api("run_list", { workflowId: data.youreIn.id });
    }
    await sleep(400);
    runs = await api("run_list", { workflowId: data.youreIn.id });
    assert.equal(runs.length, 1, "List changed (promoted) fired once");
    const run = await api("run_load", { id: runs[0].id });
    assert.equal(run.input.change, "promoted");
    assert.equal(run.input.person.email, "ann@example.test");
    assert.equal(run.input.event.name, "Christmas event");

    // Promote by hand: no seats are free, so it says so.
    await button("Promote Bo Chen").click();
    await page.getByText("Only 0 seats left; they need 1").waitFor();

    await page.emulateMedia({ colorScheme: "dark" });
    await pause(600);
    await shot("people-p4-06-dark");
    console.log("Waitlist verification passed", browser.version(), cast ? frames + " frames" : "");
    await context.close();
  } finally {
    await browser.close();
  }
}
verify().catch((e) => { console.error(e); process.exitCode = 1; });
