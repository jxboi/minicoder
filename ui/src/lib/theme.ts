import { useEffect, useSyncExternalStore } from "react";
import { useApp } from "../store/app";

const query = window.matchMedia("(prefers-color-scheme: dark)");
const subscribe = (cb: () => void) => {
  query.addEventListener("change", cb);
  return () => query.removeEventListener("change", cb);
};

/** The theme actually in effect, after resolving "system". */
export function useResolvedTheme(): "light" | "dark" {
  const pref = useApp((s) => s.theme);
  const systemDark = useSyncExternalStore(subscribe, () => query.matches);
  return pref === "system" ? (systemDark ? "dark" : "light") : pref;
}

export function useThemeClass() {
  const theme = useResolvedTheme();
  useEffect(() => {
    document.documentElement.classList.toggle("dark", theme === "dark");
  }, [theme]);
}
