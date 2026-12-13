import { create } from "zustand";
import { persist } from "zustand/middleware";

export type Mode = "editor" | "preview";
export type ThemePref = "light" | "dark" | "system";

interface AppState {
  chat: boolean;
  showChat: () => void;
  mode: Mode;
  setMode: (mode: Mode) => void;
  /** Inbox fills the main area in place of the open workflow. */
  inbox: boolean;
  setInbox: (inbox: boolean) => void;
  /** Mini apps fill the main area in place of the open workflow. */
  miniApps: boolean;
  setMiniApps: (miniApps: boolean) => void;
  /** Events fill the main area in place of the open workflow. */
  events: boolean;
  setEvents: (events: boolean) => void;
  theme: ThemePref;
  setTheme: (theme: ThemePref) => void;
}

export const useApp = create<AppState>()(
  persist(
    (set) => ({
      chat: true,
      showChat: () => set({ chat: true, inbox: false, miniApps: false, events: false }),
      mode: "editor",
      setMode: (mode) => set({ mode }),
      inbox: false,
      setInbox: (inbox) => set({ chat: false, inbox, miniApps: false, events: false }),
      miniApps: false,
      setMiniApps: (miniApps) => set({ chat: false, miniApps, inbox: false, events: false }),
      events: false,
      setEvents: (events) => set({ chat: false, events, inbox: false, miniApps: false }),
      theme: "system",
      setTheme: (theme) => set({ theme }),
    }),
    { name: "minicoder.app", partialize: (s) => ({ theme: s.theme }) },
  ),
);
