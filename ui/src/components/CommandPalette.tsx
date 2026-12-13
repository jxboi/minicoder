import { useEffect, useState, type ReactNode } from "react";
import { Command } from "cmdk";
import { useReactFlow } from "@xyflow/react";
import {
  AppWindow,
  CalendarDays,
  Download,
  FileUp,
  LayoutTemplate,
  Activity,
  ArrowLeftRight,
  Copy,
  FilePlus2,
  Gauge,
  Maximize,
  Monitor,
  Moon,
  Pencil,
  Play,
  Redo2,
  Settings,
  Sparkles,
  Square,
  Wand2,
  CircleAlert,
  Lightbulb,
  FlaskConical,
  SquareDashedMousePointer,
  Sun,
  Trash2,
  Undo2,
  Workflow,
  Network,
  Frame,
  Zap,
  ZapOff,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { addAtCenter, generateStressTest, quickAdd } from "../canvas/actions";
import { deleteSelection, duplicateSelection, selectAll } from "../canvas/commands";
import { autoLayout } from "../canvas/arrange";
import { addFrame } from "../canvas/frames";
import { viewportCenter } from "../canvas/actions";
import { useTriggers } from "../store/triggers";
import { useBundles } from "../store/bundles";
import { BACKGROUND_TRIGGERS } from "../lib/types";
import { nodeIcon } from "../lib/icons";
import { CATEGORY_LABELS } from "../lib/types";
import { useAi } from "../store/ai";
import { generateTestInputs } from "../preview/InputForm";
import { loadExplanation, loadSuggestions, useCopilot, useIssues } from "../store/copilot";
import { useApp } from "../store/app";
import { useCatalog } from "../store/catalog";
import { useEditor } from "../store/editor";
import { useGraph, type FlowEdge, type FlowNode } from "../store/graph";
import { isActive, useRun } from "../store/run";
import { runFromForm } from "../store/preview";
import { useWorkflows } from "../store/workflows";
import { useMiniApps } from "../store/miniApps";
import { useEvents } from "../store/events";

/** Opens a saved form in Mini apps from the Command menu (#262). */
export function openFormFromSearch(id: string) {
  useApp.getState().setMiniApps(true);
  void useMiniApps.getState().open(id);
}

/** Opens a saved event in Events from the Command menu (#262). */
export function openEventFromSearch(id: string) {
  useApp.getState().setEvents(true);
  useEvents.getState().open(id);
}

function Item({
  icon,
  children,
  shortcut,
  onSelect,
  value,
  keywords,
}: {
  icon: ReactNode;
  children: ReactNode;
  shortcut?: string;
  onSelect: () => void;
  value: string;
  keywords?: string[];
}) {
  return (
    <Command.Item value={value} keywords={keywords} onSelect={onSelect} className="cmd-item">
      <span className="grid size-5 place-items-center text-muted">{icon}</span>
      <span className="flex-1 truncate">{children}</span>
      {shortcut && <kbd className="kbd">{shortcut}</kbd>}
    </Command.Item>
  );
}

export function CommandPalette() {
  const open = useEditor((s) => s.paletteOpen);
  const [search, setSearch] = useState("");
  const rf = useReactFlow<FlowNode, FlowEdge>();
  const catalog = useCatalog((s) => s.list);
  const workflows = useWorkflows((s) => s.list);
  const chat = useApp((s) => s.chat);
  const currentId = useWorkflows((s) => chat ? null : s.currentId);
  const forms = useMiniApps((s) => s.list);
  const events = useEvents((s) => s.list);
  const mode = useApp((s) => s.mode);
  const running = useRun((s) => isActive(s.status));
  const issueCount = useIssues((s) => s.list.length);
  const hasNodes = useGraph((s) => s.nodes.length > 0);
  const anySelected = useGraph((s) => s.nodes.some((n) => n.selected));
  const hasTriggers = useGraph((s) => s.nodes.some((n) => BACKGROUND_TRIGGERS.has(n.data.kind)));
  const triggersOn = useTriggers((s) => !!(currentId && s.byWorkflow[currentId]?.enabled));
  const selectedOne = useGraph((s) => {
    const sel = s.nodes.filter((n) => n.selected);
    return sel.length === 1 ? sel[0].id : null;
  });

  useEffect(() => {
    if (!open) return;
    setSearch("");
    // Saved forms and events are searchable here too (#262), even before
    // their sections were opened.
    void useMiniApps.getState().refresh(false);
    void useEvents.getState().refresh();
  }, [open]);

  if (!open) return null;
  const close = () => useEditor.getState().setPaletteOpen(false);
  const run = (fn: () => void) => () => {
    close();
    // Let the dialog unmount (and focus return) before acting.
    requestAnimationFrame(fn);
  };
  const editor = !chat && mode === "editor";
  const icon = (I: typeof Undo2) => <I size={14} />;

  return (
    <div className="fixed inset-0 z-50 flex justify-center bg-[var(--overlay)] pt-[14vh]" onMouseDown={close}>
      <div
        onMouseDown={(e) => e.stopPropagation()}
        className="pop-in h-fit w-[560px] max-w-[calc(100vw-32px)] overflow-hidden rounded-xl border border-line bg-surface shadow-pop"
      >
        <Command
          loop
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              close();
            }
          }}
        >
          <Command.Input
            autoFocus
            value={search}
            onValueChange={setSearch}
            placeholder="Type a command or search…"
            className="h-12 w-full border-b border-line bg-transparent px-4 text-[14px] outline-none placeholder:text-subtle"
          />
          <Command.List className="max-h-[min(420px,60vh)] overflow-y-auto p-1.5">
            <Command.Empty className="px-3 py-6 text-center text-muted">No results.</Command.Empty>

            <Command.Group heading="Chat">
              <Item value="Open Chat" icon={icon(Sparkles)} onSelect={run(() => useApp.getState().showChat())}>Open Chat</Item>
            </Command.Group>
            {!chat && <>
            <Command.Group heading="Run">
              {running ? (
                <Item value="Stop run" icon={icon(Square)} shortcut="⌘." onSelect={run(() => void useRun.getState().cancel())}>
                  Stop run
                </Item>
              ) : (
                <Item value="Run workflow" keywords={["execute", "start"]} icon={icon(Play)} shortcut="⌘↵" onSelect={run(() => runFromForm())}>
                  Run workflow
                </Item>
              )}
            </Command.Group>

            <Command.Group heading="AI copilot">
              <Item
                value="Describe a workflow"
                keywords={["ai", "generate", "create", "prompt", "copilot", "new"]}
                icon={icon(Sparkles)}
                shortcut={hasNodes ? undefined : "⌘J"}
                onSelect={run(() => {
                  useApp.getState().setMode("editor");
                  useCopilot.getState().openComposer("describe");
                })}
              >
                Describe a workflow…
              </Item>
              {hasNodes && (
                <Item
                  value="Edit with AI"
                  keywords={["ai", "change", "prompt", "copilot", "modify"]}
                  icon={icon(Wand2)}
                  shortcut="⌘J"
                  onSelect={run(() => {
                    useApp.getState().setMode("editor");
                    useCopilot.getState().openComposer("edit");
                  })}
                >
                  Edit this workflow with AI…
                </Item>
              )}
              {issueCount > 0 && (
                <Item
                  value="Fix validation errors"
                  keywords={["ai", "issues", "repair", "copilot"]}
                  icon={icon(CircleAlert)}
                  onSelect={run(() => {
                    useApp.getState().setMode("editor");
                    void useCopilot.getState().fix();
                  })}
                >
                  Fix {issueCount === 1 ? "1 validation error" : `${issueCount} validation errors`} with AI
                </Item>
              )}
              {editor && selectedOne && (
                <>
                  <Item value="Suggest next node" keywords={["ai", "copilot", "recommend"]} icon={icon(Lightbulb)} onSelect={run(() => void loadSuggestions(selectedOne, true))}>
                    Suggest next node
                  </Item>
                  <Item value="Explain this node" keywords={["ai", "copilot", "what does"]} icon={icon(Sparkles)} onSelect={run(() => void loadExplanation(selectedOne))}>
                    Explain this node
                  </Item>
                </>
              )}
              {hasNodes && (
                <Item
                  value="Generate test inputs"
                  keywords={["ai", "copilot", "preview", "form", "sample"]}
                  icon={icon(FlaskConical)}
                  onSelect={run(() => {
                    useApp.getState().setMode("preview");
                    void generateTestInputs();
                  })}
                >
                  Generate test inputs
                </Item>
              )}
            </Command.Group>

            </>}
            {editor && (
              <Command.Group heading="Edit">
                <Item value="Add node" icon={icon(SquareDashedMousePointer)} shortcut="/" onSelect={run(() => quickAdd(rf, null))}>
                  Add node…
                </Item>
                <Item value="Undo" icon={icon(Undo2)} shortcut="⌘Z" onSelect={run(useGraph.getState().undo)}>
                  Undo
                </Item>
                <Item value="Redo" icon={icon(Redo2)} shortcut="⇧⌘Z" onSelect={run(useGraph.getState().redo)}>
                  Redo
                </Item>
                <Item value="Duplicate selection" icon={icon(Copy)} shortcut="⌘D" onSelect={run(duplicateSelection)}>
                  Duplicate selection
                </Item>
                <Item value="Delete selection" icon={icon(Trash2)} shortcut="⌫" onSelect={run(deleteSelection)}>
                  Delete selection
                </Item>
                <Item value="Select all" icon={icon(SquareDashedMousePointer)} shortcut="⌘A" onSelect={run(selectAll)}>
                  Select all
                </Item>
                {hasNodes && (
                  <Item
                    value="Auto-layout tidy up arrange"
                    keywords={["layout", "organize", "align", "dagre"]}
                    icon={icon(Network)}
                    shortcut="⇧L"
                    onSelect={run(() => autoLayout(rf))}
                  >
                    Auto-layout
                  </Item>
                )}
                <Item
                  value="Add frame group"
                  keywords={["group", "box", "section"]}
                  icon={icon(Frame)}
                  shortcut="⌘G"
                  onSelect={run(() => void addFrame(viewportCenter(rf)))}
                >
                  {anySelected ? "Frame the selection" : "Add frame"}
                </Item>
              </Command.Group>
            )}

            <Command.Group heading="Workflow">
              <Item value="New workflow" icon={icon(FilePlus2)} shortcut="⌘N" onSelect={run(() => void useWorkflows.getState().create())}>
                New workflow
              </Item>
              <Item
                value="New from template"
                keywords={["gallery", "example", "start"]}
                icon={icon(LayoutTemplate)}
                onSelect={run(() => void useBundles.getState().openGallery())}
              >
                New from template…
              </Item>
              {!chat && <Item value="Rename workflow" icon={icon(Pencil)} onSelect={run(() => useEditor.setState({ renaming: true }))}>
                Rename workflow…
              </Item>}
              {currentId && (
                <Item value="Duplicate as draft" icon={icon(Copy)} onSelect={run(() => void useBundles.getState().duplicateDraft(currentId))}>
                  Duplicate as draft
                </Item>
              )}
              {currentId && (
                <Item value="Export with saved tests" icon={icon(Download)} onSelect={run(() => void useBundles.getState().reviewTests(currentId))}>
                  Export with saved tests…
                </Item>
              )}
              {currentId && (
                <Item
                  value="Export workflow"
                  keywords={["bundle", "minicoder", "share", "save as", "file"]}
                  icon={icon(Download)}
                  onSelect={run(() => void useBundles.getState().exportWorkflow(currentId))}
                >
                  Export workflow without saved tests…
                </Item>
              )}
              <Item
                value="Import workflow"
                keywords={["bundle", "minicoder", "open", "file"]}
                icon={icon(FileUp)}
                onSelect={run(() => void useBundles.getState().importFile())}
              >
                Import workflow…
              </Item>
              {currentId && (hasTriggers || triggersOn) && (
                <Item
                  value={triggersOn ? "Turn triggers off" : "Turn triggers on"}
                  keywords={["schedule", "webhook", "file watcher", "enable", "disable", "cron"]}
                  icon={icon(triggersOn ? ZapOff : Zap)}
                  onSelect={run(() => void useTriggers.getState().toggle(currentId))}
                >
                  {triggersOn ? "Turn triggers off" : "Turn triggers on"}
                </Item>
              )}
              {workflows
                .filter((w) => w.id !== currentId)
                .map((w) => (
                  <Item
                    key={w.id}
                    value={`Open ${w.name} ${w.id}`}
                    keywords={["switch", "go to"]}
                    icon={icon(Workflow)}
                    onSelect={run(() => void useWorkflows.getState().open(w.id))}
                  >
                    Open <span className="text-text">{w.name}</span>
                  </Item>
                ))}
            </Command.Group>

            {forms.length > 0 && (
              <Command.Group heading="Forms">
                {forms.map((f) => (
                  <Item
                    key={f.id}
                    value={`Open form ${f.name} ${f.id}`}
                    keywords={["form", "mini app", "switch", "go to"]}
                    icon={icon(AppWindow)}
                    onSelect={run(() => openFormFromSearch(f.id))}
                  >
                    <span className="cmd-type">Form</span> <span className="text-text">{f.name}</span>
                  </Item>
                ))}
              </Command.Group>
            )}

            {events.length > 0 && (
              <Command.Group heading="Events">
                {events.map((e) => (
                  <Item
                    key={e.id}
                    value={`Open event ${e.name} ${e.id}`}
                    keywords={["event", "session", "switch", "go to"]}
                    icon={icon(CalendarDays)}
                    onSelect={run(() => openEventFromSearch(e.id))}
                  >
                    <span className="cmd-type">Event</span> <span className="text-text">{e.name}</span>
                  </Item>
                ))}
              </Command.Group>
            )}

            <Command.Group heading="View">
              {!chat && <Item
                value="Switch to Preview Editor"
                icon={icon(ArrowLeftRight)}
                onSelect={run(() => useApp.getState().setMode(editor ? "preview" : "editor"))}
              >
                Switch to {editor ? "Preview" : "Editor"}
              </Item>}
              {editor && (
                <>
                  <Item value="Fit view" icon={icon(Maximize)} shortcut="F" onSelect={run(() => void rf.fitView({ duration: 180, padding: 0.2, maxZoom: 1 }))}>
                    Fit view
                  </Item>
                  <Item value="Zoom in" icon={icon(ZoomIn)} onSelect={run(() => void rf.zoomIn({ duration: 150 }))}>
                    Zoom in
                  </Item>
                  <Item value="Zoom out" icon={icon(ZoomOut)} onSelect={run(() => void rf.zoomOut({ duration: 150 }))}>
                    Zoom out
                  </Item>
                </>
              )}
              <Item value="Settings" keywords={["preferences", "api key", "ai providers", "anthropic", "openai", "ollama"]} icon={icon(Settings)} shortcut="⌘," onSelect={run(() => useAi.getState().setOpen(true))}>
                Settings…
              </Item>
              <Item value="Theme light" icon={icon(Sun)} onSelect={run(() => useApp.getState().setTheme("light"))}>
                Theme: Light
              </Item>
              <Item value="Theme dark" icon={icon(Moon)} onSelect={run(() => useApp.getState().setTheme("dark"))}>
                Theme: Dark
              </Item>
              <Item value="Theme system" icon={icon(Monitor)} onSelect={run(() => useApp.getState().setTheme("system"))}>
                Theme: System
              </Item>
            </Command.Group>

            {editor && search && (
              <Command.Group heading="Add node">
                {catalog.map((d) => {
                  const Icon = nodeIcon(d.icon);
                  return (
                    <Item
                      key={d.kind}
                      value={`Add ${d.label}`}
                      keywords={[CATEGORY_LABELS[d.category]]}
                      icon={
                        <span className="flow-node-icon grid size-5 place-items-center rounded-[5px]" data-category={d.category}>
                          <Icon size={12} />
                        </span>
                      }
                      onSelect={run(() => addAtCenter(rf, d.kind))}
                    >
                      Add {d.label}
                    </Item>
                  );
                })}
              </Command.Group>
            )}

            {!chat && <Command.Group heading="Developer">
              <Item value="Toggle FPS meter" icon={icon(Activity)} onSelect={run(useEditor.getState().toggleFps)}>
                Toggle FPS meter
              </Item>
              <Item
                value="Generate 500 node stress test"
                keywords={["perf", "performance", "benchmark"]}
                icon={icon(Gauge)}
                onSelect={run(() => void generateStressTest(rf, 500))}
              >
                Generate 500-node stress test
              </Item>
            </Command.Group>}
          </Command.List>
        </Command>
      </div>
    </div>
  );
}
