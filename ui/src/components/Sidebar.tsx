import { Moon, Monitor, Plus, Settings, Sun, Workflow } from "lucide-react";
import clsx from "clsx";
import { useApp, type ThemePref } from "../store/app";

const THEMES: { value: ThemePref; icon: typeof Sun; label: string }[] = [
  { value: "light", icon: Sun, label: "Light" },
  { value: "dark", icon: Moon, label: "Dark" },
  { value: "system", icon: Monitor, label: "System" },
];

export function Sidebar() {
  const theme = useApp((s) => s.theme);
  const setTheme = useApp((s) => s.setTheme);

  return (
    <aside className="flex w-[232px] shrink-0 flex-col border-r border-line bg-bg">
      {/* Leaves room for the macOS traffic lights; drags the window. */}
      <div data-tauri-drag-region className="h-11 shrink-0" />

      <div className="flex items-center gap-2 px-3 pb-3">
        <div className="grid size-5 place-items-center rounded-[5px] bg-accent text-[11px] font-semibold text-accent-fg">
          M
        </div>
        <span className="font-medium">Minicoder</span>
      </div>

      <div className="flex items-center justify-between px-3 pb-1 pt-2">
        <span className="text-[11px] font-medium text-subtle">Workflows</span>
        <button
          className="grid size-5 place-items-center rounded text-subtle transition-colors hover:bg-hover hover:text-text"
          title="New workflow"
        >
          <Plus size={14} />
        </button>
      </div>

      <nav className="flex flex-col gap-px px-2">
        <a className="flex h-7 items-center gap-2 rounded-md bg-active px-2 text-text">
          <Workflow size={14} className="text-muted" />
          <span className="truncate">Untitled workflow</span>
        </a>
      </nav>

      <div className="mt-auto flex items-center justify-between border-t border-line px-2 py-2">
        <div className="flex rounded-md bg-hover p-0.5">
          {THEMES.map(({ value, icon: Icon, label }) => (
            <button
              key={value}
              title={label}
              onClick={() => setTheme(value)}
              className={clsx(
                "grid h-6 w-7 place-items-center rounded-[5px] transition-colors",
                theme === value
                  ? "bg-surface text-text shadow-[0_0_0_1px_var(--line)]"
                  : "text-subtle hover:text-text",
              )}
            >
              <Icon size={13} />
            </button>
          ))}
        </div>
        <button
          className="grid size-7 place-items-center rounded-md text-subtle transition-colors hover:bg-hover hover:text-text"
          title="Settings"
        >
          <Settings size={15} />
        </button>
      </div>
    </aside>
  );
}
