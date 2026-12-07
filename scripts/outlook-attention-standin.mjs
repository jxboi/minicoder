// A read-only, loopback-only OAuth and Graph fixture for the Notion digest recipe.
import { createServer } from "node:http";

const port = Number(process.env.PORT ?? 8791);
const base = `http://127.0.0.1:${port}`;
const account = "sample@example.test";
const folder = { id: "synthetic-inbox", displayName: "Synthetic Inbox", childFolderCount: 0 };
const requests = [];
const received = new Date().toISOString();
const messages = [
  ["sample-urgent", "Release checklist needs a decision", "Sample Alex"],
  ["sample-review", "Review the accessibility checklist", "Sample Casey"],
].map(([id, subject, name]) => ({
  id, conversationId: id, subject, receivedDateTime: received, isRead: false,
  from: { emailAddress: { name, address: account } },
  webLink: `https://example.test/mail/${id}`,
}));

createServer((req, res) => {
  const url = new URL(req.url, base);
  const path = url.pathname;
  requests.push(`${req.method} ${path}`);
  const send = (status, value) => {
    res.writeHead(status, { "content-type": "application/json" });
    res.end(JSON.stringify(value));
  };
  if (req.method === "GET" && path === "/_standin/requests") return send(200, requests);
  if (req.method === "GET" && path === "/common/oauth2/v2.0/authorize") {
    const redirect = new URL(url.searchParams.get("redirect_uri"));
    if (redirect.protocol !== "http:" || redirect.hostname !== "localhost")
      return send(400, { error: "Expected a loopback OAuth callback" });
    redirect.searchParams.set("code", "synthetic-code");
    redirect.searchParams.set("state", url.searchParams.get("state"));
    res.writeHead(302, { location: redirect.href });
    return res.end();
  }
  if (req.method === "POST" && path === "/common/oauth2/v2.0/token")
    return send(200, {
      access_token: "synthetic-access", refresh_token: "synthetic-refresh", expires_in: 3600,
      scope: "User.Read Mail.ReadBasic",
    });
  if (req.method !== "GET" || req.headers.authorization !== "Bearer synthetic-access")
    return send(403, { error: { message: "Synthetic Graph accepts authenticated reads only" } });
  if (path === "/v1.0/me") return send(200, { mail: account, userPrincipalName: account });
  if (path === "/v1.0/me/mailFolders/inbox") return send(200, folder);
  if (path === "/v1.0/me/mailFolders") return send(200, { value: [folder] });
  if (path === "/v1.0/me/mailFolders/synthetic-inbox/messages") return send(200, { value: messages });
  return send(404, { error: { message: "Unknown synthetic Graph path" } });
}).listen(port, "127.0.0.1", () => console.log(`Synthetic Outlook at ${base}`));
