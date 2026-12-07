#!/usr/bin/env node
// A local stand-in for Notion's API, for demos of **Read Notion database**
// (docs/NOTION-CONNECTOR-PLAN.md, Phase 1) without a Notion workspace.
//
//   node scripts/notion-standin.mjs            # listens on 127.0.0.1:8790
//   MINICODER_NOTION_API=http://127.0.0.1:8790/v1 pnpm dev:ui -- --memory
//
// Token: `ntn_demo_token` (anything else is refused with 401). Workspace
// "Acme" has two databases; only "Customer Feedback" starts shared with the
// integration. To demo an unshared database:
//
//   curl -X POST 'http://127.0.0.1:8790/_standin/unshare?id=<data source id>'
//   curl -X POST 'http://127.0.0.1:8790/_standin/share?id=<data source id>'
//
// Pages keep their state between requests, so **Catch up since the last
// run** (Phase 2) has something to catch up on. Between runs:
//
//   curl -X POST '…/_standin/edit?n=5&prop=Status&value=Urgent'   # one property
//   curl -X POST '…/_standin/body?n=4'                            # body only
//   curl -X POST '…/_standin/add?title=Refunds%20take%20weeks&status=New&due=1'
//   curl -X POST '…/_standin/archive?n=6'                         # or /trash
//   curl -X POST '…/_standin/rename?from=Status&to=Stage'         # a property
//   curl '…/_standin/pages'                                       # what's there
//
// **Flag when…** rules (Phase 3) read Status and Area (with their options)
// and the Due date. To move a due date, in days from today:
//
//   curl -X POST '…/_standin/edit?n=4&prop=Due&value=2'           # due in 2 days
//
// `n` is the page's number (the last digits of its id).

import http from "node:http";

const PORT = Number(process.env.PORT ?? 8790);
import { randomUUID } from "node:crypto";

const TOKEN = process.env.NOTION_STANDIN_TOKEN ?? "ntn_demo_token";
const WORKSPACE = { id: "6b1c5e7a-2d4f-4b8e-9c1a-7e3f5d2b9a10", name: "Acme" };
const FEEDBACK = "2f1e9c4a-0b7d-4c1e-9a55-3d2b8e6f7a10";
const ROADMAP = "7c3d1b2a-4e5f-4a6b-8c7d-9e0f1a2b3c4d";

const sources = {
  [FEEDBACK]: { name: "Customer Feedback", database: "Customer Feedback" },
  [ROADMAP]: { name: "Roadmap", database: "Roadmap" },
};
const shared = new Set([FEEDBACK]);

const ago = (minutes) => new Date(Date.now() - minutes * 60_000).toISOString();
const text = (s) => (s ? [{ type: "text", plain_text: s, text: { content: s } }] : []);

// The data sources' properties: name → id and type. Pages key their
// properties by name, as Notion does; renaming one renames it everywhere.
const schemas = {
  [FEEDBACK]: [
    ["Name", "title", "title"],
    ["Status", "st", "status"],
    ["Area", "ar", "select"],
    ["Tags", "tg", "multi_select"],
    ["Votes", "vo", "number"],
    ["Owner", "ow", "people"],
    ["Follow up", "fu", "checkbox"],
    ["Due", "du", "date"],
  ],
  [ROADMAP]: [
    ["Name", "title", "title"],
    ["Status", "st", "status"],
  ],
};

// A status's and select's options, as the data source's schema lists them.
const OPTIONS = {
  st: ["New", "Planned", "In progress", "Blocked", "Urgent", "Done"],
  ar: ["Billing", "Reports", "Design", "Search", "Growth"],
};

/** A day `n` days from today, as Notion writes a date without a time. */
const inDays = (n) => {
  const d = new Date();
  d.setDate(d.getDate() + Number(n));
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
};

const nameOf = (source, id) => schemas[source].find((p) => p[1] === id)?.[0] ?? id;
const pageId = (n) => `a1111111-0000-4000-8000-${String(n).padStart(12, "0")}`;

function page(n, source, title, status, area, tags, votes, owner, minutes, due = null) {
  const id = pageId(n);
  const props = {
    title: { id: "title", type: "title", title: text(title) },
    st: { id: "st", type: "status", status: { name: status } },
    ar: { id: "ar", type: "select", select: area ? { name: area } : null },
    tg: { id: "tg", type: "multi_select", multi_select: tags.map((name) => ({ name })) },
    vo: { id: "vo", type: "number", number: votes },
    ow: { id: "ow", type: "people", people: owner ? [{ object: "user", id: "u-" + owner, name: owner }] : [] },
    fu: { id: "fu", type: "checkbox", checkbox: status === "Urgent" },
    du: { id: "du", type: "date", date: due == null ? null : { start: inDays(due), end: null, time_zone: null } },
  };
  return {
    object: "page",
    id,
    n,
    url: `https://www.notion.so/${title ? title.replace(/\W+/g, "-") + "-" : ""}${id.replaceAll("-", "")}`,
    last_edited_time: ago(minutes),
    archived: false,
    in_trash: false,
    parent: { type: "data_source_id", data_source_id: source },
    props: Object.fromEntries(Object.entries(props).filter(([pid]) => schemas[source].some((p) => p[1] === pid))),
  };
}

