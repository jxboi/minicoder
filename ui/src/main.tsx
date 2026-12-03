import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./styles.css";

if (import.meta.env.DEV) {
  // Handy in devtools and for scripted UI checks.
  void Promise.all([
    import("./store/graph"),
    import("./store/workflows"),
    import("./store/editor"),
    import("./canvas/commands"),
    import("./store/run"),
    import("./store/ai"),
    import("./store/preview"),
    import("./store/app"),
    import("./store/copilot"),
    import("./store/triggers"),
    import("./canvas/frames"),
    import("./canvas/arrange"),
    import("./store/catalog"),
    import("./store/bundles"),
  ]).then(([graph, workflows, editor, commands, run, ai, preview, app, copilot, triggers, frames, arrange, catalog, bundles]) =>
    Object.assign(window, {
      mc: {
        ...graph, ...workflows, ...editor, ...commands, ...run, ...ai, ...preview, ...app, ...copilot,
        ...triggers, ...frames, ...arrange, ...catalog, ...bundles,
      },
    }),
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
