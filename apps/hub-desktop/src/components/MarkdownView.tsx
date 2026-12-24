import { Fragment, memo, ReactNode, useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { Check, Copy, Maximize2, Minimize2, X } from "lucide-react";
import { openExternalUrl } from "../lib/api";
import { HighlightedCodeBlock, langToSampleFilename } from "../lib/codeHighlight";
import { FileTypeIcon } from "./FileTypeIcon";

export interface FileLinkTarget {
  path: string;
  startLine?: number;
  endLine?: number;
}

const FILE_EXT_PATTERN =
  /\.(rs|ts|tsx|js|jsx|mjs|cjs|json|toml|md|mdx|css|scss|html|htm|yml|yaml|sh|zsh|bash|sql|xml|svg|go|py|java|kt|swift|c|h|cpp|hpp|txt|lock|csv|log)$/i;

export function parseFileLinkTarget(rawHref: string): FileLinkTarget | null {
  const trimmed = rawHref.trim();
  if (!trimmed) return null;
  const lower = trimmed.toLowerCase();
  if (
    lower.startsWith("http://") ||
    lower.startsWith("https://") ||
    lower.startsWith("mailto:") ||
    trimmed.startsWith("#")
  ) {
    return null;
  }

  let isFileScheme = false;
  let body = trimmed;
  if (lower.startsWith("file://")) {
    isFileScheme = true;
    body = trimmed.slice(7);
    if (body.toLowerCase().startsWith("localhost/")) {
      body = body.slice(9);
    }
  }

  let startLine: number | undefined;
  let endLine: number | undefined;
  let pathPart = body;

  // Dạng #L10-L20 hoặc #L10
  const hashMatch = /^([^#]+)#L(\d+)(?:-L?(\d+))?$/i.exec(body);
  if (hashMatch) {
    pathPart = hashMatch[1];
    startLine = Number(hashMatch[2]);
    endLine = hashMatch[3] ? Number(hashMatch[3]) : startLine;
  } else {
    // Dạng path.ext:10 hoặc path.ext:10-20 (bỏ qua ổ đĩa Windows C:\...)
    const colonMatch = /^(.*?):(\d+)(?:-(\d+))?$/.exec(body);
    if (colonMatch && colonMatch[1].length > 1) {
      pathPart = colonMatch[1];
      startLine = Number(colonMatch[2]);
      endLine = colonMatch[3] ? Number(colonMatch[3]) : startLine;
    }
  }

  try {
    pathPart = decodeURIComponent(pathPart);
  } catch {
    // Giữ nguyên nếu decode lỗi.
  }

  if (!pathPart || /\s{2,}/.test(pathPart)) return null;
  if (!isFileScheme && !pathPart.includes("/") && !FILE_EXT_PATTERN.test(pathPart)) {
    return null;
  }

  return {
    path: pathPart,
    startLine: Number.isFinite(startLine) && (startLine ?? 0) > 0 ? startLine : undefined,
    endLine: Number.isFinite(endLine) && (endLine ?? 0) > 0 ? endLine : undefined,
  };
}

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

function renderInline(
  text: string,
  keyPrefix: string,
  onOpenFileLink?: (target: FileLinkTarget) => void,
): ReactNode[] {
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
          const fileTarget = onOpenFileLink ? parseFileLinkTarget(href) : null;
          if (fileTarget && onOpenFileLink) {
            nodes.push(
              <button
                key={`${keyPrefix}-fl-${idx++}`}
                type="button"
                className="md-file-link"
                title={
                  fileTarget.startLine
                    ? `${fileTarget.path} (L${fileTarget.startLine}${
                        fileTarget.endLine && fileTarget.endLine !== fileTarget.startLine
                          ? `-L${fileTarget.endLine}`
                          : ""
                      })`
                    : fileTarget.path
                }
                onClick={() => onOpenFileLink(fileTarget)}
              >
                <FileTypeIcon name={fileTarget.path} size={13} className="md-file-link-icon" />
                <span>{label}</span>
              </button>,
            );
            cursor = closeParen + 1;
            continue;
          }
          if (isSafeHref(href)) {
            nodes.push(
              <a
                key={`${keyPrefix}-a-${idx++}`}
                href={href}
                target="_blank"
                rel="noreferrer"
                className="md-link"
                onClick={(e) => {
                  e.preventDefault();
                  void openExternalUrl(href);
                }}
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
            <em>
              {renderInline(text.slice(cursor + 3, end), `${keyPrefix}-bi${idx}`, onOpenFileLink)}
            </em>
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
            {renderInline(text.slice(cursor + 2, end), `${keyPrefix}-b${idx}`, onOpenFileLink)}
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
            {renderInline(text.slice(cursor + 2, end), `${keyPrefix}-s${idx}`, onOpenFileLink)}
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
            {renderInline(text.slice(cursor + 1, end), `${keyPrefix}-i${idx}`, onOpenFileLink)}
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
            {renderInline(text.slice(cursor + 1, end), `${keyPrefix}-ui${idx}`, onOpenFileLink)}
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
            onClick={(e) => {
              e.preventDefault();
              void openExternalUrl(rawUrl);
            }}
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

function MarkdownTable({
  headers,
  rows,
  blockKey,
  onOpenFileLink,
}: {
  headers: string[];
  rows: string[][];
  blockKey: string;
  onOpenFileLink?: (target: FileLinkTarget) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const isWide = headers.length >= 4;

  useEffect(() => {
    if (!expanded) return;
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        setExpanded(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [expanded]);

  const tableEl = (
    <table className={isWide ? "md-table is-wide-table" : "md-table"}>
      <thead>
        <tr>
          {headers.map((h, ci) => (
            <th key={`th-${ci}`}>{renderInline(h, `th-${blockKey}-${ci}`, onOpenFileLink)}</th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.map((r, ri) => (
          <tr key={`tr-${ri}`}>
            {headers.map((_, ci) => (
              <td key={`td-${ci}`}>
                {renderInline(r[ci] ?? "", `td-${blockKey}-${ri}-${ci}`, onOpenFileLink)}
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );

  return (
    <>
      <div className="md-table-card">
        <div className="md-table-head">
          <span className="md-table-meta">
            {headers.length} cols × {rows.length} rows
          </span>
          <button
            type="button"
            className="md-table-expand-btn"
            onClick={() => setExpanded((prev) => !prev)}
            title={expanded ? "Thu gọn bảng" : "Mở rộng bảng"}
          >
            {expanded ? <Minimize2 size={12} /> : <Maximize2 size={12} />}
            <span>{expanded ? "Thu gọn" : "Mở rộng"}</span>
          </button>
        </div>
        <div className="md-table-scroll">{tableEl}</div>
      </div>

      {expanded &&
        createPortal(
          <div
            className="md-table-modal-backdrop"
            role="dialog"
            aria-modal="true"
            aria-label="Bảng mở rộng"
            onClick={() => setExpanded(false)}
          >
            <div className="md-table-modal" onClick={(ev) => ev.stopPropagation()}>
              <div className="md-table-head">
                <span className="md-table-meta">
                  {headers.length} cols × {rows.length} rows
                </span>
                <button
                  type="button"
                  className="md-table-expand-btn"
                  onClick={() => setExpanded(false)}
                >
                  <X size={13} />
                  <span>Thu gọn</span>
                </button>
              </div>
              <div className="md-table-modal-body">{tableEl}</div>
            </div>
          </div>,
          document.body,
        )}
    </>
  );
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
        <span className="md-code-lang mono">
          <FileTypeIcon name={langToSampleFilename(lang)} size={13} />
          <span>{lang || "text"}</span>
        </span>
        <button type="button" className="md-copy-btn" onClick={() => void handleCopy()}>
          {copied ? <Check size={12} /> : <Copy size={12} />}
          <span>{copied ? "Copied" : "Copy"}</span>
        </button>
      </div>
      <pre className="md-code-pre mono">
        <HighlightedCodeBlock code={code} langOrPath={lang} />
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

function parseMarkdownBlocks(
  content: string,
  onOpenFileLink?: (target: FileLinkTarget) => void,
): ReactNode[] {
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
          {renderInline(text, `h-${i}`, onOpenFileLink)}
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
        <MarkdownTable
          key={`tbl-${i}`}
          headers={headers}
          rows={rows}
          blockKey={`${i}`}
          onOpenFileLink={onOpenFileLink}
        />,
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
            <div key={`bql-${qi}`}>{renderInline(ql, `bq-${i}-${qi}`, onOpenFileLink)}</div>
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
                {renderInline(it.text, `tl-${i}-${li}`, onOpenFileLink)}
              </span>
            </li>
          );
        }
        return (
          <li key={`li-${li}`} style={style}>
            {renderInline(it.text, `li-${i}-${li}`, onOpenFileLink)}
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
            {renderInline(pl, `p-${i}-${pi}`, onOpenFileLink)}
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
export const MarkdownView = memo(function MarkdownView({
  content,
  onOpenFileLink,
}: {
  content: string;
  onOpenFileLink?: (target: FileLinkTarget) => void;
}) {
  const blocks = useMemo(() => parseMarkdownBlocks(content, onOpenFileLink), [content, onOpenFileLink]);
  return <div className="md-root">{blocks}</div>;
});
