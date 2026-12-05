import { spawnSync } from "node:child_process";

const args = process.argv.slice(2).filter((arg) => arg !== "--");
if (args.length > 1 || args.some((arg) => arg !== "--record")) {
  console.error("Usage: pnpm live:check [--record]");
  process.exit(2);
}

const run = spawnSync(
  "cargo",
  ["test", "-p", "flow-app", "--test", "live_models", "--", "--ignored", "--test-threads=1", "--nocapture"],
  {
    stdio: "inherit",
    env: { ...process.env, LIVE_RECORD: args.includes("--record") ? "1" : "0" },
  },
);
if (run.error) console.error(run.error.message);
process.exitCode = run.status ?? 1;
