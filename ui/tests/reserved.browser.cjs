// Reserved seats (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 5) in Chrome against the
// real backend: a 5-seat event holds 2 seats for its VIP list. With the other
// 3 gone, a VIP still gets a seat while a non-member waits; when the
// reservation's time passes, the unused reserved seat goes to the waitlist.
// Usage: node ui/tests/reserved.browser.cjs UI_URL EVIDENCE_DIR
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
  const vip = await api("list_save", { name: "VIP", ordered: false });
  for (const email of ["mei.ling@example.test", "ravi@example.test"]) {
    await api("list_add", { id: vip.id, who: { by: "email", value: email } });
  }
  const waitlist = await api("list_save", { name: "Gala waitlist", ordered: true });
  const event = await api("event_save", { event: {
    id: null, name: "Gala night", starts: "2026-12-24T19:00", ends: "2026-12-24T23:00", allDay: false,
    timeZone: "Asia/Singapore", quota: 5, seatsBy: null, description: "", location: "Grand hall",
    opens: null, closes: null, closed: false, overflowList: waitlist.id, strictOrder: false, carryOver: [],
    priorityList: vip.id, reservedSeats: 2, reserveUntil: "2026-12-20T18:00",
  } });
  const form = await api("mini_app_save", { app: {
    id: null, name: "Gala RSVP", slug: "",
    fields: [field("name", "Name", "text", true), field("email", "Email", "email", true)],
    settings: {
      description: "", submitLabel: "RSVP", respond: "right away", accessCode: "", maxPerMinute: 0,
      thanks: "See you there! Your confirmation number is {{confirmation}}.", confirmation: { prefix: "GALA", style: "in_order" }, countBy: null,
      event: { mode: "one", eventId: event.id, eventIds: [], whenFull: "tell", carryOver: true },
      people: { matchBy: "email", customerId: false }, gate: { listId: null, message: "" },
    },
  } });
  const day = Date.parse("2026-12-01T09:00:00Z");
  await api("mini_app_import", { id: form.id, records: [["Ann Lee", "ann"], ["Bo Chen", "bo"], ["Sofia Rossi", "sofia"]].map(([name, email], i) => ({
    values: { name, email: `${email}@example.test` }, receivedAt: day + i * 3_600_000,
  })) });
  return { event, form };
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

    // Two sign-ups from Test form: a non-member waits, a VIP gets a reserved seat.
    await button("Mini apps").click();
    await page.getByRole("button", { name: /^Gala RSVP/ }).first().click();
    const tryIt = async (name, email) => {
      await button("Test form").click();
      const form = page.getByRole("complementary", { name: "Test form" });
      await form.getByRole("textbox", { name: /^Name/ }).fill(name);
      await form.getByRole("textbox", { name: /^Email/ }).pressSequentially(email, { delay: cast ? 30 : 0 });
      await button("Save practice submission", form).click();
      return form;
    };
    let form = await tryIt("Dee Tan", "dee@example.test");
    await form.getByText("Gala night is full, so you're on the waitlist: number 1 in line.", { exact: false }).waitFor();
    await pause(400);
    await shot("people-p5-01-public-waits");
    await form.getByTitle("Close", { exact: true }).click();
    form = await tryIt("Mei Ling Goh", "mei.ling@example.test");
    await form.getByText(/See you there/).waitFor();
    await pause(400);
    await shot("people-p5-02-vip-seated");
    await form.getByTitle("Close", { exact: true }).click();

    // The event says what's held back, and for whom.
    await button("Events").click();
    await page.getByRole("navigation", { name: "Events" }).getByRole("button", { name: /Gala night/ }).click();
    await page.locator("[data-reserved]").getByText("2 reserved for VIP · 1 used · until 2026-12-20 18:00").waitFor();
    await shot("people-p5-03-event");
    const reserved = page.locator("fieldset[data-reserved-settings]");
    await reserved.scrollIntoViewIfNeeded();
    await shot("people-p5-04-settings");

    // The reservation's time passes: the unused seat goes to Dee.
    await reserved.getByLabel("Reserved until").fill("2026-12-01T09:00");
    await page.locator("[data-event-save]").click();
    await page.locator("[data-reserved]").getByText(/now open to everyone/).waitFor();
    await page.getByRole("region", { name: "Waitlist" }).getByText("Nobody's waiting.").waitFor();
    await page.locator("[data-event-summary]").scrollIntoViewIfNeeded();
    await pause(500);
    await shot("people-p5-05-released");
    const records = (await api("mini_app_records", { id: data.form.id })).records;
    assert.equal(records.find((r) => r.values.email === "dee@example.test").status, "confirmed");
    assert.equal((await api("event_get", { id: data.event.id })).seatsTaken, 5);

    await page.emulateMedia({ colorScheme: "dark" });
    await reserved.scrollIntoViewIfNeeded();
    await pause(500);
    await shot("people-p5-06-dark");
    console.log("Reserved seats verification passed", browser.version(), cast ? frames + " frames" : "");
    await context.close();
  } finally {
    await browser.close();
  }
}
verify().catch((e) => { console.error(e); process.exitCode = 1; });
