// A loopback-only stand-in for Microsoft sign-in, Graph mail and a local
// model, for demos and screenshots of approved sending
// (docs/EMAIL-CONNECTOR-PLAN.md, Phase 5). Never real mail: every address
// is under example.test, and sends are only recorded.
//
//   PORT=8792 node scripts/outlook-send-standin.mjs
//   MINICODER_MICROSOFT_LOGIN=http://127.0.0.1:8792/common \
//   MINICODER_GRAPH_API=http://127.0.0.1:8792/v1.0 \
//   MINICODER_MICROSOFT_CLIENT_ID=standin-client pnpm dev:ui -- --memory
//
// It serves:
// - sign-in (`/common/oauth2/v2.0/authorize` and `/token`), granting what
//   was asked for, so Mail.Send only with **Also send mail**;
// - one folder, Customer Support, with three customer questions and their
//   text (Mail.Read);
// - `POST /me/messages/{id}/reply` and `/me/sendMail` (Mail.Send only),
//   recorded and put in Sent Items; `GET /_standin/sent` lists them;
// - Ollama's `/api/chat` and `/api/show`, answering the reply check with
//   one pick per question (set the Ollama URL to this server).
import { createServer } from "node:http";

const port = Number(process.env.PORT ?? 8792);
const base = `http://127.0.0.1:${port}`;
const account = "sam@support.example.test";
const folder = { id: "AAMkCustomerSupport", displayName: "Customer Support", childFolderCount: 0 };
const ago = (minutes) => new Date(Date.now() - minutes * 60_000).toISOString().replace(/\.\d+Z$/, "Z");
const messages = [
  ["m-acme", "conv-acme", "Will the export fix ship before Friday?", "Priya Shah", "priya@acme.example.test", 35,
    "Hi Sam, will the export fix ship before Friday? We have a board report due.",
    "Acme asks whether the export fix ships before Friday.", "will the export fix ship before Friday?"],
  ["m-globex", "conv-globex", "Invoice address for December", "Dana Park", "dana@globex.example.test", 80,
    "Could you change the invoice address to our new office from December?",
    "Globex asks to change the invoice address from December.", "change the invoice address to our new office"],
  ["m-initech", "conv-initech", "Refund for order 1182", "Lee Wong", "lee@initech.example.test", 140,
    "Hello, can I get a refund for order 1182? It arrived damaged.",
    "Initech asks for a refund on order 1182.", "can I get a refund for order 1182?"],
].map(([id, conversationId, subject, name, address, minutes, text, question, quote]) => ({
  item: {
    id, conversationId, subject, isRead: false, receivedDateTime: ago(minutes),
    from: { emailAddress: { name, address } },
    webLink: `https://outlook.office365.com/owa/?ItemID=${id}&exvsurl=1`,
  },
  text, question, quote,
}));

const codes = new Map();
const tokens = new Map();
const sent = [];
const sentItems = [];
let issued = 0;
/** Sends to throttle next (429), for demos of waiting. */
let throttle = Number(process.env.THROTTLE_SENDS ?? 0);

const read = (req) =>
  new Promise((done) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => done(body));
  });

