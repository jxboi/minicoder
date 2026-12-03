# Benchmarks

Measured on 2026-12-01 on an Apple Silicon MacBook (toolchain 1.100.1).
CI only checks that the benches compile (`cargo bench -p flow-engine -p flow-store --no-run`).
Run them locally to compare.

## Canvas (`pnpm bench:ui`)

`scripts/bench-ui.mjs` drives headless Chrome over the DevTools protocol against `pnpm dev:ui`.
It builds a 500-node, 480-edge workflow and records `requestAnimationFrame` intervals while it pans and zooms (wheel and pinch events) and drags a node with the mouse.
It also times how long a newly added node takes to appear.
The window is 1440×900 at 2×.

```
pnpm dev:ui -- --memory           # terminal 1 (or dev:ui:sim)
pnpm bench:ui -- --url http://localhost:1420 --out bench.json
```

| Interaction, 500 nodes | fps | p50 ms | p95 ms | worst ms | frames > 16.7 ms |
|---|---|---|---|---|---|
| Pan, all visible (zoom 0.10) | 60 | 16.7 | 16.8 | 33.3 | 0.6% |
| Zoom (pinch), all visible | 59 | 16.7 | 16.8 | 33.4 | 1.5% |
| Drag a node, all visible | 60 | 16.7 | 16.7 | 16.8 | 0% |
| Drag a node, zoom 1.0 | 60 | 16.7 | 16.7 | 16.8 | 0% |
| Pan, zoom 1.0 | 60 | 16.7 | 16.8 | 16.8 | 0% |

**Node drop to rendered:** 12.1 ms median, 18.6 ms p95. The PLAN §7 budget is under 16 ms.
This measures from the store update to the first frame in which the node is in the DOM and not hidden.

Both §7 canvas budgets are met: 60 fps with 500 nodes, and a dropped node painted in the next frame.
These numbers come from the React dev build. A production build does less work per frame.

Two misses were found and fixed in M6:

- **Dragging with all 500 nodes on screen ran at about 52 fps.** The cost was painting 500 detailed cards: text, shadows and handles.
  Below 35% zoom, cards now render as plain tinted boxes. They keep the same size, so React Flow doesn't re-measure anything.
  With this level-of-detail mode, dragging runs at 60 fps.
- **Node drop took two frames.** React Flow hides a node until it has measured it.
  New nodes now carry a size estimate (`initialWidth` and `initialHeight`), so they paint in their first frame.

## Engine (`cargo bench -p flow-engine`)

The benches run Transform nodes with a trivial template, so they measure scheduling and event overhead.
Medians:

| Graph | Plan (validate) | Whole run |
|---|---|---|
| Chain of 200 | 0.48 ms | 81.5 ms |
| Fan-out to 500 parallel nodes | 1.45 ms | 5.6 ms |
| Grid of 20×25, criss-crossed | 1.84 ms | 331 ms |

Fan-out is cheap. Long sequential chains cost about 0.4 ms per step, because every node start copies all earlier results into its template scope (`nodes.<id>.output`).
That is quadratic in chain length. It doesn't matter at real workflow sizes (tens of nodes, where AI and HTTP calls take seconds).
It is the place to start if large graphs ever matter: share results behind `Arc`s, or build the scope lazily.

## Store (`cargo bench -p flow-store`)

SQLite on disk, WAL. Medians:

| Operation | Median |
|---|---|
| Save a 500-node workflow | 0.32 ms |
| Load a 500-node workflow | 0.64 ms |
| List 50 workflows | 0.05 ms |
| Save a run with a 500-node trace | 1.8 ms |
| List 100 runs | 0.14 ms |
