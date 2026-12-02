import { fileURLToPath } from "node:url";
import tauri from "@tauri-apps/cli";

const args = ["dev"];

if (process.platform === "darwin") {
  const runner = fileURLToPath(new URL("./macos-dev-runner.sh", import.meta.url));
  const target = JSON.stringify('cfg(target_os = "macos")');
  const command = JSON.stringify(["/bin/sh", runner]);
  const cargoConfig = `target.${target}.runner = ${command}`;
  args.push("--config", JSON.stringify({
    build: { runner: { cmd: "cargo", args: ["--config", cargoConfig] } },
  }));
}

try {
  await tauri.run([...args, ...process.argv.slice(2)], "pnpm exec tauri");
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
