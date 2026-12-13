// Lists (docs/PEOPLE-AND-LISTS-PLAN.md, Phase 2) in Chrome against the real
// backend: a workflow puts each confirmed sign-up on *Newsletter*, people are
// added and removed by hand, an ordered *Waitlist* is reordered, history
// shows who moved and why, and removing a member fires List changed once.
// Usage: node ui/tests/lists.browser.cjs UI_URL EVIDENCE_DIR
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
async function until(f, what) {
  for (let i = 0; i < 80; i++) {
    const v = await f();
    if (v) return v;
    await sleep(100);
  }
  throw new Error("timed out waiting for " + what);
}
const field = (name, label, type, required = false) => ({ name, label, type, required });
const node = (id, kind, x, config) => ({ id, kind, label: null, position: { x, y: 0 }, config });
const edge = (id, source, sourcePort, target, targetPort) => ({ id, source, sourcePort, target, targetPort });

async function workflow(name, nodes, edges) {
  const wf = await api("workflow_create", { name });
  Object.assign(wf, { nodes, edges });
  await api("workflow_save", { workflow: wf });
  return wf;
}

async function setup() {
  const event = await api("event_save", { event: {
    id: null, name: "Christmas event", starts: "2026-12-15", ends: "2026-12-30", allDay: true,
    timeZone: "Asia/Singapore", quota: 30, seatsBy: null, description: "", location: "Town hall",
    opens: null, closes: null, closed: false,
  } });
  const form = await api("mini_app_save", { app: {
    id: null, name: "Christmas registration", slug: "",
    fields: [field("name", "Name", "text", true), field("email", "Email", "email", true), field("phone", "Phone", "phone")],
    settings: {
      description: "", submitLabel: "Register", respond: "right away", accessCode: "", maxPerMinute: 0,
      thanks: "Thanks! Your customer ID is {{customer_id}}.", confirmation: { prefix: "XMAS", style: "in_order" }, countBy: null,
      event: { mode: "one", eventId: event.id, eventIds: [], whenFull: "tell" }, people: { matchBy: "email", customerId: true },
    },
  } });
  const newsletter = await api("list_save", { name: "Newsletter", ordered: false });
  const waitlist = await api("list_save", { name: "Waitlist", ordered: true });
  await api("list_save", { name: "VIP", ordered: false });
  const join = await workflow("Join newsletter", [
    node("signed", "trigger.mini_app", 0, { miniApp: form.slug, fields: ["name", "email", "phone"] }),
    node("confirmed", "logic.if", 280, { condition: '{{ input.status == "confirmed" }}' }),
    node("add", "output.list_add", 560, { list: "Newsletter", by: "record", who: "" }),
  ], [edge("e1", "signed", "record", "confirmed", "in"), edge("e2", "confirmed", "true", "add", "who")]);
  const goodbye = await workflow("Goodbye note", [
    node("left", "trigger.list_changed", 0, { list: "Newsletter", changes: "left" }),
    node("show", "output.display", 280, { title: "Left the newsletter" }),
  ], [edge("e1", "left", "person", "show", "in")]);
  for (const w of [join, goodbye]) await api("triggers_enable", { workflowId: w.id });
  const add = await workflow("Add guest", [
    node("start", "trigger.manual", 0, {}),
    node("add", "output.mini_app_add", 280, { miniApp: form.slug }),
  ], [edge("e", "start", "out", "add", "values")]);
  for (const [name, email] of [["Mei Ling Goh", "meiling@example.test"], ["Ravi Kumar", "ravi@example.test"], ["Sofia Rossi", "sofia@example.test"]]) {
    await api("run_workflow", { workflowId: add.id, input: { name, email } });
    await sleep(150);
  }
  await until(async () => (await api("list_members", { id: newsletter.id })).length === 3, "three newsletter members");
  for (const email of ["ana@example.test", "ben@example.test", "chloe@example.test"]) {
    await api("list_add", { id: waitlist.id, who: { by: "email", value: email } });
  }
  return { newsletter, waitlist, join, goodbye };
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
      const fit = page.getByTitle("Fit view (F)", { exact: true });
      if (await fit.isVisible()) await fit.click();
      await page.screenshot({ path: join(media, name + ".jpg"), quality: 85, animations: "disabled" });
      await writeFile(join(media, name + ".aria"), await page.locator("body").ariaSnapshot());
      await pause(2500);
    };
    await page.goto(base);
    await button("Greet").waitFor();
    await pause(600);

    // The newsletter, filled by the Join newsletter workflow.
    await button("Lists").click();
    const nav = page.getByRole("navigation", { name: "Lists" });
    await button(/^Newsletter/, nav).click();
    const members = page.getByRole("table", { name: "Members" });
    await members.getByRole("cell", { name: "Sofia Rossi", exact: true }).waitFor();
    assert.equal(await members.getByRole("cell", { name: "Workflow", exact: true }).count(), 3);
    await shot("people-p2-01-newsletter");

    // Add someone new by email.
    await page.getByLabel("Add people").pressSequentially("dee@example.test", { delay: cast ? 45 : 0 });
    const add = page.getByRole("option", { name: /Add dee@example.test/ });
    await add.waitFor();
    await shot("people-p2-02-add");
    await add.click();
    await members.getByRole("cell", { name: "dee@example.test", exact: true }).waitFor();

    // Remove Ravi: Goodbye note runs once.
    await button("Remove Ravi Kumar").click();
    await members.getByRole("cell", { name: "Ravi Kumar", exact: true }).waitFor({ state: "detached" });
    await button("History").click();
    const history = page.getByRole("complementary", { name: "Membership history" });
    await history.getByText("removed by hand").waitFor();
    await pause(500);
    await shot("people-p2-03-history");
    const runs = await until(async () => {
      const r = await api("run_list", { workflowId: data.goodbye.id });
      return r.length && r.every((x) => x.status !== "running") && r;
    }, "the goodbye run");
    await sleep(400);
    assert.equal((await api("run_list", { workflowId: data.goodbye.id })).length, 1, "List changed fired once");
    const run = await api("run_load", { id: runs[0].id });
    assert.equal(run.input.change, "left");
    assert.equal(run.input.person.email, "ravi@example.test");
    await button("Close history").click();

    // Reorder the waitlist.
    await button(/^Waitlist/, nav).click();
    await members.getByRole("cell", { name: "chloe@example.test", exact: true }).waitFor();
    await page.getByRole("button", { name: /^Move .* up$/ }).last().click();
    await until(async () => (await api("list_members", { id: data.waitlist.id }))[1]?.person.email === "chloe@example.test", "chloe moved up");
    await members.getByRole("row").nth(2).getByText("chloe@example.test").waitFor();
    await pause(400);
    await shot("people-p2-04-waitlist");

    // The list nodes in the editor.
    await page.getByRole("button", { name: "Join newsletter", exact: true }).click();
    await page.getByTitle("Fit view (F)", { exact: true }).click();
    await pause(400);
    await page.locator(".react-flow__node[data-id=\"add\"]").click().catch(async (e) => {
      await page.screenshot({ path: join(media, "debug.jpg"), quality: 60 });
      throw e;
    });
    await page.locator("[data-list-picker]").waitFor();
    assert.equal(await page.locator("[data-list-picker]").inputValue(), "Newsletter");
    await shot("people-p2-05-node");

    await page.emulateMedia({ colorScheme: "dark" });
    await button("Lists").click();
    await button(/^Newsletter/, nav).click();
    await members.getByRole("cell", { name: "dee@example.test", exact: true }).waitFor();
    await pause(500);
    await shot("people-p2-06-dark");
    console.log("Lists verification passed", browser.version(), cast ? frames + " frames" : "");
    await context.close();
  } finally {
    await browser.close();
  }
}
verify().catch((e) => { console.error(e); process.exitCode = 1; });
