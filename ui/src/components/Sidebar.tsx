import { useState } from "react";
import { AppWindow, CalendarDays, Copy, Download, FileUp, Inbox, LayoutTemplate, ListChecks, Plus, Settings, Trash2, Users, Workflow } from "lucide-react";
import clsx from "clsx";
import { useAi } from "../store/ai";
import { useBundles } from "../store/bundles";
import { useApp } from "../store/app";
import { useWorkflows } from "../store/workflows";
import { useGraph } from "../store/graph";
import { useCopilot } from "../store/copilot";
import { healthOf, useTriggers } from "../store/triggers";
import { useInbox } from "../store/inbox";
import { useApprovals } from "./Inbox";
import { ChatNavigation } from "./Chat";
import { InlineName } from "./InlineName";


/** A workflow whose triggers are on: green, pulsing while a run goes. */
function SidebarTriggerDot({ id }: { id: string }) {
  const health = useTriggers((s) => healthOf(s.byWorkflow[id]));
  const pulse = useTriggers((s) => s.pulse[id]);
  const label = { off: "Triggers starting", active: "Triggers on", running: "A trigger run is going", error: "A trigger needs attention" }[health];
  return <span className="trigger-dot" data-health={health === "off" ? "active" : health} key={pulse} data-pulse={pulse ? true : undefined} title={label} />;
}

/** Inbox, with how much waits on you across every routine: failures to
 * fix and suggestions to decide. A failure turns the badge red. */
function SidebarInbox() {
  const active = useApp((s) => s.inbox);
  const total = useInbox((s) => s.total) + useApprovals().length;
  const failing = useInbox((s) => s.failures.length > 0);
  return (
    <button
      className="sidebar-inbox"
      data-active={active || undefined}
      onClick={() => useApp.getState().setInbox(true)}
      title="What your routines are waiting on you for"
    >
      <Inbox size={14} className="shrink-0 text-subtle" />
      <span className="flex-1 text-left">Inbox</span>
      {/* While Inbox is open its header carries the count (#374). */}
      {total > 0 && !active && (
        <span className="inbox-badge" data-failing={failing || undefined} aria-label={`${total} waiting on you`}>
          {total > 99 ? "99+" : total}
        </span>
      )}
    </button>
  );
}

/** Forms: saved forms with their own records. */
function SidebarMiniApps() {
  const active = useApp((s) => s.miniApps);
  return (
    <button
      className="sidebar-inbox"
      data-active={active || undefined}
      onClick={() => useApp.getState().setMiniApps(true)}
      title="Collect responses and manage records"
    >
      <AppWindow size={14} className="shrink-0 text-subtle" />
      <span className="flex-1 text-left">Forms</span>
    </button>
  );
}

/** Events: what people sign up for, with their seats. */
function SidebarEvents() {
  const active = useApp((s) => s.events);
  return (
    <button
      className="sidebar-inbox"
      data-active={active || undefined}
      onClick={() => useApp.getState().setEvents(true)}
      title="What people sign up for, with seats"
    >
      <CalendarDays size={14} className="shrink-0 text-subtle" />
      <span className="flex-1 text-left">Events</span>
    </button>
  );
}

/** People: everyone who signed up, across forms. */
function SidebarPeople() {
  const active = useApp((s) => s.people);
  return (
    <button
      className="sidebar-inbox"
      data-active={active || undefined}
      onClick={() => useApp.getState().setPeople(true)}
      title="Everyone who signed up, across forms"
    >
      <Users size={14} className="shrink-0 text-subtle" />
      <span className="flex-1 text-left">People</span>
    </button>
  );
}

/** Lists: waitlists, VIPs, newsletters and members. */
function SidebarLists() {
  const active = useApp((s) => s.lists);
  return (
    <button
      className="sidebar-inbox"
      data-active={active || undefined}
      onClick={() => useApp.getState().setLists(true)}
      title="Groups of people: waitlists, VIPs, newsletters, members"
    >
      <ListChecks size={14} className="shrink-0 text-subtle" />
      <span className="flex-1 text-left">Lists</span>
    </button>
  );
}

