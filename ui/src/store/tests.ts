import { create } from "zustand";
import { api } from "../lib/ipc";
import type { CaseDraft, CaseResult, Expectation, JsonValue, TestCase, TestReport, Workflow } from "../lib/types";
import { toast } from "./toast";
import { useGraph } from "./graph";
import { useWorkflows } from "./workflows";

/** Saved workflow tests (docs/PUBLISHED-ROUTINES-PLAN.md, Phase 6): Save
 * as test from History, and the Tests section that runs them against the
 * saved draft. Test runs never reach History. */
interface TestsState {
  /** Saved tests by workflow id, oldest first. */
  byWorkflow: Record<string, TestCase[]>;
  /** The last report by workflow id. */
  reports: Record<string, TestReport & { snapshot: string }>;
  /** A run going, by workflow id. */
  running: Record<string, boolean>;
  /** The Save as test dialog: the case being reviewed. */
  draft: CaseDraft | null;
  /** The Edit test dialog: the existing saved test being revised (#243). */
  editing: TestCase | null;
  /** **Use actual as expected**: the check to prefill in Edit test (#258). */
  editPreset: Expectation | null;
  /** The saved test to open and scroll to in Preview's Tests (#257). */
  focusTest: string | null;
  capturing: string | null;

  load: (workflowId: string) => Promise<void>;
  /** Opens Save as test for a History run. */
  capture: (runId: string) => Promise<void>;
  closeDraft: () => void;
  openEdit: (test: TestCase, preset?: Expectation) => void;
  /** Show a publish check's results in Tests and open the named test (#257). */
  reviewFailed: (workflowId: string, report: TestReport, testId: string) => Promise<void>;
  clearFocus: () => void;
  closeEdit: () => void;
  save: (name: string, redact: string[], expectations: Expectation[]) => Promise<boolean>;
  update: (
    test: TestCase,
    next: { name: string; input: JsonValue; redact: string[]; expectations: Expectation[] },
  ) => Promise<boolean>;
  remove: (workflowId: string, testId: string) => Promise<void>;
  run: (workflowId: string, testIds?: string[]) => Promise<void>;
}

export function testSnapshot({ nodes, edges }: Pick<Workflow, "nodes" | "edges">): string {
  return JSON.stringify({
    nodes: nodes.map(({ position: _position, ...node }) => node),
    edges,
  });
}

export const useTests = create<TestsState>()((set, get) => ({
  byWorkflow: {},
  reports: {},
  running: {},
  draft: null,
  editing: null,
  editPreset: null,
  focusTest: null,
  capturing: null,

  load: async (workflowId) => {
    try {
      const tests = await api.listTests(workflowId);
      set((s) => ({ byWorkflow: { ...s.byWorkflow, [workflowId]: tests } }));
    } catch {
      // A workflow that isn't saved yet has no tests.
    }
  },

  capture: async (runId) => {
    if (get().capturing) return;
    set({ capturing: runId });
    try {
      set({ draft: await api.captureTest(runId) });
    } catch (e) {
      toast(String(e), 7000);
    } finally {
      set({ capturing: null });
    }
  },

  closeDraft: () => set({ draft: null }),
  openEdit: (editing, preset) => set({ editing, editPreset: preset ?? null }),
  closeEdit: () => set({ editing: null, editPreset: null }),
  reviewFailed: async (workflowId, report, testId) => {
    if (!get().byWorkflow[workflowId]) await get().load(workflowId);
    const snapshot = testSnapshot(useGraph.getState().toWire());
    set((s) => ({ reports: { ...s.reports, [workflowId]: { ...report, snapshot } }, focusTest: testId }));
  },
  clearFocus: () => set({ focusTest: null }),

  save: async (name, redact, expectations) => {
    const draft = get().draft;
    if (!draft) return false;
    try {
      const saved = await api.saveTest({
        workflowId: draft.workflowId,
        name,
        triggerNode: draft.triggerNode,
        input: draft.input,
        redact,
        expectations,
        sourceRunId: draft.runId,
        recorded: draft.recorded,
      });
      set((s) => ({
        draft: null,
        byWorkflow: { ...s.byWorkflow, [saved.workflowId]: [...(s.byWorkflow[saved.workflowId] ?? []), saved] },
      }));
      toast(`Saved test “${saved.name}”.`);
      return true;
    } catch (e) {
      toast(String(e), 7000);
      return false;
    }
  },

  update: async (test, next) => {
    try {
      const saved = await api.saveTest({
        id: test.id,
        workflowId: test.workflowId,
        name: next.name,
        triggerNode: test.triggerNode,
        input: next.input,
        redact: next.redact,
        expectations: next.expectations,
        sourceRunId: test.sourceRunId,
      });
      set((s) => ({
        editing: null,
        editPreset: null,
        byWorkflow: {
          ...s.byWorkflow,
          [saved.workflowId]: (s.byWorkflow[saved.workflowId] ?? []).map((t) => (t.id === saved.id ? saved : t)),
        },
      }));
      toast(`Updated test “${saved.name}”.`);
      await get().run(saved.workflowId, [saved.id]);
      return true;
    } catch (e) {
      toast(String(e), 7000);
      return false;
    }
  },

  remove: async (workflowId, testId) => {
    try {
      await api.deleteTest(testId);
      set((s) => {
        const report = s.reports[workflowId];
        return {
          byWorkflow: { ...s.byWorkflow, [workflowId]: (s.byWorkflow[workflowId] ?? []).filter((t) => t.id !== testId) },
          reports: report
            ? { ...s.reports, [workflowId]: { ...report, cases: report.cases.filter((c) => c.testId !== testId) } }
            : s.reports,
        };
      });
    } catch (e) {
      toast(String(e), 7000);
    }
  },

  run: async (workflowId, testIds) => {
    if (get().running[workflowId]) return;
    set((s) => ({ running: { ...s.running, [workflowId]: true } }));
    try {
      // Tests run against what's saved: write pending edits first.
      if (!(await useWorkflows.getState().flush())) return;
      if (useWorkflows.getState().currentId !== workflowId) return;
      const snapshot = testSnapshot(useGraph.getState().toWire());
      const report = await api.runTests(workflowId, testIds);
      set((s) => {
        const before = s.reports[workflowId];
        // Running one case keeps the others' last results.
        const cases = testIds && before?.snapshot === snapshot ? mergeCases(before.cases, report.cases) : report.cases;
        const passed = cases.filter((c) => c.passed).length;
        return {
          reports: { ...s.reports, [workflowId]: { ...report, snapshot, cases, passed, failed: cases.length - passed } },
        };
      });
      await get().load(workflowId);
    } catch (e) {
      toast(String(e), 7000);
    } finally {
      set((s) => ({ running: { ...s.running, [workflowId]: false } }));
    }
  },
}));

function mergeCases(before: CaseResult[], fresh: CaseResult[]): CaseResult[] {
  const byId = new Map(fresh.map((c) => [c.testId, c]));
  const out = before.map((c) => byId.get(c.testId) ?? c);
  for (const c of fresh) if (!before.some((b) => b.testId === c.testId)) out.push(c);
  return out;
}
