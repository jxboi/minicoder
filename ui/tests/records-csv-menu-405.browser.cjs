// Run against a fresh, disposable Rust backend seeded with docs/examples/cli:
//   node ui/tests/records-csv-menu-405.browser.cjs http://127.0.0.1:15392 [mediaDir] [framesDir]
// #405: Records offers both CSV exports from one "Download CSV" menu.
// Individual answers follows every Records filter; Summary counts is the
// Overview file for the same dates, and says which filters it skips.
const assert = require("node:assert/strict");
const { mkdirSync, readFileSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const [base = "http://127.0.0.1:15392", mediaDir, framesDir] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");

async function api(command, body = {}) {
  const response = await fetch(`${base}/api/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const data = await response.json();
  assert.ok(response.ok, `${command}: ${JSON.stringify(data)}`);
  return data;
}

const dataRows = (csv) => csv.trim().split(/\r?\n/).slice(1);

async function verify() {
  assert.deepEqual(await api("mini_app_list"), [], "expected a fresh profile");
  const app = await api("mini_app_save", {
    app: {
      name: "Pottery night RSVP",
      fields: [
        { label: "Name", name: "name", type: "text", required: true },
        { label: "Email", name: "email", type: "email", required: true },
        { label: "Meal", name: "meal", type: "select", options: "Vegetarian\nFish", required: true },
      ],
      settings: { description: "Thursday, 7 pm.", submitLabel: "Count me in" },
    },
  });
  await api("mini_app_publish", { id: app.id, published: true });
  const guests = [
    ["Taylor Example", "taylor@example.test", "Vegetarian"],
    ["Jordan Sample", "jordan@example.test", "Fish"],
    ["Casey Demo", "casey@example.test", "Vegetarian"],
    ["Morgan Test", "morgan@example.test", "Vegetarian"],
  ];
  for (const [name, email, meal] of guests) await api("mini_app_submit", { id: app.id, values: { name, email, meal } });
  assert.equal((await api("mini_app_get", { id: app.id })).records, 4);

  const browser = await chromium.launch({ channel: "chrome" });
  const context = await browser.newContext({ viewport: { width: 1440, height: 810 }, deviceScaleFactor: 2, locale: "en-GB", acceptDownloads: true });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
  const tab = (name) => page.getByRole("tab", { name, exact: typeof name === "string" });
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
  const apps = page.getByRole("navigation", { name: "Mini apps" });
  const csvButton = () => button("Download CSV");
  const menu = page.getByRole("menu", { name: "Download CSV" });
  const item = (name) => menu.getByRole("menuitem", { name: new RegExp(`^${name}`) });
  const download = async (name) => {
    if (!(await menu.isVisible())) await csvButton().click();
    await item(name).hover();
    await pause(700);
    const [file] = await Promise.all([page.waitForEvent("download"), item(name).click()]);
    await menu.waitFor({ state: "detached" });
    return readFileSync(await file.path(), "utf8");
  };
  const rows = () => page.locator("tbody tr");

  try {
    await page.goto(base);
    await button("Greet").waitFor();
    await cdp?.send("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 1440, maxHeight: 810, everyNthFrame: 1 });
    await button("Mini apps").click();
    await apps.getByRole("button", { name: /^Pottery night RSVP/ }).click();
    await tab(/^Records/).click();
    await page.getByRole("row").filter({ hasText: "Morgan Test" }).waitFor();
    assert.equal(await button("Download submissions CSV").count(), 0);
    await pause(800);

    // One menu, both files, each saying what it covers.
    await csvButton().click();
    await menu.waitFor();
    assert.match(await item("Individual answers").innerText(), /One row per submission: all 4 records\./);
    assert.match(await item("Summary counts").innerText(), /Counts per answer for all records\./);
    assert.equal(await item("Individual answers").evaluate((el) => el === document.activeElement), true);
    await pause(1200);
    await shot("p405-01-download-csv-menu.jpg");

    const answers = await download("Individual answers");
    assert.match(answers.split(/\r?\n/)[0], /Name/);
    assert.equal(dataRows(answers).length, 4);
    const summary = await download("Summary counts");
    assert.match(summary, /^Field,Answer,Records\r?\n/);
    assert.match(summary, /All records,all records,4/);
    assert.match(summary, /Meal,Vegetarian,3/);
    assert.match(summary, /Meal,Fish,1/);
    await pause(800);

    // Filtered: the answers follow the search; the counts say it doesn't apply.
    const search = page.getByLabel("Search records");
    await search.click();
    if (framesDir) await search.pressSequentially("Taylor", { delay: 90 });
    else await search.fill("Taylor");
    await page.getByRole("row").filter({ hasText: "Jordan Sample" }).waitFor({ state: "detached" });
    await page.locator("[data-records-total]").getByText("1 record matches").waitFor();
    await pause(600);
    await csvButton().click();
    assert.match(await item("Individual answers").innerText(), /the 1 record matching “Taylor”\./);
    assert.match(await item("Summary counts").innerText(), /The search filter doesn't apply\./);
    await pause(1500);
    await shot("p405-02-filtered-scopes.jpg");
    const filtered = await download("Individual answers");
    assert.equal(dataRows(filtered).length, 1);
    assert.match(filtered, /Taylor Example/);
    const filteredSummary = await download("Summary counts");
    assert.match(filteredSummary, /All records,all records,4/);

    // Escape closes the menu and puts focus back on the button.
    await csvButton().click();
    await menu.waitFor();
    await page.keyboard.press("Escape");
    await menu.waitFor({ state: "detached" });
    assert.equal(await csvButton().evaluate((el) => el === document.activeElement), true);

    await button("Clear").click();
    await page.getByRole("row").filter({ hasText: "Jordan Sample" }).waitFor();
    assert.equal(await rows().count(), 4);

    // Overview keeps its own summary download.
    await tab("Overview").click();
    await button("Download summary CSV").waitFor();
    await pause(800);
    await tab(/^Records/).click();
    await page.getByRole("row").filter({ hasText: "Jordan Sample" }).waitFor();

    await page.emulateMedia({ colorScheme: "dark" });
    await pause(600);
    await csvButton().click();
    await menu.waitFor();
    await item("Summary counts").hover();
    await pause(1500);
    await shot("p405-03-menu-dark.jpg");
    await page.keyboard.press("Escape");
    await pause(800);
    console.log("PASS #405");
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