export function Sidebar() {
  const list = useWorkflows((s) => s.list);
  const startup = useWorkflows((s) => s.startup);
  const currentId = useWorkflows((s) => s.currentId);
  const inInbox = useApp((s) => s.chat || s.inbox || s.miniApps || s.events || s.people || s.lists);
  const inEditor = useApp((s) => s.mode === "editor");
  const graphEmpty = useGraph((s) => s.nodes.length === 0);
  const composing = useCopilot((s) => s.open);
  const emptyCanvas = !inInbox && inEditor && graphEmpty && !composing && currentId !== null;
  const { open, create, rename, remove } = useWorkflows.getState();
  const [confirming, setConfirming] = useState<string | null>(null);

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

      <ChatNavigation />
      <SidebarInbox />
      <SidebarMiniApps />
      <SidebarEvents />
      <SidebarPeople />
      <SidebarLists />

      <div className="flex items-center justify-between px-3 pb-1 pt-2">
        <span className="text-[11px] font-medium text-subtle">Workflows</span>
        <div className="flex items-center gap-0.5">
          <button
            onClick={(e) => {
              e.currentTarget.focus();
              void useBundles.getState().importFile();
            }}
            className="grid size-5 place-items-center rounded text-subtle transition-colors hover:bg-hover hover:text-text"
            title="Import a .minicoder file"
          >
            <FileUp size={13} />
          </button>
          {/* The empty canvas has its own labeled Browse templates (#377). */}
          {!emptyCanvas && <button
            onClick={(e) => {
              e.currentTarget.focus();
              void useBundles.getState().openGallery();
            }}
            className="grid size-5 place-items-center rounded text-subtle transition-colors hover:bg-hover hover:text-text"
            title="New from template"
          >
            <LayoutTemplate size={13} />
          </button>}
          <button
            onClick={() => void create()}
            className="grid size-5 place-items-center rounded text-subtle transition-colors hover:bg-hover hover:text-text"
            title="New workflow (⌘N)"
          >
            <Plus size={14} />
          </button>
        </div>
      </div>

      <nav aria-label="Workflows" className="flex min-h-0 flex-1 flex-col gap-px overflow-y-auto px-2 pb-2">
        {startup.status === "failed" && (
          <div className="flex flex-col items-start gap-2 px-2 py-2 text-[12px] text-muted">
            <span role="alert">Couldn't load workflows: {startup.message}</span>
            <button className="btn" onClick={() => void useWorkflows.getState().retryStartup()}>Retry</button>
          </div>
        )}
        {startup.status === "loading" && <span role="status" className="px-2 py-2 text-[12px] text-muted">Loading workflows…</span>}
        {list.map((w) => (
          <div
            key={w.id}
            data-workflow-active={(w.id === currentId && !inInbox) || undefined}
            onClick={() => void open(w.id)}
            onMouseLeave={(e) => {
              if (confirming === w.id && !e.currentTarget.contains(document.activeElement)) setConfirming(null);
            }}
            onBlur={(e) => {
              if (confirming === w.id && !e.currentTarget.contains(e.relatedTarget)) setConfirming(null);
            }}
            className={clsx(
              "group flex h-7 shrink-0 items-center gap-2 rounded-md px-2 transition-colors",
              w.id === currentId && !inInbox ? "bg-active text-text" : "text-muted hover:bg-hover hover:text-text",
            )}
          >
            <Workflow size={14} className="shrink-0 text-subtle" />
            <InlineName
              value={w.name}
              onActivate={() => void open(w.id)}
              onCommit={(name) => void rename(w.id, name)}
              className="flex-1"
            />
            {w.triggersEnabled && <SidebarTriggerDot id={w.id} />}
            {confirming !== w.id && (
              <>
                <button
                  title="Duplicate as draft"
                  onClick={(event) => {
                    event.stopPropagation();
                    void useBundles.getState().duplicateDraft(w.id);
                  }}
                  className="hidden size-5 place-items-center rounded text-subtle hover:text-text group-hover:grid group-focus-within:grid"
                >
                  <Copy size={12} />
                </button>
                <button
                  title="Export as a .minicoder file (saved tests stay on this machine)"
                  onClick={(e) => {
                    e.stopPropagation();
                    void useBundles.getState().exportWorkflow(w.id);
                  }}
                  className="hidden size-5 place-items-center rounded text-subtle hover:text-text group-hover:grid group-focus-within:grid"
                >
                  <Download size={12} />
                </button>
              </>
            )}
            <button
              title={confirming === w.id ? undefined : "Delete workflow"}
              aria-label={confirming === w.id ? `Confirm delete ${w.name}` : undefined}
              onKeyDown={(e) => {
                if (e.key !== "Escape" || confirming !== w.id) return;
                e.stopPropagation();
                e.currentTarget.parentElement?.querySelector("button")?.focus();
                setConfirming(null);
              }}
              onClick={(e) => {
                e.stopPropagation();
                if (confirming === w.id) {
                  setConfirming(null);
                  void remove(w.id);
                } else {
                  e.currentTarget.focus();
                  setConfirming(w.id);
                }
              }}
              className={confirming === w.id
                ? "rounded bg-[var(--danger)] px-1.5 text-[11px] font-medium text-white"
                : "hidden size-5 place-items-center rounded text-subtle hover:text-text group-hover:grid group-focus-within:grid"}
            >
              {confirming === w.id ? "Delete" : <Trash2 size={12} />}
            </button>
          </div>
        ))}
      </nav>

      <div className="flex items-center justify-between border-t border-line px-2 py-2">
        {/* Theme lives in Settings → Appearance (#341). */}
        <span className="flex-1" />
        <button
          onClick={(e) => {
            e.currentTarget.focus();
            useAi.getState().setOpen(true);
          }}
          className="flex h-7 items-center gap-1.5 rounded-md px-2 text-[12px] text-subtle transition-colors hover:bg-hover hover:text-text"
          title="Settings (⌘,)"
        >
          <Settings size={14} />
          Settings
        </button>
      </div>
    </aside>
  );
}
