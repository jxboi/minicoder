#!/usr/bin/env node
// The dev UI on a real backend: starts `minicoder-cli serve --http` and
// then Vite with MINICODER_SERVER pointing at it, so `/api` is proxied
// there and the in-browser simulators stay off. See docs/PHASE-7-SERVER.md.
//
//   pnpm dev:ui:server                     # the desktop app's data folder
//   pnpm dev:ui:server -- --memory         # an empty in-memory database
//   pnpm dev:ui:server -- --data-dir /tmp/mc --port 4400
//
// Other arguments go to `minicoder-cli` (before `serve`). With
// MINICODER_SERVER already set, only Vite starts, against that server.
import { spawn } from "node:child_process";

const argv = process.argv.slice(2).filter((a) => a !== "--");
let port = 4317;
const cli = [];
for (let i = 0; i < argv.length; i++) {
  if (argv[i] === "--port") port = Number(argv[++i]);
  else cli.push(argv[i]);
}

const children = [];
const stop = (code = 0) => {
  children.forEach((c) => c.kill("SIGINT"));
  process.exit(code);
};
process.on("SIGINT", () => stop());
process.on("SIGTERM", () => stop());

let server = process.env.MINICODER_SERVER;
if (!server) {
  server = `http://127.0.0.1:${port}`;
  const backend = spawn(
    "cargo",
    ["run", "-q", "-p", "minicoder-cli", "--", ...cli, "serve", "--http", String(port)],
    { stdio: "inherit" },
  );
  children.push(backend);
  backend.on("exit", (code) => {
    console.error(`minicoder-cli stopped (${code ?? "signal"})`);
    stop(code ?? 1);
  });
  // Wait for it to answer (the first build can take a while).
  for (let waited = 0; ; waited += 500) {
    try {
      if ((await fetch(`${server}/api/health`)).ok) break;
    } catch {
      // not up yet
    }
    if (waited > 15 * 60_000) {
      console.error(`the server at ${server} never answered`);
      stop(1);
    }
    await new Promise((r) => setTimeout(r, 500));
  }
}

const vite = spawn("pnpm", ["exec", "vite"], {
  stdio: "inherit",
  env: { ...process.env, MINICODER_SERVER: server },
});
children.push(vite);
vite.on("exit", (code) => stop(code ?? 0));
