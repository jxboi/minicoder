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
import { useCopilot } from "../store/copilot";
import { useApp } from "../store/app";
import { useEditor } from "../store/editor";
import { useGraph, type FlowEdge, type FlowNode } from "../store/graph";
import { runFromForm } from "../store/preview";
import { useRun } from "../store/run";
import { autoLayout } from "../canvas/arrange";
import { addFrame } from "../canvas/frames";
import { viewportCenter } from "../canvas/actions";
import { useWorkflows } from "../store/workflows";
import { modalOpen } from "./modal";

function isTyping(target: EventTarget | null) {
  const el = target as HTMLElement | null;
  return !!el && (el.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(el.tagName));
}

export function useShortcuts() {
  const rf = useReactFlow<FlowNode, FlowEdge>();

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const run0 = (fn: () => void) => {
        e.preventDefault();
        fn();
      };
      const mod = e.metaKey || e.ctrlKey;
      const key = e.key.toLowerCase();
      const editor = useEditor.getState();

      if (mod && key === ",") {
        e.preventDefault();
        const ai = useAi.getState();
        ai.setOpen(!ai.open);
        return;
      }
      if (useAi.getState().open) return;
      // A modal has the keyboard: Run, Stop and editing shortcuts would act
      // on the workflow hidden behind it. The modal handles its own keys.
      if (modalOpen()) return;

      if (useApp.getState().chat) {
        if (mod && key === "n") run0(() => void useWorkflows.getState().create());
        if (mod && key === "k") run0(() => editor.setPaletteOpen(!editor.paletteOpen));
        return;
      }
      if (mod && key === "j") {
        e.preventDefault();
        const c = useCopilot.getState();
        if (useApp.getState().mode !== "editor") useApp.getState().setMode("editor");
        if (c.open) c.close();
        else c.openComposer();
        return;
      }
      // A proposal under review: Enter accepts, Escape rejects.
      if (useCopilot.getState().review && !editor.paletteOpen) {
        if (key === "enter" && !mod) {
          e.preventDefault();
          useCopilot.getState().accept();
          return;
        }
        if (key === "escape") {
          e.preventDefault();
          useCopilot.getState().reject();
          return;
        }
        if (mod && key === "z") {
          // Undo while reviewing would edit the graph under the proposal.
          e.preventDefault();
          return;
        }
      }
      if (mod && key === "k") {
        e.preventDefault();
        editor.setPaletteOpen(!editor.paletteOpen);
        return;
      }
      // Run works from anywhere, including while editing a field.
      if (mod && key === "enter") {
        e.preventDefault();
        runFromForm();
        return;
      }
      if (mod && key === ".") {
        e.preventDefault();
        void useRun.getState().cancel();
        return;
      }
      if (mod && key === "n") {
        e.preventDefault();
        void useWorkflows.getState().create();
        return;
      }
      if (editor.paletteOpen || editor.quickAdd || isTyping(e.target)) return;
      if (useCopilot.getState().review) return;
      if (useCopilot.getState().open && key === "escape") return run0(() => useCopilot.getState().close());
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
        if (key === "g") return run(() => void addFrame(viewportCenter(rf)));
        return;
      }
      if (e.altKey) return;
      if (key === "backspace" || key === "delete") return run(deleteSelection);
      if (key === "/") return run(() => quickAdd(rf, pointer.flow));
      if (key === "l" && e.shiftKey) return run(() => autoLayout(rf));
      if (key === "f") return run(() => void rf.fitView({ duration: 180, padding: 0.2, maxZoom: 1 }));
      if (key === "escape") return run(() => graph.setSelection([]));
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [rf]);
}
