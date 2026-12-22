import { Fragment, memo, ReactNode, useMemo, useState } from "react";
import { Check, Copy } from "lucide-react";

function isSafeHref(url: string): boolean {
  const lower = url.trim().toLowerCase();
  return (
    lower.startsWith("https://") ||
    lower.startsWith("http://") ||
    lower.startsWith("mailto:")
  );
}

function isBoundaryChar(ch: string | undefined): boolean {
  return !ch || /[\s([{"'.,;:!?]/.test(ch);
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

    // 3. Bold + Italic: ***...***
    if (text.startsWith("***", cursor)) {
      const end = text.indexOf("***", cursor + 3);
      if (end !== -1 && end > cursor + 3) {
        nodes.push(
          <strong key={`${keyPrefix}-bi-${idx++}`}>
            <em>{renderInline(text.slice(cursor + 3, end), `${keyPrefix}-bi${idx}`)}</em>
          </strong>,
        );
        cursor = end + 3;
        continue;
      }
    }

    // 4. Bold: **...**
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

    // 5. Strikethrough: ~~...~~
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

    // 6. Italic: *...*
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

    // 7. Underscore italic: _..._ (chỉ khi đứng sau khoảng trắng/đầu dòng)
    if (
      text[cursor] === "_" &&
      isBoundaryChar(text[cursor - 1]) &&
      text[cursor + 1] &&
      text[cursor + 1] !== " " &&
      text[cursor + 1] !== "_"
    ) {
      const end = text.indexOf("_", cursor + 1);
      if (end !== -1 && end > cursor + 1 && isBoundaryChar(text[end + 1])) {
        nodes.push(
          <em key={`${keyPrefix}-ui-${idx++}`}>
            {renderInline(text.slice(cursor + 1, end), `${keyPrefix}-ui${idx}`)}
          </em>,
        );
        cursor = end + 1;
        continue;
      }
    }

    // 8. Bare URL: https://... hoặc http://...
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
      text[next] !== "_" &&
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

function parseListLine(raw: string): {
  indent: number;
  ordered: boolean;
  checked: boolean | null;
  text: string;
} | null {
  const m = /^(\s*)([-*]|\d+\.)\s+(.*)$/.exec(raw);
  if (!m) return null;
  const indent = Math.min(4, Math.floor(m[1].replace(/\t/g, "  ").length / 2));
  const ordered = /^\d+\.$/.test(m[2]);
  let text = m[3];
  let checked: boolean | null = null;
  if (!ordered) {
    const task = /^\[([ xX])\]\s+(.*)$/.exec(text);
    if (task) {
      checked = task[1].toLowerCase() === "x";
      text = task[2];
    }
  }
  return { indent, ordered, checked, text };
}

function parseMarkdownBlocks(content: string): ReactNode[] {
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

    // Heading H1–H6
    const headingMatch = /^(#{1,6})\s+(.+)$/.exec(trimmed);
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

    // List (unordered, ordered, task checklist, nested by indentation)
    const firstListItem = parseListLine(line);
    if (firstListItem) {
      const items: Array<{
        indent: number;
        ordered: boolean;
        checked: boolean | null;
        text: string;
      }> = [];
      const rootOrdered = firstListItem.ordered;
      while (i < lines.length) {
        const parsed = parseListLine(lines[i]);
        if (!parsed) break;
        items.push(parsed);
        i += 1;
      }
      const listContent = items.map((it, li) => {
        const style = it.indent > 0 ? { marginLeft: it.indent * 18 } : undefined;
        if (it.checked !== null) {
          return (
            <li key={`li-${li}`} className="md-task-item" style={style}>
              <input type="checkbox" checked={it.checked} readOnly disabled />
              <span className={it.checked ? "md-task-done" : undefined}>
                {renderInline(it.text, `tl-${i}-${li}`)}
              </span>
            </li>
          );
        }
        return (
          <li key={`li-${li}`} style={style}>
            {renderInline(it.text, `li-${i}-${li}`)}
          </li>
        );
      });
      const hasTask = items.some((it) => it.checked !== null);
      if (rootOrdered) {
        blocks.push(
          <ol key={`ol-${i}`} className="md-list">
            {listContent}
          </ol>,
        );
      } else {
        blocks.push(
          <ul key={`ul-${i}`} className={`md-list ${hasTask ? "md-task-list" : ""}`}>
            {listContent}
          </ul>,
        );
      }
      continue;
    }

    // Paragraph
    const pLines: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() !== "" &&
      !lines[i].trim().startsWith("```") &&
      !/^(#{1,6})\s+/.test(lines[i].trim()) &&
      !lines[i].trim().startsWith(">") &&
      !parseListLine(lines[i])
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

  return blocks;
}

/**
 * Renderer Markdown thuần React (không dùng `dangerouslySetInnerHTML`) có `memo` + `useMemo`
 * để hội thoại dài không bị parse lại khi người dùng gõ hoặc live timer tick.
 */
export const MarkdownView = memo(function MarkdownView({ content }: { content: string }) {
  const blocks = useMemo(() => parseMarkdownBlocks(content), [content]);
  return <div className="md-root">{blocks}</div>;
});
