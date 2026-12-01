import { create } from "zustand";

interface Toast {
  id: number;
  message: string;
}

export const useToasts = create<{ toasts: Toast[] }>()(() => ({ toasts: [] }));

let next = 1;
export function toast(message: string, ms = 4000) {
  const id = next++;
  useToasts.setState((s) => ({ toasts: [...s.toasts, { id, message }] }));
  setTimeout(() => useToasts.setState((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), ms);
}
