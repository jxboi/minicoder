import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

/**
 * Browser dev build only: `/hooks/*` requests go to the open page over the
 * HMR socket, where the stand-in trigger hub (ui/src/lib/simulate-triggers.ts)
 * runs the workflow and decides the reply, as the desktop app's local
 * webhook server would.
 */
function devWebhooks(): Plugin {
  return {
    name: "minicoder-dev-webhooks",
    apply: "serve",
    configureServer(server) {
      const waiting = new Map<string, (r: { status: number; body: unknown }) => void>();
      server.ws.on("mc:webhook-reply", (data: { id: string; status: number; body: unknown }) => {
        waiting.get(data.id)?.(data);
        waiting.delete(data.id);
      });
      server.middlewares.use("/hooks", (req, res) => {
        const chunks: Buffer[] = [];
        req.on("data", (c: Buffer) => chunks.push(c));
        req.on("end", () => {
          const url = new URL(req.url ?? "/", "http://localhost");
          const id = Math.random().toString(36).slice(2);
          const send = (status: number, body: unknown) => {
            res.statusCode = status;
            const text = typeof body === "string" ? body : JSON.stringify(body);
            res.setHeader("content-type", typeof body === "string" ? "text/plain; charset=utf-8" : "application/json");
            res.end(text);
          };
          const timer = setTimeout(() => {
            waiting.delete(id);
            send(503, { ok: false, error: "Open the dev build in a browser to receive webhooks" });
          }, 3000);
          waiting.set(id, (r) => {
            clearTimeout(timer);
            send(r.status, r.body);
          });
          server.ws.send("mc:webhook", {
            id,
            method: req.method ?? "POST",
            path: `/hooks${url.pathname}`,
            headers: Object.fromEntries(Object.entries(req.headers).map(([k, v]) => [k, String(v)])),
            query: Object.fromEntries(url.searchParams),
            body: Buffer.concat(chunks).toString("utf8"),
          });
        });
      });
    },
  };
}

/**
 * With `MINICODER_SERVER` set (a running `minicoder-cli serve --http`, e.g.
 * `http://127.0.0.1:4317`), the dev UI talks to it: `/api` is proxied
 * there, adding `MINICODER_SERVER_TOKEN` as a bearer token if set, and the
 * in-browser simulators stay off. `pnpm dev:ui` starts both; without it
 * (`pnpm dev:ui:sim`) the UI runs on the simulators.
 */
const server = process.env.MINICODER_SERVER?.replace(/\/+$/, "");
const token = process.env.MINICODER_SERVER_TOKEN;

export default defineConfig({
  root: "ui",
  plugins: [react(), tailwindcss(), ...(server ? [] : [devWebhooks()])],
  clearScreen: false,
  define: server ? { "import.meta.env.VITE_MINICODER_SERVER": JSON.stringify("/api") } : {},
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/target/**", "**/crates/**"] },
    proxy: server
      ? {
          "/api": {
            target: server,
            changeOrigin: true,
            headers: token ? { Authorization: `Bearer ${token}` } : {},
          },
        }
      : undefined,
  },
  build: {
    outDir: "../dist",
    emptyOutDir: true,
    // WKWebView on macOS 13+.
    target: "safari16",
  },
});
