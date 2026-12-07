// Events (docs/MINI-APPS-PLAN.md, Phase 1b): the list the Events section
// and a mini app's Event settings share. Seats change as records arrive,
// so both refresh it when they open and after a submission.
import { create } from "zustand";
import { api } from "../lib/ipc";
import type { Event } from "../lib/types";
import { toast } from "./toast";

interface EventsState {
  list: Event[];
  loaded: boolean;
  refresh: () => Promise<void>;
}

export const useEvents = create<EventsState>()((set) => ({
  list: [],
  loaded: false,
  refresh: async () => {
    try {
      set({ list: await api.listEvents(), loaded: true });
    } catch (e) {
      set({ loaded: true });
      toast(`Couldn't load events: ${e}`);
    }
  },
}));
