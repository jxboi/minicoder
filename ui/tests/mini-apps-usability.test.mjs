// Run with node --test ui/tests/mini-apps-usability.test.mjs
// Covers mini app usability & accessibility fixes:
// - #165: Try it becomes Save & try when edits are unsaved
// - #162: Overview distinguishes empty date/group filters from a truly empty app
// - #160: First invalid field selector for Try it submit focus/scroll
// - #159: Latest records exposes a named keyboard control to open in Records
// - #158: Delete dialog uses native modal <dialog> with Cancel initial focus
// - #156: Concurrent Show more requests are guarded and overlapping IDs deduped
// - #154: One event validates selection before saving and distinguishes unselected vs deleted
import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { uiServer } from "./support/vite.mjs";

globalThis.window = new EventTarget();
globalThis.window.setTimeout = setTimeout;
globalThis.document = new EventTarget();
globalThis.performance ??= { now: () => Date.now() };
const storage = new Map();
globalThis.localStorage = window.localStorage = {
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
};

const server = await uiServer();

const { api } = await server.ssrLoadModule("/src/lib/ipc.ts");
const { DEFAULT_SETTINGS, isDirty, useMiniApps, validateMiniAppDraft } = await server.ssrLoadModule("/src/store/miniApps.ts");
const simApps = await server.ssrLoadModule("/src/lib/simulate-mini-apps.ts");
const {
  createPageLoader,
  DeleteDialogView,
  firstInvalidField,
  mergeRecordsPage,
  RecordsEmptyView,
  tryActionLabel,
} = await server.ssrLoadModule("/src/components/MiniApps.tsx");
const { fieldChoiceError, validateMiniAppFields } = await server.ssrLoadModule("/src/lib/builder.ts");
const { FieldSettings } = await server.ssrLoadModule("/src/components/MiniAppBuilder.tsx");
const { MiniAppGalleryView, pickGalleryTemplate } = await server.ssrLoadModule("/src/components/MiniAppGallery.tsx");
const { LatestView } = await server.ssrLoadModule("/src/components/MiniAppOverview.tsx");

const h = React.createElement;

function makeApp(overrides = {}) {
  return {
    id: "app-1",
    name: "Workshop RSVP",
    slug: "workshop-rsvp",
    revision: 1,
    fields: [
      { label: "Name", name: "name", type: "text", required: true },
      { label: "Email", name: "email", type: "email", required: true },
    ],
    settings: structuredClone(DEFAULT_SETTINGS),
    records: 0,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  };
}

beforeEach(() => {
  mock.restoreAll();
  storage.clear();
  useMiniApps.setState({
    list: [],
    loaded: false,
    currentId: null,
    saved: null,
    draft: null,
    tab: "overview",
    saving: false,
    recordsVersion: 0,
    recordSearch: null,
  });
});

test("tryActionLabel explicitly says Save & try whenever the draft is dirty (#165)", () => {
  assert.equal(tryActionLabel(false), "Try it");
  assert.equal(tryActionLabel(true), "Save & try");
});

test("firstInvalidField picks the first failing field in form order (#160)", () => {
  const fields = [{ name: "a" }, { name: "b" }, { name: "c" }];
  assert.equal(firstInvalidField(fields, [null, "Required", "Required"])?.name, "b");
  assert.equal(firstInvalidField(fields, [null, null, null]), null);
});

test("createPageLoader blocks concurrent requests and mergeRecordsPage deduplicates IDs (#156)", async () => {
  const rec = (id) => ({ id, confirmation: `C-${id}` });
  assert.deepEqual(
    mergeRecordsPage([rec("1"), rec("2")], [rec("2"), rec("3")]).map((r) => r.id),
    ["1", "2", "3"],
  );

  const first = Promise.withResolvers();
  let calls = 0;
  const pages = [];
  const pendingStates = [];
  const loader = createPageLoader(
    () => {
      calls += 1;
      return first.promise;
    },
    (p) => pages.push(p),
    () => {},
    (p) => pendingStates.push(p),
  );

  const p1 = loader.loadMore("cursor-1");
  const p2 = loader.loadMore("cursor-1");
  assert.equal(calls, 1, "second click while loading must not fire a duplicate fetch");
  assert.equal(await p2, false);

  first.resolve({ records: [rec("3")], next: null });
  assert.equal(await p1, true);
  assert.equal(pages.length, 1);
  assert.deepEqual(pendingStates, [true, false]);

  // Resetting drops stale in-flight responses.
  const stale = Promise.withResolvers();
  const staleLoader = createPageLoader(
    () => stale.promise,
    (p) => pages.push(p),
    () => {},
  );
  const p3 = staleLoader.loadMore("cursor-2");
  staleLoader.reset();
  stale.resolve({ records: [rec("4")], next: null });
  assert.equal(await p3, false);
  assert.equal(pages.length, 1);
});

