# Google restricted-scope verification for Gmail

**Connect Gmail** ([EMAIL-CONNECTOR-PLAN.md](EMAIL-CONNECTOR-PLAN.md), Phase 6) asks for `gmail.metadata` by default, and for `gmail.readonly` when the user turns on **Also read message text**. Google lists both as **restricted** scopes. An app that requests them can't be offered to the public until Google verifies it. Until then, only the test users listed on the Cloud project can sign in, up to 100, and their grants expire after 7 days.

**Status:** nothing has been submitted. This page lists what the submission needs, so the work can start before public availability is promised. [Google's guide](https://support.google.com/cloud/answer/13464321) · [Restricted scope verification](https://developers.google.com/workspace/gmail/api/auth/scopes)

## 1. Google Cloud project and OAuth client

- [ ] Create a production Cloud project owned by the publisher's organization, not a personal account. Turn on the Gmail API.
- [ ] Create an OAuth client of type **Desktop app**. Its ID ships as `MINICODER_GOOGLE_CLIENT_ID` (and its secret as `MINICODER_GOOGLE_CLIENT_SECRET`), so users don't type their own. Google treats a Desktop app's secret as not confidential. MiniCoder uses PKCE and the loopback redirect `http://127.0.0.1:<port>/`.
- [ ] Verify ownership of the app's domain in Search Console. The homepage, privacy policy and terms must be on that domain.

## 2. OAuth consent screen

- [ ] App name and logo that match the product, a support email, and developer contacts.
- [ ] Authorized domain: the verified domain above.
- [ ] Links to the homepage, privacy policy and terms of service.
- [ ] Scopes: exactly `https://www.googleapis.com/auth/gmail.metadata` and `https://www.googleapis.com/auth/gmail.readonly`. No send, modify, compose, labels or full-mail scopes. The app refuses a grant that includes any other scope.
- [ ] Publishing status moves from **Testing** to **In production** only when verification is under way.

## 3. Privacy policy

The policy must be public, on the verified domain, and say plainly:

- [ ] What Gmail data is read: message metadata (labels, sender, subject, time, thread), and message text only when the user turns on **What needs a reply?** for a connection.
- [ ] Where it goes. It's processed on the user's own computer. Message text goes only to the AI model the user chose for the routine. History keeps marks and quotes of at most 200 characters, never bodies. Nothing goes to the publisher's servers.
- [ ] How long it's kept, and how to delete it: delete the routine or the connection, or revoke access in the Google account.
- [ ] The [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy) statement, including the **Limited Use** requirements: no transfer except to provide the feature, no ads, no human reading except with consent, for security, or as the law requires. Also how Workspace data is used with AI models: not to train general models.

## 4. Scope justification

One paragraph per scope in the verification form, tied to a user-facing feature:

- [ ] **gmail.metadata:** "Read Gmail label" lists one label's recent threads (sender, subject, time, link) in a scheduled digest the user sets up. It's the narrowest scope that lists messages by label and follows history (`history.list`) to catch up after sleep.
- [ ] **gmail.readonly:** only when the user opts in to "What needs a reply?". Message text of the threads in the bound label is classified by the user's chosen model to mark which may need a reply. Metadata alone can't show what a message asks. Requested alone, never alongside metadata.
- [ ] Why narrower scopes aren't enough, and that no sending or modifying is possible. Sending is a separate, later phase (Phase 5) that would need its own review.

## 5. Demo video

An unlisted YouTube video, a few minutes long, in English, that shows:

- [ ] The full sign-in: **Settings → Connections → Connect Gmail**, the consent screen with the app name and the **client ID visible in the browser's address bar**, and the scopes being granted.
- [ ] Each scope in use. Pick a label and preview the digest (metadata). Turn on **What needs a reply?**, reconnect with message text, run the routine, and show the Inbox item with its quote and the **Open in Gmail** link (readonly).
- [ ] Where data is stored (on the computer), what History keeps (no bodies), and how to disconnect and revoke.
- The PR's walkthrough (`docs/media/email-phase-6-*`) uses the local stand-in and can't be submitted. Record the real flow against the production client.

## 6. Security assessment (restricted scopes)

Apps that store or send restricted-scope data off the user's device need an annual third-party assessment. Google's current program is the CASA assessment, done by an authorized lab and paid for by the developer.

- [ ] Confirm with Google whether MiniCoder's design needs it. Data stays on the user's machine, except message text the user sends to the AI provider they chose. Google decides this during review; plan for the assessment either way.
- [ ] If it's required, pick an authorized assessor, fix the findings, and renew every 12 months.
- [ ] Have ready: a data-flow diagram (the sign-in, the keychain, the local SQLite store, Gmail API calls, the model call); token storage (OS keychain, refreshes serialized, tokens kept out of logs); and the host allowlist for the connection (`oauth2.googleapis.com`, `gmail.googleapis.com`).

## 7. After approval

- [ ] Ship the production client ID in release builds, and keep test projects separate.
- [ ] Re-verify when scopes, the app name or the domain change, and each year for the assessment.
