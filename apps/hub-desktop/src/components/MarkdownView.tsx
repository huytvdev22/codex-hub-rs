import { Fragment, ReactNode, useState } from "react";
import { Check, Copy } from "lucide-react";

function isSafeHref(url: string): boolean {
  const lower = url.trim().toLowerCase();
  return (
    lower.startsWith("https://") ||
    lower.startsWith("http://") ||
    lower.startsWith("mailto:")
  );
}

function renderInline(text: string, keyPrefix: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let cursor = 0;
  let idx = 0;

  while (cursor < text.length) {
    // 1. Inline code: `...`
    if (text[cursor] === "`") {
      const end = text.indexOf("`", cursor + 1);
      if (end !== -1) {
        nodes.push(
          <code key={`${keyPrefix}-c-${idx++}`} className="md-inline-code">
            {text.slice(cursor + 1, end)}
          </code>,
        );
        cursor = end + 1;
        continue;
      }
    }

    // 2. Markdown link: [label](url)
    if (text[cursor] === "[") {
      const closeBracket = text.indexOf("]", cursor + 1);
      if (closeBracket !== -1 && text[closeBracket + 1] === "(") {
        const closeParen = text.indexOf(")", closeBracket + 2);
        if (closeParen !== -1) {
          const label = text.slice(cursor + 1, closeBracket);
          const href = text.slice(closeBracket + 2, closeParen).trim();
          if (isSafeHref(href)) {
            nodes.push(
              <a
                key={`${keyPrefix}-a-${idx++}`}
                href={href}
                target="_blank"
                rel="noreferrer"
                className="md-link"
              >
                {label}
              </a>,
            );
            cursor = closeParen + 1;
            continue;
          }
        }
      }
    }

    // 3. Bold: **...**
    if (text.startsWith("**", cursor)) {
      const end = text.indexOf("**", cursor + 2);
      if (end !== -1 && end > cursor + 2) {
        nodes.push(
          <strong key={`${keyPrefix}-b-${idx++}`}>
            {renderInline(text.slice(cursor + 2, end), `${keyPrefix}-b${idx}`)}
          </strong>,
        );
        cursor = end + 2;
        continue;
      }
    }

    // 4. Strikethrough: ~~...~~
    if (text.startsWith("~~", cursor)) {
      const end = text.indexOf("~~", cursor + 2);
      if (end !== -1 && end > cursor + 2) {
        nodes.push(
          <del key={`${keyPrefix}-s-${idx++}`}>
            {renderInline(text.slice(cursor + 2, end), `${keyPrefix}-s${idx}`)}
          </del>,
        );
        cursor = end + 2;
        continue;
      }
    }

    // 5. Italic: *...*
    if (text[cursor] === "*" && text[cursor + 1] !== " " && text[cursor + 1] !== "*") {
      const end = text.indexOf("*", cursor + 1);
      if (end !== -1 && end > cursor + 1) {
        nodes.push(
          <em key={`${keyPrefix}-i-${idx++}`}>
            {renderInline(text.slice(cursor + 1, end), `${keyPrefix}-i${idx}`)}
          </em>,
        );
        cursor = end + 1;
        continue;
      }
    }

    // 6. Bare URL: https://... hoặc http://...
    if (text.startsWith("https://", cursor) || text.startsWith("http://", cursor)) {
      let end = cursor;
      while (end < text.length && !/\s|[<>)\]]/.test(text[end])) {
        end += 1;
      }
      const rawUrl = text.slice(cursor, end).replace(/[.,;:!?]+$/, "");
      if (rawUrl.length > 8 && isSafeHref(rawUrl)) {
        nodes.push(
          <a
            key={`${keyPrefix}-u-${idx++}`}
            href={rawUrl}
            target="_blank"
            rel="noreferrer"
            className="md-link"
          >
            {rawUrl}
          </a>,
        );
        cursor += rawUrl.length;
        continue;
      }
    }

    // Ký tự thường — gom chuỗi cho tới token đặc biệt tiếp theo
    let next = cursor + 1;
    while (
      next < text.length &&
      text[next] !== "`" &&
      text[next] !== "[" &&
      text[next] !== "*" &&
      text[next] !== "~" &&
      text[next] !== "h"
    ) {
      next += 1;
    }
    nodes.push(<Fragment key={`${keyPrefix}-t-${idx++}`}>{text.slice(cursor, next)}</Fragment>);
    cursor = next;
  }

  return nodes;
}

function CodeBlock({ lang, code }: { lang: string; code: string }) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      const ta = document.createElement("textarea");
      ta.value = code;
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      document.body.removeChild(ta);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }
  };

  return (
    <div className="md-code-block">
      <div className="md-code-head">
        <span className="mono">{lang || "text"}</span>
        <button type="button" className="md-copy-btn" onClick={() => void handleCopy()}>
          {copied ? <Check size={12} /> : <Copy size={12} />}
          <span>{copied ? "Copied" : "Copy"}</span>
        </button>
      </div>
      <pre className="md-code-pre mono">
        <code>{code}</code>
      </pre>
    </div>
  );
}