test("One event requires an event before saving and distinguishes unselected vs deleted on submit (#154)", async () => {
  const app = makeApp();
  const draft = {
    id: app.id,
    name: app.name,
    slug: app.slug,
    fields: app.fields,
    settings: {
      ...structuredClone(DEFAULT_SETTINGS),
      event: { mode: "one", eventId: null, eventIds: [], whenFull: "tell" },
    },
  };
  assert.equal(validateMiniAppDraft(draft), "Pick an event in Settings, or set Event to None");

  useMiniApps.setState({ currentId: app.id, saved: app, draft, tab: "fields" });
  const saveCalls = mock.method(api, "saveMiniApp", async () => app);
  assert.equal(await useMiniApps.getState().save(), null);
  assert.equal(saveCalls.mock.callCount(), 0);
  assert.equal(useMiniApps.getState().tab, "settings");
  assert.equal(isDirty(useMiniApps.getState().draft, useMiniApps.getState().saved), true);

  // Simulator save also rejects One event without a selected event, and submit separates unselected vs deleted.
  const savedSim = await simApps.save({
    id: null,
    name: "Sim RSVP",
    slug: "",
    fields: app.fields,
    settings: structuredClone(DEFAULT_SETTINGS),
  });
  await assert.rejects(
    simApps.save({
      id: savedSim.id,
      name: savedSim.name,
      slug: savedSim.slug,
      fields: savedSim.fields,
      settings: draft.settings,
    }),
    /Pick an event in Settings, or set Event to None/,
  );

  // Seed stored revision directly for both broken states to verify distinct messages in submit().
  const raw = JSON.parse(storage.get(simApps.MINI_APPS_KEY));
  raw.apps[0].revisions[0].settings.event = { mode: "one", eventId: null, eventIds: [], whenFull: "tell" };
  storage.set(simApps.MINI_APPS_KEY, JSON.stringify(raw));
  await assert.rejects(
    simApps.submit(savedSim.id, { name: "Ada", email: "ada@example.com" }),
    /No event is selected for this form; pick one in its Settings/,
  );

  // Deleted event ID also produces the distinct deleted-event message.
  raw.apps[0].revisions[0].settings.event = { mode: "one", eventId: "deleted-event-id", eventIds: [], whenFull: "tell" };
  storage.set(simApps.MINI_APPS_KEY, JSON.stringify(raw));
  await assert.rejects(
    simApps.submit(savedSim.id, { name: "Ada", email: "ada@example.com" }),
    /This form's event was deleted; pick another in its Settings/,
  );
});

test("DeleteDialogView renders a native modal dialog with Cancel initially focused (#158)", () => {
  const html = renderToStaticMarkup(
    h(DeleteDialogView, {
      name: "Workshop RSVP",
      records: 3,
      conflicts: 0,
      failed: false,
      busy: false,
      onClose: () => {},
      onConfirm: () => {},
    }),
  );
  assert.match(html, /^<dialog[^>]*aria-label="Delete Workshop RSVP"/);
  assert.match(html, /<button[^>]*data-modal-initial="true"[^>]*>Cancel<\/button>/);
  assert.ok(html.includes("Delete with 3 records"));
});

test("LatestView differentiates filtered-empty from truly-empty and exposes a keyboard Open button (#159, #162)", () => {
  const emptyApp = makeApp({ records: 0 });
  const trulyEmptyHtml = renderToStaticMarkup(
    h(LatestView, {
      app: emptyApp,
      records: [],
      filtered: false,
      onClearFilters: () => {},
      onOpenRecord: () => {},
      onOpenRun: () => {},
    }),
  );
  assert.ok(trulyEmptyHtml.includes("No records yet. Use Try it to add one."));

  const filteredEmptyHtml = renderToStaticMarkup(
    h(LatestView, {
      app: makeApp({ records: 1 }),
      records: [],
      filtered: true,
      onClearFilters: () => {},
      onOpenRecord: () => {},
      onOpenRun: () => {},
    }),
  );
  assert.ok(filteredEmptyHtml.includes("No records match these filters."));
  assert.ok(filteredEmptyHtml.includes(">Clear<"));
  assert.ok(!filteredEmptyHtml.includes("Use Try it to add one."));

  const populatedHtml = renderToStaticMarkup(
    h(LatestView, {
      app: makeApp({ records: 1 }),
      records: [
        {
          id: "rec-1",
          appId: "app-1",
          revision: 1,
          values: { name: "Ada", email: "ada@example.com" },
          source: "page",
          sourceRun: null,
          confirmation: "WORK-7K3QX",
          eventId: null,
          status: null,
          reason: null,
          seats: 0,
          createdAt: Date.now(),
        },
      ],
      filtered: false,
      onClearFilters: () => {},
      onOpenRecord: () => {},
      onOpenRun: () => {},
    }),
  );
  assert.match(populatedHtml, /<button[^>]*class="overview-open"[^>]*aria-label="Open WORK-7K3QX in Records"[^>]*>WORK-7K3QX<\/button>/);
});

