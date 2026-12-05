#!/usr/bin/env node
// `pnpm dev:ui`: the UI in a browser on the real Rust backend. Starts
// `minicoder-cli serve --http` (flow-server) and then Vite with
// MINICODER_SERVER pointing at it, so `/api` is proxied there. See
// docs/PHASE-7-SERVER.md.
//
//   pnpm dev:ui                            # data in .dev-data/, examples seeded
//   pnpm dev:ui -- --memory                # an empty in-memory database (screenshots)
//   pnpm dev:ui -- --data-dir ~/Minicoder  # another data folder, e.g. the app's
//   pnpm dev:ui -- --port 4400 --no-seed
//   pnpm dev:ui -- --keychain              # model keys and connection values from the keychain
//
// The OS keychain is off by default (`--no-keychain`): a rebuilt
// `minicoder-cli` would ask macOS for keychain access again after every
// change. Model keys come from the environment (`OPENAI_API_KEY`, …) and
// connection values last for the session. `--keychain` turns it back on.
//
// The workflows in docs/examples/cli are added on start unless one with the
// same id or name is already saved (so your edits are kept); --no-seed skips
// that. Other arguments go to `minicoder-cli` (before `serve`). With
// MINICODER_SERVER already set, only Vite starts, against that server.
//
// AI nodes and the copilot use real providers here, so they need keys. For
// screenshots of them with no keys or network, use `pnpm dev:ui:sim`: the
// in-browser simulators.
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const argv = process.argv.slice(2).filter((a) => a !== "--");
let port = 4317;
let seed = true;
let keychain = false;
const cli = [];
for (let i = 0; i < argv.length; i++) {
  if (argv[i] === "--port") port = Number(argv[++i]);
  else if (argv[i] === "--no-seed") seed = false;
  else if (argv[i] === "--keychain") keychain = true;
  else cli.push(argv[i]);
}
const memory = cli.includes("--memory");
const chosen = memory || cli.some((a) => a === "--data-dir" || a.startsWith("--data-dir="));
if (!chosen && !process.env.MINICODER_DATA_DIR) cli.push("--data-dir", join(root, ".dev-data"));
// --memory never uses the keychain.
if (!keychain && !memory && !cli.includes("--no-keychain")) cli.push("--no-keychain");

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
  const serve = ["serve", "--http", String(port)];
  if (seed) serve.push("--seed", join(root, "docs/examples/cli"));
  const backend = spawn("cargo", ["run", "-q", "-p", "minicoder-cli", "--", ...cli, ...serve], {
    stdio: "inherit",
    cwd: root,
  });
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
  cwd: root,
  env: { ...process.env, MINICODER_SERVER: server },
});
children.push(vite);
vite.on("exit", (code) => stop(code ?? 0));
