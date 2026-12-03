#!/usr/bin/env node
// Canvas benchmark against the browser dev build, in headless Chrome over
// the DevTools protocol (no dependencies). Builds a 500-node workflow, then
// measures frame times while panning, zooming and dragging a node, and how
// long a dropped node takes to appear, against docs/PLAN.md §7:
//   pan / zoom / drag with 500 nodes: 60 fps · node drop → rendered: < 16 ms
//
//   pnpm dev:ui -- --memory          # in another terminal (or dev:ui:sim)
//   pnpm bench:ui [-- --url http://localhost:1420 --nodes 500 --out bench.json]
//
// Headless Chrome isn't the app's WKWebView, and a laptop on battery is
// slower than one on power: treat the numbers as a regression check.
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []),
);
const URL_ = args.url ?? "http://localhost:1420";
const NODES = Number(args.nodes ?? 500);
const PORT = Number(args.port ?? 9355);
const CHROME =
  process.env.CHROME ??
  (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "google-chrome");
const W = 1440;
const H = 900;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// --- a tiny CDP client ----------------------------------------------------
const profile = mkdtempSync(join(tmpdir(), "mc-bench-"));
const chrome = spawn(
  CHROME,
  [
    "--headless=new",
    `--remote-debugging-port=${PORT}`,
    `--user-data-dir=${profile}`,
    `--window-size=${W},${H}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "about:blank",
  ],
  { stdio: "ignore" },
);
const cleanup = () => {
  chrome.kill();
  try {
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  } catch {
    // Chrome may still be writing it; the OS cleans temp dirs.
  }
};
process.on("exit", cleanup);

let target;
for (let i = 0; i < 100 && !target; i++) {
  try {
    target = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find((t) => t.type === "page");
  } catch {}
  if (!target) await sleep(100);
}
if (!target) throw new Error(`Chrome didn't start (${CHROME})`);
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let seq = 0;
const pending = new Map();
ws.onmessage = (m) => {
  const msg = JSON.parse(m.data);
  const p = pending.get(msg.id);
  if (!p) return;
  pending.delete(msg.id);
  msg.error ? p.reject(new Error(msg.error.message)) : p.resolve(msg.result);
};
const send = (method, params = {}) =>
  new Promise((resolve, reject) => {
    const id = ++seq;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
const evaluate = async (expression) => {
  const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? "evaluate failed");
  return r.result.value;
};
const mouse = (type, x, y, extra = {}) => send("Input.dispatchMouseEvent", { type, x, y, ...extra });

await send("Page.enable");
await send("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 2, mobile: false });
await send("Page.navigate", { url: URL_ });
for (let i = 0; i < 100; i++) {
  if (await evaluate("!!(window.mc && document.querySelector('.react-flow'))").catch(() => false)) break;
  await sleep(100);
}

// --- set up: a fresh workflow with NODES nodes on a grid --------------------
await evaluate(`(async () => {
  const mc = window.mc;
  await mc.useWorkflows.getState().create("Bench · ${NODES} nodes");
  const kinds = mc.useCatalog.getState().list.filter((d) => d.inputs.length && d.outputs.length);
  const diff = mc.emptyDiff();
  let prev = null;
  for (let i = 0; i < ${NODES}; i++) {
    const col = i % 25, kind = kinds[(i * 7 + Math.floor(i / 25) * 5) % kinds.length];
    const n = mc.makeNode(kind.kind, { x: col * 320, y: Math.floor(i / 25) * 200 });
    diff.nodes[n.id] = [null, n];
    if (prev && col > 0) {
      const out = mc.describe(prev.data.kind).outputs[0];
      const inp = mc.compatiblePort(kind, "target", out.type);
      if (inp) diff.edges["e" + i] = [null, { id: "e" + i, source: prev.id, sourceHandle: out.id, target: n.id, targetHandle: inp.id }];
    }
    prev = n;
  }
  mc.useGraph.getState().exec("Bench", diff);
})()`);
await sleep(1500);

const canvas = await evaluate(`(() => { const r = document.querySelector(".react-flow").getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
const cx = canvas.x + canvas.w / 2;
const cy = canvas.y + canvas.h / 2;

/** Frame intervals (ms) while `act` runs. */
async function frames(act) {
  await evaluate(`(() => { window.__ft = []; let last = performance.now(); window.__ftOn = true;
    const tick = (t) => { window.__ft.push(t - last); last = t; if (window.__ftOn) requestAnimationFrame(tick); };
    requestAnimationFrame(tick); return 1; })()`);
  await act();
  return evaluate(`(() => { window.__ftOn = false; return window.__ft.slice(2); })()`);
}

function stats(name, ft) {
  const sorted = [...ft].sort((a, b) => a - b);
  const pct = (p) => sorted[Math.min(sorted.length - 1, Math.floor((sorted.length - 1) * p))];
  const mean = ft.reduce((a, b) => a + b, 0) / ft.length;
  return {
    name,
    frames: ft.length,
    fps: Math.round(1000 / mean),
    p50: +pct(0.5).toFixed(1),
    p95: +pct(0.95).toFixed(1),
    worst: +sorted.at(-1).toFixed(1),
    over16: `${((ft.filter((f) => f > 17.5).length / ft.length) * 100).toFixed(1)}%`,
  };
}

const fitAll = () => evaluate(`document.querySelector('button[title="Fit view (F)"]').click(), 1`).then(() => sleep(1000));
/** Zoom with ctrl+wheel (a pinch) until the level is about `z`. */
async function zoomTo(z) {
  for (let i = 0; i < 40; i++) {
    const cur = await evaluate(`(() => { const m = document.querySelector(".react-flow__viewport").style.transform.match(/scale\\(([\\d.]+)\\)/); return m ? +m[1] : 1; })()`);
    if (Math.abs(cur - z) < 0.05) break;
    await mouse("mouseWheel", cx, cy, { deltaX: 0, deltaY: cur > z ? 60 : -60, modifiers: 2 });
    await sleep(16);
  }
  await sleep(300);
}

const pan = () =>
  frames(async () => {
    for (let i = 0; i < 150; i++) {
      await mouse("mouseWheel", cx, cy, { deltaX: Math.sin(i / 12) * 40, deltaY: Math.cos(i / 12) * 40 });
      await sleep(8);
    }
  });
const zoom = () =>
  frames(async () => {
    for (let i = 0; i < 150; i++) {
      await mouse("mouseWheel", cx, cy, { deltaX: 0, deltaY: i % 50 < 25 ? -18 : 18, modifiers: 2 });
      await sleep(8);
    }
  });
async function drag() {
  const h = await evaluate(`(() => {
    // The node nearest the middle of the canvas.
    const d = (r) => Math.hypot(r.x + r.width / 2 - ${cx}, r.y + r.height / 2 - ${cy});
    const r = [...document.querySelectorAll(".react-flow__node-flow")].map((e) => e.getBoundingClientRect()).sort((a, b) => d(a) - d(b))[0];
    return { x: r.x + r.width / 2, y: r.y + 12 };
  })()`);
  return frames(async () => {
    await mouse("mouseMoved", h.x, h.y);
    await mouse("mousePressed", h.x, h.y, { button: "left", buttons: 1, clickCount: 1 });
    for (let i = 1; i <= 120; i++) {
      await mouse("mouseMoved", h.x + Math.sin(i / 10) * 160, h.y + (i % 60) * 2, { button: "left", buttons: 1 });
      await sleep(8);
    }
    await mouse("mouseReleased", h.x, h.y, { button: "left", buttons: 0, clickCount: 1 });
  });
}

/** Store update → node in the DOM → the frame that paints it. */
async function drop(n = 30) {
  return evaluate(`(async () => {
    const mc = window.mc, out = [];
    const kind = mc.useCatalog.getState().list.find((d) => d.kind === "data.transform").kind;
    const center = (() => { const r = document.querySelector(".react-flow").getBoundingClientRect();
      const t = document.querySelector(".react-flow__viewport").style.transform.match(/translate\\(([-\\d.]+)px, ([-\\d.]+)px\\) scale\\(([\\d.]+)\\)/);
      return { x: (r.width / 2 - +t[1]) / +t[3], y: (r.height / 2 - +t[2]) / +t[3] }; })();
    for (let i = 0; i < ${n}; i++) {
      await new Promise((r) => setTimeout(r, 40));
      const t0 = performance.now();
      const id = mc.addNode(kind, { x: center.x + (i % 6) * 30, y: center.y + Math.floor(i / 6) * 30 });
      await new Promise((resolve) => {
        // Checked in each frame callback, just before that frame paints: the
        // first frame where it's in the DOM and not hidden (React Flow
        // hides nodes it hasn't sized) is the one that shows it.
        const shown = () => { const el = document.querySelector('.react-flow__node[data-id="' + id + '"]'); return el && getComputedStyle(el).visibility !== "hidden"; };
        const check = () => shown() ? resolve() : requestAnimationFrame(check);
        requestAnimationFrame(check);
      });
      out.push(performance.now() - t0);
      mc.useGraph.getState().undo();
    }
    return out;
  })()`);
}

const results = [];
await fitAll();
await pan(); // warm-up: first raster after the fit animation

const zoomFit = await evaluate(`+document.querySelector(".react-flow__viewport").style.transform.match(/scale\\(([\\d.]+)\\)/)[1]`);
results.push(stats(`pan · all ${NODES} visible (zoom ${zoomFit.toFixed(2)})`, await pan()));
results.push(stats(`zoom · all visible`, await zoom()));
await fitAll();
results.push(stats(`drag node · all visible`, await drag()));
await fitAll();
await zoomTo(1);
results.push(stats(`drag node · zoom 1.0`, await drag()));
results.push(stats(`pan · zoom 1.0`, await pan()));
const drops = (await drop()).sort((a, b) => a - b);
const dropStats = {
  name: "node drop → rendered (ms)",
  median: +drops[Math.floor(drops.length / 2)].toFixed(1),
  p95: +drops[Math.floor(drops.length * 0.95)].toFixed(1),
  worst: +drops.at(-1).toFixed(1),
};

console.log(`\nCanvas benchmark · ${NODES} nodes · ${URL_} · headless Chrome ${W}×${H} @2x\n`);
console.table(results);
console.table([dropStats]);
const smooth = results.every((r) => r.fps >= 55 && r.p95 <= 20);
console.log(`60 fps budget (mean ≥ 55 fps, p95 ≤ 20 ms): ${smooth ? "met" : "MISSED"}`);
console.log(`Node drop < 16 ms (median): ${dropStats.median < 16 ? "met" : "MISSED"}`);
if (args.out) writeFileSync(args.out, JSON.stringify({ nodes: NODES, url: URL_, frames: results, drop: dropStats }, null, 2));
ws.close();
process.exit(0);
