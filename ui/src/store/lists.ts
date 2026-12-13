import { create } from "zustand";

/** The list the Lists page shows: set to open one from elsewhere, such as
 * a Chat card. */
export const useListSelection = create<{ id: string | null }>(() => ({ id: null }));
