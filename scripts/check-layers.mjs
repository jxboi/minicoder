// Fails if a workspace crate depends (as a normal or build dependency) on a
// workspace crate its layer doesn't allow. Dev-dependencies are exempt:
// tests may wire crates together. See docs/ARCHITECTURE-PLAN.md.
import { execFileSync } from "node:child_process";

const ALLOWED = {
  "flow-core": [],
  "flow-ai": [],
  "flow-nodes": ["flow-core", "flow-ai"],
  "flow-engine": ["flow-core", "flow-nodes"],
  "flow-store": ["flow-core"],
  "flow-copilot": ["flow-core", "flow-nodes", "flow-ai"],
  "flow-runtime": ["flow-core", "flow-nodes", "flow-engine"],
  "flow-trigger": ["flow-core", "flow-nodes", "flow-engine", "flow-runtime"],
  // The MCP client implements flow-nodes' McpServers for the app.
  "flow-mcp": ["flow-core", "flow-nodes"],
  // Plugin nodes on wasmtime: executors like the built-ins, reaching the
  // outside only through flow-nodes' connections and FsPolicy.
  "flow-plugins": ["flow-core", "flow-nodes"],
  // The composition root: builds the services every adapter runs on.
  "flow-app": [
    "flow-core",
    "flow-ai",
    "flow-nodes",
    "flow-engine",
    "flow-store",
    "flow-copilot",
    "flow-runtime",
    "flow-trigger",
    "flow-mcp",
    "flow-plugins",
  ],
  // The HTTP adapter: maps requests onto flow-app's services. It reaches
  // the service crates only for their types; it can't build services on
  // its own or reach the store directly.
  "flow-server": [
    "flow-core",
    "flow-ai",
    "flow-nodes",
    "flow-engine",
    "flow-copilot",
    "flow-runtime",
    "flow-trigger",
    "flow-app",
  ],
  // Adapters (the desktop app, the CLI) sit on top and may use everything.
  minicoder: null,
  "minicoder-cli": null,
};

const meta = JSON.parse(
  execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
    encoding: "utf8",
  }),
);
const members = new Set(meta.packages.map((p) => p.name));
const problems = [];
for (const pkg of meta.packages) {
  if (!(pkg.name in ALLOWED)) {
    problems.push(`${pkg.name}: not in the layer table in scripts/check-layers.mjs`);
    continue;
  }
  const allowed = ALLOWED[pkg.name];
  if (allowed === null) continue;
  for (const dep of pkg.dependencies) {
    if (dep.kind === "dev" || !members.has(dep.name)) continue;
    if (!allowed.includes(dep.name)) {
      problems.push(`${pkg.name} must not depend on ${dep.name}`);
    }
  }
}
if (problems.length) {
  console.error(`Crate layering violations:\n  ${problems.join("\n  ")}`);
  process.exit(1);
}
console.log(`Crate layering OK (${meta.packages.length} crates).`);