test("required Choice and Multiple choice fields flag empty options and block saving (#172)", async () => {
  const emptyChoice = { label: "Meal", name: "meal", type: "select", required: true, options: "  \n " };
  assert.equal(fieldChoiceError(emptyChoice), "Add at least one choice for a required field.");
  assert.equal(fieldChoiceError({ ...emptyChoice, required: false }), null);
  assert.equal(fieldChoiceError({ ...emptyChoice, options: "Fish\nVeg" }), null);
  assert.equal(validateMiniAppFields([emptyChoice]), "Add at least one choice for required field “Meal”");

  const settingsHtml = renderToStaticMarkup(
    h(FieldSettings, { index: 0, fields: [emptyChoice], onPatch: () => {}, onAction: () => {} }),
  );
  assert.ok(settingsHtml.includes("is-invalid"));
  assert.ok(settingsHtml.includes('aria-invalid="true"'));
  assert.ok(settingsHtml.includes("Add at least one choice for a required field."));

  const app = makeApp();
  const draft = {
    id: app.id,
    name: app.name,
    slug: app.slug,
    fields: [emptyChoice],
    settings: structuredClone(DEFAULT_SETTINGS),
  };
  useMiniApps.setState({ currentId: app.id, saved: app, draft, tab: "settings" });
  const saveCalls = mock.method(api, "saveMiniApp", async () => app);
  assert.equal(await useMiniApps.getState().save(), null);
  assert.equal(saveCalls.mock.callCount(), 0);
  assert.equal(useMiniApps.getState().tab, "fields");
  assert.equal(isDirty(useMiniApps.getState().draft, useMiniApps.getState().saved), true);

  await assert.rejects(
    simApps.save({
      id: null,
      name: "Meal form",
      slug: "",
      fields: [emptyChoice],
      settings: structuredClone(DEFAULT_SETTINGS),
    }),
    /Add at least one choice for required field “Meal”/,
  );
});

test("MiniAppGallery uses native modal dialog, scrolls many RSVP events without hiding footer, and preserves name on re-pick (#177, #178, #179)", () => {
  assert.deepEqual(pickGalleryTemplate("contact", "contact", "Customer callback requests"), {
    picked: "contact",
    name: "Customer callback requests",
  });
  assert.deepEqual(pickGalleryTemplate("contact", "rsvp", "Customer callback requests"), {
    picked: "rsvp",
    name: null,
  });

  const manyEvents = Array.from({ length: 18 }, (_, i) => ({
    id: `ev-${i + 1}`,
    name: `Event ${i + 1}`,
    description: "",
    location: "",
    starts: "2027-01-12T19:00",
    ends: "2027-01-12T23:00",
    timeZone: "UTC",
    allDay: false,
    startsAt: Date.UTC(2027, 0, 12, 19) + i * 86_400_000,
    endsAt: Date.UTC(2027, 0, 12, 23) + i * 86_400_000,
    quota: 50,
    seatsBy: null,
    opens: null,
    closes: null,
    opensAt: null,
    closesAt: null,
    closed: false,
    seatsTaken: 0,
    seatsLeft: 50,
    open: true,
    records: 0,
    createdAt: 1,
    updatedAt: 1,
  }));

  const html = renderToStaticMarkup(
    h(MiniAppGalleryView, {
      yours: [],
      events: manyEvents,
      picked: "rsvp",
      name: null,
      eventIds: [],
      eventId: null,
      busy: false,
      onClose: () => {},
      onPick: () => {},
      onNameChange: () => {},
      onToggleEvent: () => {},
      onEventChange: () => {},
      onCreate: () => {},
      onRenameTemplate: async () => {},
      onDeleteTemplate: async () => {},
    }),
  );
  assert.match(html, /^<dialog[^>]*aria-label="New mini app"/);
  assert.ok(html.includes('data-gallery-events-list="true"'));
  assert.ok(html.includes("max-h-36"));
  assert.ok(html.includes("overflow-y-auto"));
  assert.ok(html.includes("Create from RSVP"));
  assert.ok(html.includes(">Cancel<"));
});

test("RecordsEmptyView shows a persistent load error and Retry until loading succeeds (#182)", () => {
  const errHtml = renderToStaticMarkup(
    h(RecordsEmptyView, {
      loading: false,
      hasLoaded: false,
      error: "503 Service Unavailable",
      retrying: false,
      filtered: false,
      onRetry: () => {},
    }),
  );
  assert.ok(errHtml.includes("Couldn&#x27;t load records."));
  assert.ok(errHtml.includes("503 Service Unavailable"));
  assert.ok(errHtml.includes(">Retry<"));
  assert.ok(!errHtml.includes("No records yet. Use Try it to add one."));

  const retryingHtml = renderToStaticMarkup(
    h(RecordsEmptyView, {
      loading: true,
      hasLoaded: false,
      error: "503 Service Unavailable",
      retrying: true,
      filtered: false,
      onRetry: () => {},
    }),
  );
  assert.ok(retryingHtml.includes("disabled"));
  assert.ok(retryingHtml.includes(">Retrying…<"));

  const emptyHtml = renderToStaticMarkup(
    h(RecordsEmptyView, {
      loading: false,
      hasLoaded: true,
      error: null,
      retrying: false,
      filtered: false,
      onRetry: () => {},
    }),
  );
  assert.ok(emptyHtml.includes("No records yet. Use Try it to add one."));
});
