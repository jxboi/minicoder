import { useEffect } from "react";
import { useReactFlow } from "@xyflow/react";
import { pointer } from "../canvas/Canvas";
import { quickAdd } from "../canvas/actions";
import {
  copySelection,
  cutSelection,
  deleteSelection,
  duplicateSelection,
  paste,
  selectAll,
} from "../canvas/commands";
import { useAi } from "../store/ai";
import { useApp } from "../store/app";
import { useEditor } from "../store/editor";
import { useGraph, type FlowEdge, type FlowNode } from "../store/graph";
import { isActive, useRun } from "../store/run";
import { useWorkflows } from "../store/workflows";

function isTyping(target: EventTarget | null) {
  const el = target as HTMLElement | null;
  return !!el && (el.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(el.tagName));
}

export function useShortcuts() {
  const rf = useReactFlow<FlowNode, FlowEdge>();

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      const key = e.key.toLowerCase();
      const editor = useEditor.getState();

      if (mod && key === "k") {
        e.preventDefault();
        editor.setPaletteOpen(!editor.paletteOpen);
        return;
      }
      // Run works from anywhere, including while editing a field.
      if (mod && key === "enter") {
        e.preventDefault();
        const run = useRun.getState();
        void (isActive(run.status) ? run.cancel() : run.start());
        return;
      }
      if (mod && key === ".") {
        e.preventDefault();
        void useRun.getState().cancel();
        return;
      }
      if (mod && key === ",") {
        e.preventDefault();
        const ai = useAi.getState();
        ai.setOpen(!ai.open);
        return;
      }
      if (mod && key === "n") {
        e.preventDefault();
        void useWorkflows.getState().create();
        return;
      }
      if (editor.paletteOpen || editor.quickAdd || useAi.getState().open || isTyping(e.target)) return;
      if (useApp.getState().mode !== "editor") return;

      const graph = useGraph.getState();
      const run = (fn: () => void) => {
        e.preventDefault();
        fn();
      };

      if (mod) {
        if (key === "z" && e.shiftKey) return run(graph.redo);
        if (key === "z" || key === "y") return run(key === "y" ? graph.redo : graph.undo);
        if (key === "c") return run(() => copySelection());
        if (key === "x") return run(cutSelection);
        if (key === "v") return run(() => paste(pointer.flow ?? undefined));
        if (key === "d") return run(duplicateSelection);
        if (key === "a") return run(selectAll);
        return;
      }
      if (e.altKey) return;
      if (key === "backspace" || key === "delete") return run(deleteSelection);
      if (key === "/") return run(() => quickAdd(rf, pointer.flow));
      if (key === "f") return run(() => void rf.fitView({ duration: 180, padding: 0.2, maxZoom: 1 }));
      if (key === "escape") return run(() => graph.setSelection([]));
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [rf]);
}