/** A page as Notion sends it: properties keyed by their current names. */
function wire(p) {
  const source = p.parent.data_source_id;
  const { n: _n, props, ...rest } = p;
  return { ...rest, properties: Object.fromEntries(Object.entries(props).map(([pid, v]) => [nameOf(source, pid), v])) };
}

function initial(source) {
  if (source === FEEDBACK)
    return [
      page(1, FEEDBACK, "Checkout fails on Safari 18", "Urgent", "Billing", ["bug", "web"], 14, "Priya", 12),
      page(2, FEEDBACK, "Invoices show the wrong currency", "Urgent", "Billing", ["bug"], 9, "Sam", 48),
      page(3, FEEDBACK, "", "New", null, [], 1, null, 95),
      page(4, FEEDBACK, "Export reports to CSV", "Planned", "Reports", ["feature"], 22, "Ada", 180, 9),
      page(5, FEEDBACK, "Dark mode for the dashboard", "New", "Design", ["feature", "ui"], 31, null, 320),
      page(6, FEEDBACK, "Slow search with 10k rows", "In progress", "Search", ["perf"], 7, "Lee", 600, 5),
      page(7, FEEDBACK, "Old: onboarding email typo", "Done", "Growth", [], 2, "Sam", 60 * 24 * 12),
    ];
  return [page(50, ROADMAP, "Q1 launch", "Planned", null, [], 0, null, 30)];
}

const store = { [FEEDBACK]: initial(FEEDBACK), [ROADMAP]: initial(ROADMAP) };
const find = (n) => store[FEEDBACK].concat(store[ROADMAP]).find((p) => p.n === Number(n));
const touch = (p) => (p.last_edited_time = new Date().toISOString());

/** Sets one property, by name, from a plain value. */
function setProperty(p, name, value) {
  const source = p.parent.data_source_id;
  const pid = schemas[source].find((x) => x[0] === name)?.[1];
  const v = p.props[pid];
  if (!v) return false;
  if (v.type === "title") v.title = text(value);
  else if (v.type === "status") v.status = { name: value };
  else if (v.type === "select") v.select = value ? { name: value } : null;
  else if (v.type === "multi_select") v.multi_select = value ? value.split(",").map((name) => ({ name: name.trim() })) : [];
  else if (v.type === "number") v.number = Number(value);
  else if (v.type === "checkbox") v.checkbox = value === "true";
  else if (v.type === "people") v.people = value ? [{ object: "user", id: "u-" + value, name: value }] : [];
  else if (v.type === "date") v.date = value === "" ? null : { start: /^-?\d+$/.test(value) ? inDays(value) : value, end: null, time_zone: null };
  if (v.type === "status") p.props.fu && (p.props.fu.checkbox = value === "Urgent");
  touch(p);
  return true;
}

// One private parent for the write demonstrations.
const parentPage = "5ce2251e-c831-4878-9df0-885c5888197c";
const pageKey = (id) => id?.replaceAll("-", "");
const created = new Map();
const blocks = new Map();
const writes = [];
let allowWrites = true;
let loseResponse = false;

function readPage(id) {
  if (pageKey(id) === pageKey(parentPage)) {
    return {
      object: "page", id: parentPage, last_edited_time: "2025-09-03T00:00:00.000Z",
      parent: { type: "workspace", workspace: true },
      properties: { title: { type: "title", title: text("Private digest archive") } },
    };
  }
  const row = Object.entries(store).filter(([source]) => shared.has(source))
    .flatMap(([, rows]) => rows).map(wire).find((row) => pageKey(row.id) === pageKey(id));
  const entry = created.get(pageKey(id));
  return row ?? (entry && (!entry.parent.data_source_id || shared.has(entry.parent.data_source_id)) ? entry : null);
}

