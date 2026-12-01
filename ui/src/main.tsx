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
  ]).then(([graph, workflows, editor, commands, run, ai]) =>
    Object.assign(window, { mc: { ...graph, ...workflows, ...editor, ...commands, ...run, ...ai } }),
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
