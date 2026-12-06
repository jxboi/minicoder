//! The small pages the webhook server shows people: approval links and
//! forms. Plain HTML with inline styles, no scripts.

use axum::response::{Html, IntoResponse, Response};

/// `text` safe inside HTML text and double-quoted attributes.
pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const STYLE: &str = "\
:root{color-scheme:light dark;--fg:#1d1d1f;--muted:#71717a;--line:#d4d4d8;--soft:#f4f4f5;--bg:#fff;--accent:#18181b;--on-accent:#fff;--danger:#dc2626}\
@media(prefers-color-scheme:dark){:root{--fg:#ececee;--muted:#a1a1aa;--line:#3f3f46;--soft:#27272a;--bg:#18181b;--accent:#fafafa;--on-accent:#18181b;--danger:#f87171}}\
body{font:15px/1.5 system-ui,sans-serif;max-width:34rem;margin:3rem auto;padding:0 1rem;color:var(--fg);background:var(--bg)}\
pre{white-space:pre-wrap;background:var(--soft);padding:.75rem;border-radius:8px}\
textarea,input:not([type=checkbox]),select{width:100%;box-sizing:border-box;margin:.25rem 0 .25rem;padding:.5rem;border-radius:8px;border:1px solid var(--line);font:inherit;color:inherit;background:var(--bg)}\
textarea{margin:.5rem 0 1rem}\
button{font:inherit;padding:.5rem 1rem;margin:0 .5rem .5rem 0;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:inherit;cursor:pointer}\
button:first-of-type{background:var(--accent);color:var(--on-accent);border-color:var(--accent)}\
.muted{color:var(--muted)}a{color:inherit}\
.field{margin:0 0 1.1rem}.field>label{display:block;font-weight:600;font-size:14px}\
.field .help{font-size:13px;margin:.1rem 0 0}.field .error{color:var(--danger);font-size:13px;margin:.1rem 0 0}\
.field.invalid input,.field.invalid textarea,.field.invalid select{border-color:var(--danger)}\
.check{display:flex;gap:.5rem;align-items:center;font-weight:600;font-size:14px}\
.req{color:var(--danger);margin-left:.15rem}";

/// A whole page titled `title` around `body` (already HTML).
pub(crate) fn page(title: &str, body: &str) -> Response {
    Html(format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="robots" content="noindex"><title>{title} · Minicoder</title><style>{STYLE}</style></head><body>{body}</body></html>"#,
        title = escape(title),
    ))
    .into_response()
}
