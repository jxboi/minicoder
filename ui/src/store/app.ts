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
  /** People fill the main area in place of the open workflow. */
  people: boolean;
  setPeople: (people: boolean) => void;
  /** Lists fill the main area in place of the open workflow. */
  lists: boolean;
  setLists: (lists: boolean) => void;
  theme: ThemePref;
  setTheme: (theme: ThemePref) => void;
}

export const useApp = create<AppState>()(
  persist(
    (set) => ({
      chat: true,
      showChat: () => set({ chat: true, inbox: false, miniApps: false, events: false, people: false, lists: false }),
      mode: "editor",
      setMode: (mode) => set({ mode }),
      inbox: false,
      setInbox: (inbox) => set({ chat: false, inbox, miniApps: false, events: false, people: false, lists: false }),
      miniApps: false,
      setMiniApps: (miniApps) => set({ chat: false, miniApps, inbox: false, events: false, people: false, lists: false }),
      events: false,
      setEvents: (events) => set({ chat: false, events, inbox: false, miniApps: false, people: false, lists: false }),
      people: false,
      setPeople: (people) => set({ chat: false, people, inbox: false, miniApps: false, events: false, lists: false }),
      lists: false,
      setLists: (lists) => set({ chat: false, lists, inbox: false, miniApps: false, events: false, people: false }),
      theme: "system",
      setTheme: (theme) => set({ theme }),
    }),
    { name: "minicoder.app", partialize: (s) => ({ theme: s.theme }) },
  ),
);
