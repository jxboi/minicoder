import { create } from "zustand";
import { persist } from "zustand/middleware";

export type Mode = "editor" | "preview";
export type ThemePref = "light" | "dark" | "system";

interface AppState {
  mode: Mode;
  setMode: (mode: Mode) => void;
  /** Inbox fills the main area in place of the open workflow. */
  inbox: boolean;
  setInbox: (inbox: boolean) => void;
  theme: ThemePref;
  setTheme: (theme: ThemePref) => void;
}

export const useApp = create<AppState>()(
  persist(
    (set) => ({
      mode: "editor",
      setMode: (mode) => set({ mode }),
      inbox: false,
      setInbox: (inbox) => set({ inbox }),
      theme: "system",
      setTheme: (theme) => set({ theme }),
    }),
    { name: "minicoder.app", partialize: (s) => ({ theme: s.theme }) },
  ),
);
