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

import http from "node:http";

const PORT = Number(process.env.PORT ?? 8790);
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

function page(n, source, title, status, area, tags, votes, owner, minutes) {
  const id = `a1111111-0000-4000-8000-${String(n).padStart(12, "0")}`;
  return {
    object: "page",
    id,
    url: `https://www.notion.so/${title ? title.replace(/\W+/g, "-") + "-" : ""}${id.replaceAll("-", "")}`,
    last_edited_time: ago(minutes),
    parent: { type: "data_source_id", data_source_id: source },
    properties: {
      Name: { id: "title", type: "title", title: text(title) },
      Status: { id: "st", type: "status", status: { name: status } },
      Area: { id: "ar", type: "select", select: area ? { name: area } : null },
      Tags: { id: "tg", type: "multi_select", multi_select: tags.map((name) => ({ name })) },
      Votes: { id: "vo", type: "number", number: votes },
      Owner: { id: "ow", type: "people", people: owner ? [{ object: "user", id: "u-" + owner, name: owner }] : [] },
      "Follow up": { id: "fu", type: "checkbox", checkbox: status === "Urgent" },
    },
  };
}

function pages(source) {
  if (source === FEEDBACK)
    return [
      page(1, FEEDBACK, "Checkout fails on Safari 18", "Urgent", "Billing", ["bug", "web"], 14, "Priya", 12),
      page(2, FEEDBACK, "Invoices show the wrong currency", "Urgent", "Billing", ["bug"], 9, "Sam", 48),
      page(3, FEEDBACK, "", "New", null, [], 1, null, 95),
      page(4, FEEDBACK, "Export reports to CSV", "Planned", "Reports", ["feature"], 22, "Ada", 180),
      page(5, FEEDBACK, "Dark mode for the dashboard", "New", "Design", ["feature", "ui"], 31, null, 320),
      page(6, FEEDBACK, "Slow search with 10k rows", "In progress", "Search", ["perf"], 7, "Lee", 600),
      page(7, FEEDBACK, "Old: onboarding email typo", "Done", "Growth", [], 2, "Sam", 60 * 24 * 12),
    ];
  return [page(50, ROADMAP, "Q1 launch", "Planned", null, [], 0, null, 30)];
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
        const id = url.searchParams.get("id") ?? FEEDBACK;
        if (path === "/_standin/unshare") shared.delete(id);
        if (path === "/_standin/share") shared.add(id);
        return send(res, 200, { shared: [...shared] });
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
      const m = path.match(/^\/v1\/data_sources\/([0-9a-f-]+)\/query$/);
      if (req.method === "POST" && m) {
        if (!shared.has(m[1]))
          return error(
            res,
            404,
            "object_not_found",
            `Could not find data_source with ID: ${m[1]}. Make sure the relevant pages and databases are shared with your integration.`,
          );
        const since = b.filter?.last_edited_time?.on_or_after ?? "";
        const rows = pages(m[1])
          .filter((p) => p.last_edited_time >= since)
          .sort((x, y) => y.last_edited_time.localeCompare(x.last_edited_time));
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
