// Run against the disposable profile and loopback fixtures in the feature map.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const [app, notion, outlook] = process.argv.slice(2);
for (const base of [app, notion, outlook]) {
  const url = new URL(base);
  assert.equal(url.protocol, "http:");
  assert.equal(url.hostname, "127.0.0.1");
}
const fixture = JSON.parse(await readFile(new URL("../docs/examples/verification/notion-attention-digest.json", import.meta.url)));
const pause = () => new Promise((resolve) => setTimeout(resolve, 50));
async function call(path, args, expected = true) {
  const response = await fetch(`${app}/api/${path}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(args),
  });
  const result = await response.json();
  assert.equal(response.ok, expected, JSON.stringify(result));
  return result;
}
async function control(path, method = "POST") {
  const response = await fetch(`${notion}/_standin/${path}`, { method });
  assert.ok(response.ok);
  return response.json();
}
const writes = () => control("writes", "GET");
async function save(graph) {
  await call("workflow_save", { workflow: graph });
}
async function run() {
  return call("run_workflow", { workflowId: fixture.id });
}
async function until(id, predicate) {
  for (let i = 0; i < 260; i++) {
    const response = await fetch(`${app}/api/run_load`, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ id }),
    });
    if (response.ok) {
      const record = await response.json();
      if (predicate(record)) return record;
      if (["succeeded", "failed", "cancelled"].includes(record.status))
        assert.fail(JSON.stringify({ status: record.status, error: record.error, nodes: record.nodes }));
    }
    await pause();
  }
  assert.fail("Timed out waiting for workflow state");
}
async function answer(id, wait, choice, ok = true) {
  return call("run_answer", { runId: id, key: wait.key, choice }, ok);
}
async function proposal() {
  const id = await run();
  const waiting = await until(id, (r) => r.waits?.length > 0);
  assert.match(waiting.nodes.display.outputs.display.value, /Release checklist needs a decision/);
  assert.match(waiting.waits[0].message, /Acme/);
  return [id, waiting.waits[0]];
}
const settled = (id) => until(id, (r) => ["succeeded", "failed"].includes(r.status));

// The OAuth URL must resolve to our stand-in before the browser follows it.
assert.equal((await writes()).requests.length, 0, "Restart the stand-in for each verification");
const signIn = await call("outlook_connect", { clientId: "synthetic-client" });
assert.equal(new URL(signIn.url).origin, new URL(outlook).origin);
const landing = await fetch(signIn.url);
assert.ok(landing.ok, await landing.text());
await call("outlook_connect_wait", { id: signIn.id });
await call("notion_connect", { token: "ntn_demo_token" });
fixture.id = (await call("workflow_create", { name: fixture.name })).id;

await save(fixture);
const publish = await call("routine_status", { workflowId: fixture.id });
assert.ok(publish.problems.some((problem) => /notion_create_page|Create Notion page/.test(problem)), JSON.stringify(publish.problems));
assert.match((await settled(await run())).nodes.notion.error, /Enable approved Notion writes/);
assert.equal((await writes()).requests.length, 0);

await call("notion_connect", { token: "ntn_demo_token", approvedWrites: true });
const resolved = await call("notion_resolve_write_target", {
  connection: "notion", input: "https://app.notion.com/p/5ce2251ec83148789df0885c5888197c", allowDatabase: true,
});
assert.equal(resolved.name, "Private digest archive");
const rejected = await proposal();
await answer(...rejected, "Reject");
assert.equal((await settled(rejected[0])).nodes.notion.outputs.out.status, "rejected");
assert.equal((await writes()).requests.length, 0);

const created = await proposal();
assert.match(created[1].message, /Private digest archive/);
await answer(...created, "Approve");
await answer(...created, "Approve", false);
assert.equal((await settled(created[0])).nodes.notion.outputs.out.status, "written");
const replay = await proposal();
await answer(...replay, "Approve");
assert.equal((await settled(replay[0])).nodes.notion.outputs.out.status, "written");
const changedContent = structuredClone(fixture);
changedContent.nodes.find((node) => node.id === "notion").config.content = "The digest was recomputed.";
await save(changedContent);
const recomputed = await proposal();
assert.match(recomputed[1].message, /digest was recomputed/);
await answer(...recomputed, "Approve");
assert.equal((await settled(recomputed[0])).nodes.notion.outputs.out.duplicate, true);
assert.equal((await writes()).created.length, 1);
assert.equal((await writes()).requests.length, 1);

const update = structuredClone(fixture);
const step = update.nodes.find((node) => node.id === "notion");
step.kind = "output.notion_update_page";
Object.assign(step.config, {
  target: "a1111111-0000-4000-8000-000000000005", change: "set status",
  property: "Status", value: "Planned",
});
await save(update);
const stale = await proposal();
await control("edit?n=5&prop=Status&value=Urgent");
await answer(...stale, "Approve");
assert.match((await settled(stale[0])).nodes.notion.error, /target changed/);
assert.equal((await writes()).requests.length, 1);

const edited = await proposal();
step.config.value = "Done";
await save(update);
await answer(...edited, "Approve");
assert.match((await settled(edited[0])).nodes.notion.error, /workflow changed/);
assert.equal((await writes()).requests.length, 1);

await control("write-permission?enabled=false");
const forbidden = await proposal();
await answer(...forbidden, "Approve");
assert.match((await settled(forbidden[0])).nodes.notion.error, /403/);
assert.equal((await writes()).requests.length, 2);
await control("write-permission?enabled=true");
const corrected = await proposal();
await answer(...corrected, "Approve");
assert.equal((await settled(corrected[0])).nodes.notion.outputs.out.status, "written");
assert.equal((await writes()).requests.at(-1).body.properties.Status.status.name, "Done");

step.config.change = "append content";
step.config.content = "Reviewed in the synthetic run.";
await save(update);
const appendix = await proposal();
assert.match(appendix[1].message, /Append literal text/);
await answer(...appendix, "Approve");
assert.equal((await settled(appendix[0])).nodes.notion.outputs.out.status, "written");
assert.match((await writes()).requests.at(-1).path, /\/blocks\/.*\/children$/);

const unknown = structuredClone(fixture);
const unknownStep = unknown.nodes.find((node) => node.id === "notion");
unknownStep.config.title = "Digest with lost response";
unknownStep.config.targetKind = "data_source";
unknownStep.config.target = "2f1e9c4a-0b7d-4c1e-9a55-3d2b8e6f7a10";
await save(unknown);
await control("drop-write-response");
const interrupted = await proposal();
await answer(...interrupted, "Approve");
assert.match((await settled(interrupted[0])).nodes.notion.error, /delivery is uncertain/);
const retry = await proposal();
await answer(...retry, "Approve");
assert.equal((await settled(retry[0])).nodes.notion.outputs.out.status, "written");
const final = await writes();
assert.equal(final.requests.length, 5);
assert.equal(final.created.length, 2);
assert.equal(final.created[1].parent.data_source_id, unknownStep.config.target);

const discovery = structuredClone(fixture);
const discoveryStep = discovery.nodes.find((node) => node.id === "notion");
const feedback = unknownStep.config.target;
const roadmap = "7c3d1b2a-4e5f-4a6b-8c7d-9e0f1a2b3c4d";
Object.assign(discoveryStep.config, { target: "", workspace: "", title: "Digest with a discovered destination" });
await save(discovery);
const suggested = await proposal();
assert.deepEqual(suggested[1].options, ["Approve", "Reject"]);
assert.match(suggested[1].message, /Customer Feedback/);
assert.equal((await writes()).requests.length, 5);
await answer(...suggested, "Approve");
assert.equal((await settled(suggested[0])).nodes.notion.outputs.out.status, "written");
assert.equal((await writes()).created.at(-1).parent.data_source_id.replaceAll("-", ""), feedback.replaceAll("-", ""));

await control(`share?id=${roadmap}`);
const choose = await proposal();
assert.match(choose[1].message, /Choose where to create the new page/);
const pickRoadmap = choose[1].options.find((option) => option.startsWith("Roadmap"));
assert.ok(pickRoadmap);
await answer(...choose, pickRoadmap);
const review = await until(choose[0], (record) => record.waits?.some((wait) => wait.options.includes("Approve")));
const selected = review.waits.find((wait) => wait.options.includes("Approve"));
assert.match(selected.message, /Roadmap/);
assert.equal((await writes()).requests.length, 6);
await answer(choose[0], selected, "Reject");
assert.equal((await settled(choose[0])).nodes.notion.outputs.out.status, "rejected");
assert.equal((await writes()).requests.length, 6);

await control(`unshare?id=${feedback}`);
await control(`unshare?id=${roadmap}`);
assert.match((await settled(await run())).nodes.notion.error, /Share a page or database/);
assert.equal((await writes()).requests.length, 6);
await control(`share?id=${feedback}`);
await save(fixture);

const graph = await (await fetch(`${outlook}/_standin/requests`)).json();
assert.ok(graph.some((request) => request.endsWith("/synthetic-inbox/messages")));
assert.ok(graph.filter((request) => request.includes("/v1.0/")).every((request) => request.startsWith("GET ")));
console.log("Passed: synthetic Outlook digest, read-only connection, rejection, double approval, replay, stale target, changed draft, 403 recovery, append, publication refusal, lost-response reconciliation, and discovery with zero, one or several destinations.");
