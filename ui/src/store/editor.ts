// Transient editor UI state: never saved, never in undo history.
import type { XYPosition } from "@xyflow/react";
import { create } from "zustand";
import type { HandleSide } from "../canvas/commands";

export interface Guide {
  /** Vertical guides have a fixed x; horizontal ones a fixed y. */
  axis: "x" | "y";
  at: number;
  from: number;
  to: number;
}

export interface QuickAddState {
  /** Where the menu opens, relative to the canvas element. */
  anchor: XYPosition;
  /** Where the node goes, in flow coordinates. */
  at: XYPosition;
  from?: { nodeId: string; portId: string; side: HandleSide };
}

interface EditorState {
  guides: Guide[];
  setGuides: (g: Guide[]) => void;
  quickAdd: QuickAddState | null;
  setQuickAdd: (q: QuickAddState | null) => void;
  paletteOpen: boolean;
  setPaletteOpen: (open: boolean) => void;
  showFps: boolean;
  toggleFps: () => void;
  /** The topbar's workflow name is being edited. */
  renaming: boolean;
  /** A step the canvas should select and center once it's shown (#256). */
  focusRequest: { id: string; n: number } | null;
  focusNode: (id: string) => void;
}

export const useEditor = create<EditorState>()((set) => ({
  guides: [],
  setGuides: (guides) => set((s) => (s.guides.length === 0 && guides.length === 0 ? s : { guides })),
  quickAdd: null,
  setQuickAdd: (quickAdd) => set({ quickAdd }),
  paletteOpen: false,
  setPaletteOpen: (paletteOpen) => set({ paletteOpen }),
  showFps: false,
  toggleFps: () => set((s) => ({ showFps: !s.showFps })),
  renaming: false,
  focusRequest: null,
  focusNode: (id) => set((s) => ({ focusRequest: { id, n: (s.focusRequest?.n ?? 0) + 1 } })),
}));