createServer(async (req, res) => {
  const url = new URL(req.url, base);
  const path = url.pathname;
  const body = await read(req);
  const send = (status, value, headers = {}) => {
    res.writeHead(status, { "content-type": "application/json", ...headers });
    res.end(value === undefined ? "" : JSON.stringify(value));
  };
  if (path === "/_standin/sent") return send(200, sent);
  if (path === "/_standin/throttle") {
    throttle = Number(url.searchParams.get("n") ?? 1);
    return send(200, { throttle });
  }

  // Sign-in.
  if (path === "/common/oauth2/v2.0/authorize") {
    const redirect = new URL(url.searchParams.get("redirect_uri"));
    if (redirect.protocol !== "http:" || redirect.hostname !== "localhost")
      return send(400, { error: "Expected a loopback OAuth callback" });
    const code = `code-${codes.size + 1}`;
    codes.set(code, url.searchParams.get("scope") ?? "");
    redirect.searchParams.set("code", code);
    redirect.searchParams.set("state", url.searchParams.get("state"));
    res.writeHead(302, { location: redirect.href });
    return res.end();
  }
  if (path === "/common/oauth2/v2.0/token") {
    const p = new URLSearchParams(body);
    const asked = p.get("grant_type") === "authorization_code" ? codes.get(p.get("code")) : tokens.get(p.get("refresh_token"));
    if (asked === undefined) return send(400, { error: "invalid_grant", error_description: "Unknown grant." });
    const scope = asked.split(/\s+/).filter((s) => s && s !== "offline_access").join(" ");
    issued += 1;
    const [at, rt] = [`at-${issued}`, `rt-${issued}`];
    tokens.set(at, scope);
    tokens.set(rt, scope);
    return send(200, { access_token: at, refresh_token: rt, expires_in: 3600, scope });
  }

  // The local model (Ollama's API).
  if (path === "/api/show") return send(200, { model_info: { "llama.context_length": 32768 } });
  if (path === "/api/chat") {
    const prompt = JSON.stringify(JSON.parse(body || "{}").messages ?? []);
    const items = messages
      .filter((m) => prompt.includes(m.item.id))
      .map((m) => ({ messageId: m.item.id, question: m.question, quote: m.quote }));
    res.writeHead(200, { "content-type": "application/x-ndjson" });
    res.write(JSON.stringify({ model: "llama3.2", message: { role: "assistant", content: JSON.stringify({ items }) }, done: false }) + "\n");
    return res.end(JSON.stringify({ model: "llama3.2", message: { role: "assistant", content: "" }, done: true, prompt_eval_count: 900, eval_count: 120 }) + "\n");
  }

  // Graph.
  const token = (req.headers.authorization ?? "").replace(/^Bearer /, "");
  const scope = tokens.get(token);
  if (scope === undefined) return send(401, { error: { code: "InvalidAuthenticationToken", message: "Access token is empty." } });
  const has = (s) => scope.split(" ").includes(s);
  if (path === "/v1.0/me") return send(200, { mail: account, userPrincipalName: account, displayName: "Sam (sample)" });
  if (path === "/v1.0/me/mailFolders/inbox")
    return send(200, { id: "AAMkInbox", displayName: "Inbox", childFolderCount: 1 });
  if (path === "/v1.0/me/mailFolders")
    return send(200, { value: [{ id: "AAMkInbox", displayName: "Inbox", childFolderCount: 1 }, { id: "AAMkSent", displayName: "Sent Items", childFolderCount: 0 }] });
  if (path === "/v1.0/me/mailFolders/AAMkInbox/childFolders") return send(200, { value: [folder] });
  if (path === `/v1.0/me/mailFolders/${folder.id}/messages`) return send(200, { value: messages.map((m) => m.item) });
  const one = path.match(new RegExp(`^/v1\\.0/me/mailFolders/${folder.id}/messages/([^/]+)$`));
  if (one) {
    if (!has("Mail.Read")) return send(403, { error: { code: "ErrorAccessDenied", message: "Access is denied." } });
    const m = messages.find((m) => m.item.id === one[1]);
    return m ? send(200, { id: m.item.id, uniqueBody: { contentType: "text", content: m.text } }) : send(404, { error: { code: "ErrorItemNotFound" } });
  }
  if (path === "/v1.0/me/mailFolders/sentitems/messages") {
    const since = (url.searchParams.get("$filter") ?? "").replace("sentDateTime ge ", "");
    return send(200, { value: sentItems.filter((m) => m.sentDateTime >= since).reverse() });
  }
  const replying = path.match(/^\/v1\.0\/me\/messages\/([^/]+)\/reply$/);
  if (req.method === "POST" && (replying || path === "/v1.0/me/sendMail")) {
    if (!has("Mail.Send")) return send(403, { error: { code: "ErrorAccessDenied", message: "Access is denied." } });
    if (replying && !messages.some((m) => m.item.id === replying[1])) return send(404, { error: { code: "ErrorItemNotFound" } });
    if (throttle > 0) {
      throttle -= 1;
      return send(429, { error: { code: "ApplicationThrottled", message: "Over the sending limit." } }, { "retry-after": "5" });
    }
    const message = JSON.parse(body).message;
    sent.push({ path, at: new Date().toISOString(), message });
    sentItems.push({
      id: `sent-${sent.length}`, subject: message.subject, toRecipients: message.toRecipients,
      sentDateTime: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
      webLink: `https://outlook.office365.com/owa/?ItemID=sent-${sent.length}&exvsurl=1`,
    });
    return send(202, undefined, { "request-id": `standin-${sent.length}`, date: new Date().toUTCString() });
  }
  return send(404, { error: { code: "NotFound", message: `${req.method} ${path}` } });
}).listen(port, "127.0.0.1", () => console.log(`Outlook send stand-in on ${base}`));
