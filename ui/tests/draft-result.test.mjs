import assert from "node:assert/strict";
import test from "node:test";
import { executableDraft } from "../src/lib/draft-result.ts";

test("only changes to the runnable draft make a result stale", () => {
  const graph = {
    nodes: [
      { id: "start", kind: "trigger.manual", config: {}, position: { x: 0, y: 0 } },
      { id: "step", kind: "logic.code", config: { script: "input", timeout: 10 }, position: { x: 1, y: 1 } },
    ],
    edges: [{ id: "edge", source: "start", sourcePort: "out", target: "step", targetPort: "in" }],
    frames: [],
  };
  const moved = structuredClone(graph);
  moved.nodes[0].position.x += 100;
  moved.nodes[1].label = "Renamed node";
  moved.nodes[1].config = { timeout: 10, script: "input" };
  moved.frames.push({ title: "Group" });
  assert.equal(executableDraft(graph), executableDraft(moved));
  moved.nodes[1].config.script = "throw \"edited\";";
  assert.notEqual(executableDraft(graph), executableDraft(moved));
  moved.nodes[1].config.script = "input";
  moved.edges[0].sourcePort = "different";
  assert.notEqual(executableDraft(graph), executableDraft(moved));
});