function deliverWrite(req, res, path, body) {
  const pageRoute = path.match(/^\/v1\/pages\/([0-9a-f-]+)$/);
  const childrenRoute = path.match(/^\/v1\/blocks\/([0-9a-f-]+)\/children$/);
  const creating = req.method === "POST" && path === "/v1/pages";
  if (!creating && !(req.method === "PATCH" && (pageRoute || childrenRoute))) return false;
  writes.push({ method: req.method, path, body });
  if (!allowWrites) {
    error(res, 403, "restricted_resource", "The synthetic token lacks write permission");
    return true;
  }
  const target = creating ? body.parent?.page_id : (pageRoute ?? childrenRoute)[1];
  const source = [...shared].find((id) => pageKey(id) === pageKey(body.parent?.data_source_id));
  if (!(source || readPage(target))) {
    error(res, 404, "object_not_found", "The synthetic target is not shared");
    return true;
  }
  let result;
  if (creating) {
    const id = randomUUID();
    result = { object: "page", id, last_edited_time: ago(0), properties: body.properties,
      parent: source ? { type: "data_source_id", data_source_id: source } : { type: "page_id", page_id: target } };
    created.set(pageKey(id), result);
    blocks.set(pageKey(id), body.children ?? []);
  } else if (childrenRoute) {
    const items = [...(blocks.get(pageKey(target)) ?? []), ...body.children];
    blocks.set(pageKey(target), items);
    const row = Object.values(store).flat().find((p) => pageKey(wire(p).id) === pageKey(target));
    if (row) touch(row);
    else if (created.has(pageKey(target))) created.get(pageKey(target)).last_edited_time = ago(0);
    result = { object: "list", results: body.children };
  } else {
    result = readPage(target);
    const row = Object.values(store).flat().find((p) => pageKey(wire(p).id) === pageKey(target));
    for (const [name, property] of Object.entries(body.properties)) {
      const type = result.properties[name]?.type;
      if (!type || !(type in property)) {
        error(res, 400, "validation_error", "The synthetic property type does not match");
        return true;
      }
      if (row) {
        const value = type === "status" ? property.status.name : property[type].map((part) => part.text.content).join("");
        setProperty(row, name, value);
      } else {
        result.properties[name][type] = property[type];
        result.last_edited_time = ago(0);
      }
    }
    result = readPage(target);
  }
  if (loseResponse) {
    loseResponse = false;
    req.socket.destroy();
    return true;
  }
  send(res, 200, result);
  return true;
}

/** The stand-in's test controls, under /_standin/. */
function control(path, q) {
  const source = q.get("source") ?? FEEDBACK;
  const p = q.get("n") ? find(q.get("n")) : null;
  switch (path) {
    case "/_standin/writes":
      return { requests: writes, created: [...created.values()] };
    case "/_standin/write-permission":
      allowWrites = q.get("enabled") === "true";
      return { allowWrites };
    case "/_standin/drop-write-response":
      loseResponse = true;
      return { loseResponse };
    case "/_standin/unshare":
      shared.delete(q.get("id") ?? FEEDBACK);
      return { shared: [...shared] };
    case "/_standin/share":
      shared.add(q.get("id") ?? FEEDBACK);
      return { shared: [...shared] };
    case "/_standin/edit":
      if (!p || !setProperty(p, q.get("prop") ?? "Status", q.get("value") ?? "")) return { error: "no such page or property" };
      return wire(p);
    case "/_standin/body":
      if (!p) return { error: "no such page" };
      touch(p);
      return wire(p);
    case "/_standin/archive":
    case "/_standin/trash":
      if (!p) return { error: "no such page" };
      p[path.endsWith("archive") ? "archived" : "in_trash"] = true;
      touch(p);
      return wire(p);
    case "/_standin/restore":
      if (!p) return { error: "no such page" };
      p.archived = p.in_trash = false;
      touch(p);
      return wire(p);
    case "/_standin/add": {
      const n = Math.max(...store[source].map((x) => x.n)) + 1;
      const due = q.get("due");
      const added = page(n, source, q.get("title") ?? "New entry", q.get("status") ?? "New", q.get("area"), [], 1, q.get("owner"), 0, due == null ? null : Number(due));
      store[source].push(added);
      return wire(added);
    }
    case "/_standin/rename": {
      const prop = schemas[source].find((x) => x[0] === q.get("from"));
      if (!prop || !q.get("to")) return { error: "no such property" };
      prop[0] = q.get("to");
      return { properties: schemas[source].map((x) => x[0]) };
    }
    case "/_standin/pages":
      return store[source].map(wire);
  }
  return { error: `no control ${path}` };
}

function send(res, status, body, headers = {}) {
  const json = JSON.stringify(body);
  res.writeHead(status, { "content-type": "application/json", "content-length": Buffer.byteLength(json), ...headers });
  res.end(json);
}

const error = (res, status, code, message) => send(res, status, { object: "error", status, code, message });

