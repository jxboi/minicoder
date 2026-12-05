import type { ReactNode } from "react";

/** A small Markdown subset for Display outputs in the `markdown` format:
 * paragraphs, `- ` lists, `> ` quotes, `#` headings, **bold**, `code` and
 * [links](https://…). Built from React elements, never HTML, so a value
 * can't inject markup; links other than http(s) stay text. */
export function Markdown({ text, className }: { text: string; className?: string }) {
  return <div className={className ? `markdown ${className}` : "markdown"}>{blocks(text)}</div>;
}

type Block = { kind: "p" | "quote" | "list" | "h"; lines: string[]; level?: number };

function parse(text: string): Block[] {
  const out: Block[] = [];
  let cur: Block | null = null;
  const flush = () => {
    if (cur) out.push(cur);
    cur = null;
  };
  for (const raw of text.replace(/\r\n?/g, "\n").split("\n")) {
    const line = raw.trimEnd();
    if (!line.trim()) {
      flush();
      continue;
    }
    const heading = /^(#{1,3})\s+(.*)$/.exec(line);
    if (heading) {
      flush();
      out.push({ kind: "h", lines: [heading[2]], level: heading[1].length });
      continue;
    }
    const item = /^\s*[-*]\s+(.*)$/.exec(line);
    const quote = /^>\s?(.*)$/.exec(line);
    const kind: Block["kind"] = item ? "list" : quote ? "quote" : "p";
    const body = item ? item[1] : quote ? quote[1] : line;
    if (!cur || cur.kind !== kind) {
      flush();
      cur = { kind, lines: [] };
    }
    (cur as Block).lines.push(body);
  }
  flush();
  return out;
}

function blocks(text: string): ReactNode[] {
  return parse(text).map((b, i) => {
    switch (b.kind) {
      case "h":
        return (
          <p key={i} className="markdown-h" data-level={b.level}>
            {inline(b.lines[0])}
          </p>
        );
      case "list":
        return (
          <ul key={i}>
            {b.lines.map((l, j) => (
              <li key={j}>{inline(l)}</li>
            ))}
          </ul>
        );
      case "quote":
        return <blockquote key={i}>{joined(b.lines)}</blockquote>;
      default:
        return <p key={i}>{joined(b.lines)}</p>;
    }
  });
}

function joined(lines: string[]): ReactNode[] {
  return lines.flatMap((l, i) => (i === 0 ? inline(l) : [<br key={`br${i}`} />, ...inline(l)]));
}

const TOKEN = /\*\*([^*]+)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)\s]+)\)/g;

/** Bold, code and links within a line. */
export function inline(line: string): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0;
  let n = 0;
  for (const m of line.matchAll(TOKEN)) {
    if (m.index! > last) out.push(line.slice(last, m.index));
    if (m[1] !== undefined) out.push(<strong key={n++}>{m[1]}</strong>);
    else if (m[2] !== undefined) out.push(<code key={n++}>{m[2]}</code>);
    else if (/^https?:\/\//i.test(m[4]))
      out.push(
        <a key={n++} href={m[4]} target="_blank" rel="noreferrer noopener" onClick={(e) => e.stopPropagation()}>
          {m[3]}
        </a>,
      );
    else out.push(m[0]);
    last = m.index! + m[0].length;
  }
  if (last < line.length) out.push(line.slice(last));
  return out;
}
