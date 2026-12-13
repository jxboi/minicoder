import { useEffect } from "react";
import { ReactFlowProvider } from "@xyflow/react";
import { Chat } from "./components/Chat";
import { Canvas } from "./canvas/Canvas";
import { ExportTestReview, ImportSummary, TemplateGallery } from "./components/Bundles";
import { CommandPalette } from "./components/CommandPalette";
import { Inbox, useInboxPoll } from "./components/Inbox";
import { MiniApps } from "./components/MiniApps";
import { Events } from "./components/Events";
import { People } from "./components/People";
import { Lists } from "./components/Lists";
import { Palette } from "./components/Palette";
import { Preview } from "./preview/Preview";
import { Settings } from "./components/Settings";
import { Sidebar } from "./components/Sidebar";
import { Toasts } from "./components/Toasts";
import { EditTestDialog, SaveTestDialog } from "./preview/SaveTest";
import { Topbar } from "./components/Topbar";
import { RoutineHistoryDock } from "./components/Routine";
import { Inspector } from "./inspector/Inspector";
import { useShortcuts } from "./lib/shortcuts";
import { useThemeClass } from "./lib/theme";
import { useAi } from "./store/ai";
import { useApp } from "./store/app";
import { useCatalog } from "./store/catalog";
import { useWorkflows } from "./store/workflows";
import { useTriggers } from "./store/triggers";

function Shell() {
  useThemeClass();
  useShortcuts();
  useInboxPoll();
  const chat = useApp((s) => s.chat);
  const mode = useApp((s) => s.mode);
  const inbox = useApp((s) => s.inbox);
  const miniApps = useApp((s) => s.miniApps);
  const events = useApp((s) => s.events);
  const people = useApp((s) => s.people);
  const lists = useApp((s) => s.lists);
  const canvasReady = useWorkflows((s) => s.currentId !== null || s.startup.status === "loaded");

  return (
    <div className="workspace flex h-full">
      <Sidebar />
      <main className="flex min-w-0 flex-1 flex-col">
        {chat ? <Chat /> : inbox ? (
          <Inbox />
        ) : miniApps ? (
          <MiniApps />
        ) : events ? (
          <Events />
        ) : people ? (
          <People />
        ) : lists ? (
          <Lists />
        ) : (
          <>
            <Topbar />
            <div className="flex min-h-0 flex-1">
              {mode === "editor" ? (
                <>
                  <Palette />
                  {canvasReady ? <Canvas /> : <div className="flex-1 bg-[var(--canvas)]" />}
                  <Inspector />
                </>
              ) : (
                <Preview />
              )}
              <RoutineHistoryDock />
            </div>
          </>
        )}
      </main>
      <CommandPalette />
      <Settings />
      <SaveTestDialog />
      <EditTestDialog />
      <TemplateGallery />
      <ImportSummary />
      <ExportTestReview />
      <Toasts />
    </div>
  );
}

export function App() {
  useEffect(() => {
    // The catalog must be in place before a workflow's nodes render.
    void useCatalog.getState().load().then(() => useWorkflows.getState().init());
    void useAi.getState().load();
    void useTriggers.getState().init();
  }, []);

  return (
    <ReactFlowProvider>
      <Shell />
    </ReactFlowProvider>
  );
}