http
  .createServer((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      const url = new URL(req.url, "http://x");
      const path = url.pathname;
      console.log(`${req.method} ${path}`);
      if (path.startsWith("/_standin/")) {
        const result = control(path, url.searchParams);
        return send(res, result.error ? 404 : 200, result);
      }
      if (req.headers["notion-version"] !== "2025-09-03")
        return error(res, 400, "missing_version", "Notion-Version header failed validation");
      if (req.headers.authorization !== `Bearer ${TOKEN}`) return error(res, 401, "unauthorized", "API token is invalid.");
      const b = body ? JSON.parse(body) : {};
      if (req.method === "GET" && path === "/v1/users/me")
        return send(res, 200, {
          object: "user",
          id: "bot-minicoder",
          type: "bot",
          name: "MiniCoder",
          bot: { owner: { type: "workspace", workspace: true }, workspace_name: WORKSPACE.name, workspace_id: WORKSPACE.id },
        });
      if (req.method === "POST" && path === "/v1/search") {
        const results = [...shared].map((id) => ({
          object: "data_source",
          id,
          title: text(sources[id].name),
          database_parent: { title: text(sources[id].database) },
        }));
        return send(res, 200, { object: "list", results, has_more: false, next_cursor: null });
      }
      if (deliverWrite(req, res, path, b)) return;
      const getPage = path.match(/^\/v1\/pages\/([0-9a-f-]+)$/);
      if (req.method === "GET" && getPage) {
        const p = readPage(getPage[1]);
        return p ? send(res, 200, p) : error(res, 404, "object_not_found", "The synthetic page is not shared");
      }
      const getChildren = path.match(/^\/v1\/blocks\/([0-9a-f-]+)\/children$/);
      if (req.method === "GET" && getChildren) {
        const id = pageKey(getChildren[1]);
        if (!readPage(id)) return error(res, 404, "object_not_found", "The synthetic page is not shared");
        const own = (blocks.get(id) ?? []).map((block) => ({
          ...block, paragraph: { rich_text: block.paragraph.rich_text.map((part) => ({ ...part, plain_text: part.text.content })) },
        }));
        const children = [...created.values()].filter((p) => pageKey(p.parent.page_id) === id)
          .map((p) => ({ object: "block", type: "child_page", id: p.id }));
        return send(res, 200, { object: "list", results: [...own, ...children].slice(0, Number(url.searchParams.get("page_size") ?? 100)) });
      }
      const dsId = (id) => Object.keys(sources).find((known) => pageKey(known) === pageKey(id));
      const ds = dsId(path.match(/^\/v1\/data_sources\/([0-9a-f-]+)$/)?.[1]);
      if (req.method === "GET" && ds) {
        if (!shared.has(ds)) return error(res, 404, "object_not_found", `Could not find data_source with ID: ${ds}.`);
        const properties = Object.fromEntries(
          schemas[ds].map(([name, id, type]) => [
            name,
            { id, name, type, [type]: OPTIONS[id] ? { options: OPTIONS[id].map((o, i) => ({ id: `${id}-${i}`, name: o })) } : {} },
          ]),
        );
        return send(res, 200, { object: "data_source", id: ds, title: text(sources[ds].name), properties });
      }
      const m = dsId(path.match(/^\/v1\/data_sources\/([0-9a-f-]+)\/query$/)?.[1]);
      if (req.method === "POST" && m) {
        if (!shared.has(m))
          return error(
            res,
            404,
            "object_not_found",
            `Could not find data_source with ID: ${m}. Make sure the relevant pages and databases are shared with your integration.`,
          );
        const since = b.filter?.last_edited_time?.on_or_after ?? "";
        // Notion's query leaves out archived and trashed pages.
        if (b.sorts?.some((sort) => sort.timestamp === "created_time")) {
          const entries = [...created.values()].reverse().filter((p) => p.parent.data_source_id === m);
          return send(res, 200, { object: "list", results: entries.slice(0, b.page_size ?? 10) });
        }
        const rows = store[m]
          .filter((p) => !p.archived && !p.in_trash && p.last_edited_time >= since)
          .sort((x, y) => y.last_edited_time.localeCompare(x.last_edited_time))
          .map(wire);
        // Three rows a page, so reads follow the cursor.
        const start = Number((b.start_cursor ?? "at-0").slice(3)) || 0;
        const end = Math.min(start + 3, rows.length);
        const more = end < rows.length;
        return send(res, 200, { object: "list", results: rows.slice(start, end), has_more: more, next_cursor: more ? `at-${end}` : null });
      }
      error(res, 404, "object_not_found", `No route for ${req.method} ${path}`);
    });
  })
  .listen(PORT, "127.0.0.1", () => {
    console.log(`Notion stand-in on http://127.0.0.1:${PORT}/v1 (token ${TOKEN})`);
  });
