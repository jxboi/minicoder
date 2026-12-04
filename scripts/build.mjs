// `pnpm build`: the desktop app with `minicoder-cli` inside it.
//
// Published routines run in `minicoder-cli serve --published`, started by a
// launchd agent, so the bundle ships the CLI as a Tauri sidecar
// (`bundle.externalBin`, which lands in `Minicoder.app/Contents/MacOS/`).
// Tauri wants the file at `src-tauri/binaries/minicoder-cli-<target triple>`
// whenever that setting is on, for plain `cargo build` too, so it lives in
// `src-tauri/tauri.bundle.conf.json` and only this script passes it.
//
// Arguments go to `tauri build`; `--debug` and `--target <triple>` also
// choose how the CLI is built.
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, chmodSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2).filter((a) => a !== "--");
const debug = args.includes("--debug");
const t = args.indexOf("--target");
const target = t >= 0 ? args[t + 1] : undefined;
const triple =
  target ?? /^host: (.+)$/m.exec(execFileSync("rustc", ["-vV"], { encoding: "utf8" }))[1];

const run = (cmd, argv) => {
  const r = spawnSync(cmd, argv, { cwd: root, stdio: "inherit" });
  if (r.status !== 0) process.exit(r.status ?? 1);
};

run("cargo", [
  "build",
  "-p",
  "minicoder-cli",
  ...(debug ? [] : ["--release"]),
  ...(target ? ["--target", target] : []),
]);
const exe = process.platform === "win32" ? ".exe" : "";
// Cargo's own answer covers CARGO_TARGET_DIR and `build.target-dir` in any
// .cargo/config.toml above the checkout (the shared build folder).
const targetDir = JSON.parse(
  execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], { cwd: root, encoding: "utf8" }),
).target_directory;
const built = join(targetDir, ...(target ? [target] : []), debug ? "debug" : "release", `minicoder-cli${exe}`);
const sidecar = join(root, "src-tauri", "binaries", `minicoder-cli-${triple}${exe}`);
mkdirSync(dirname(sidecar), { recursive: true });
copyFileSync(built, sidecar);
chmodSync(sidecar, 0o755);
console.log(`Sidecar: ${sidecar}`);

run("pnpm", ["exec", "tauri", "build", "--config", "src-tauri/tauri.bundle.conf.json", ...args]);