function isTableSeparator(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed.includes("-")) return false;
  return /^\|?[\s:|-]+\|?$/.test(trimmed);
}

function splitTableRow(line: string): string[] {
  const trimmed = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  return trimmed.split("|").map((cell) => cell.trim());
}

/**
 * Renderer Markdown thuần React (không dùng `dangerouslySetInnerHTML`) an toàn XSS.
 */
export function MarkdownView({ content }: { content: string }) {
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i += 1;
      continue;
    }

    // Fenced code block
    if (trimmed.startsWith("```")) {
      const lang = trimmed.slice(3).trim();
      const buf: string[] = [];
      i += 1;
      while (i < lines.length && !lines[i].trim().startsWith("```")) {
        buf.push(lines[i]);
        i += 1;
      }
      if (i < lines.length) i += 1;
      blocks.push(<CodeBlock key={`blk-${i}`} lang={lang} code={buf.join("\n")} />);
      continue;
    }

    // Heading
    const headingMatch = /^(#{1,4})\s+(.+)$/.exec(trimmed);
    if (headingMatch) {
      const level = headingMatch[1].length;
      const text = headingMatch[2];
      const cls = `md-h md-h${level}`;
      blocks.push(
        <div key={`h-${i}`} className={cls}>
          {renderInline(text, `h-${i}`)}
        </div>,
      );
      i += 1;
      continue;
    }

    // Horizontal rule
    if (/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)) {
      blocks.push(<hr key={`hr-${i}`} className="md-hr" />);
      i += 1;
      continue;
    }

    // GFM table
    if (trimmed.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
      const headers = splitTableRow(line);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].trim().includes("|") && lines[i].trim() !== "") {
        rows.push(splitTableRow(lines[i]));
        i += 1;
      }
      blocks.push(
        <div key={`tbl-${i}`} className="md-table-wrap">
          <table className="md-table">
            <thead>
              <tr>
                {headers.map((h, ci) => (
                  <th key={`th-${ci}`}>{renderInline(h, `th-${i}-${ci}`)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((r, ri) => (
                <tr key={`tr-${ri}`}>
                  {headers.map((_, ci) => (
                    <td key={`td-${ci}`}>{renderInline(r[ci] ?? "", `td-${i}-${ri}-${ci}`)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      );
      continue;
    }

    // Blockquote
    if (trimmed.startsWith(">")) {
      const qLines: string[] = [];
      while (i < lines.length && lines[i].trim().startsWith(">")) {
        qLines.push(lines[i].trim().replace(/^>\s?/, ""));
        i += 1;
      }
      blocks.push(
        <blockquote key={`bq-${i}`} className="md-blockquote">
          {qLines.map((ql, qi) => (
            <div key={`bql-${qi}`}>{renderInline(ql, `bq-${i}-${qi}`)}</div>
          ))}
        </blockquote>,
      );
      continue;
    }

    // Unordered list
    if (/^[-*]\s+/.test(trimmed)) {
      const items: string[] = [];
      while (i < lines.length && /^[-*]\s+/.test(lines[i].trim())) {
        items.push(lines[i].trim().replace(/^[-*]\s+/, ""));
        i += 1;
      }
      blocks.push(
        <ul key={`ul-${i}`} className="md-list">
          {items.map((it, li) => (
            <li key={`li-${li}`}>{renderInline(it, `ul-${i}-${li}`)}</li>
          ))}
        </ul>,
      );
      continue;
    }

    // Ordered list
    if (/^\d+\.\s+/.test(trimmed)) {
      const items: string[] = [];
      while (i < lines.length && /^\d+\.\s+/.test(lines[i].trim())) {
        items.push(lines[i].trim().replace(/^\d+\.\s+/, ""));
        i += 1;
      }
      blocks.push(
        <ol key={`ol-${i}`} className="md-list">
          {items.map((it, li) => (
            <li key={`oli-${li}`}>{renderInline(it, `ol-${i}-${li}`)}</li>
          ))}
        </ol>,
      );
      continue;
    }

    // Paragraph
    const pLines: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() !== "" &&
      !lines[i].trim().startsWith("```") &&
      !/^(#{1,4})\s+/.test(lines[i].trim()) &&
      !lines[i].trim().startsWith(">") &&
      !/^[-*]\s+/.test(lines[i].trim()) &&
      !/^\d+\.\s+/.test(lines[i].trim())
    ) {
      if (
        lines[i].trim().includes("|") &&
        i + 1 < lines.length &&
        isTableSeparator(lines[i + 1])
      ) {
        break;
      }
      pLines.push(lines[i]);
      i += 1;
    }
    blocks.push(
      <p key={`p-${i}`} className="md-p">
        {pLines.map((pl, pi) => (
          <Fragment key={`pl-${pi}`}>
            {pi > 0 && <br />}
            {renderInline(pl, `p-${i}-${pi}`)}
          </Fragment>
        ))}
      </p>,
    );
  }

  return <div className="md-root">{blocks}</div>;
}
