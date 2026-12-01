import { Canvas } from "./components/Canvas";
import { Inspector } from "./components/Inspector";
import { Palette } from "./components/Palette";
import { Preview } from "./components/Preview";
import { Sidebar } from "./components/Sidebar";
import { Topbar } from "./components/Topbar";
import { useThemeClass } from "./lib/theme";
import { useApp } from "./store/app";

export function App() {
  useThemeClass();
  const mode = useApp((s) => s.mode);

  return (
    <div className="flex h-full">
      <Sidebar />
      <main className="flex min-w-0 flex-1 flex-col">
        <Topbar />
        <div className="flex min-h-0 flex-1">
          {mode === "editor" ? (
            <>
              <Palette />
              <Canvas />
              <Inspector />
            </>
          ) : (
            <Preview />
          )}
        </div>
      </main>
    </div>
  );
}
