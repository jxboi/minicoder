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
  ]).then(([graph, workflows, editor, commands]) =>
    Object.assign(window, { mc: { ...graph, ...workflows, ...editor, ...commands } }),
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
