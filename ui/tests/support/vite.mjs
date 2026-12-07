import { after } from "node:test";
import { createServer } from "vite";

/** A Vite server that loads `ui/src` modules for a test file. It closes after
 * the file's tests, once modules imported in the background have loaded: the
 * simulated API starts some imports itself, and closing under them fails the
 * file with "transport was disconnected". */
export async function uiServer() {
  const server = await createServer({
    root: "ui",
    configFile: false,
    optimizeDeps: { noDiscovery: true, include: [] },
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
  });
  const ssr = server.environments.ssr;
  const fetchModule = ssr.fetchModule.bind(ssr);
  let pending = 0;
  let last = Date.now();
  ssr.fetchModule = async (...args) => {
    pending++;
    last = Date.now();
    try {
      return await fetchModule(...args);
    } finally {
      pending--;
      last = Date.now();
    }
  };
  after(async () => {
    // A module that has just loaded may import more, so wait for a quiet spell.
    while (pending > 0 || Date.now() - last < 200) await new Promise((r) => setTimeout(r, 25));
    await server.close();
  });
  return server;
}
