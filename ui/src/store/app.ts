import { create } from "zustand";
import { persist } from "zustand/middleware";

export type Mode = "editor" | "preview";
export type ThemePref = "light" | "dark" | "system";

interface AppState {
  mode: Mode;
  setMode: (mode: Mode) => void;
  theme: ThemePref;
  setTheme: (theme: ThemePref) => void;
}

export const useApp = create<AppState>()(
  persist(
    (set) => ({
      mode: "editor",
      setMode: (mode) => set({ mode }),
      theme: "system",
      setTheme: (theme) => set({ theme }),
    }),
    { name: "minicoder.app", partialize: (s) => ({ theme: s.theme }) },
  ),
);
