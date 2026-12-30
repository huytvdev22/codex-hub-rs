import { Fragment, memo, ReactNode, useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { Check, Copy, Maximize2, Minimize2, X } from "lucide-react";
import { openExternalUrl } from "../lib/api";
import { HighlightedCodeBlock, langToSampleFilename } from "../lib/codeHighlight";
import { FileTypeIcon } from "./FileTypeIcon";
import { MermaidBlock } from "./MermaidBlock";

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

interface ParsedListItem {
  indent: number;
  ordered: boolean;
  checked: boolean | null;
  text: string;
}

function stripGeminiCiteInLine(line: string): string {
  if (!line.includes("[")) return line;
  let out = "";
  let i = 0;
  let inlineTicks = 0;
  while (i < line.length) {
    if (line[i] === "`") {
      const start = i;
      while (i < line.length && line[i] === "`") i += 1;
      const len = i - start;
      if (inlineTicks === 0) inlineTicks = len;
      else if (inlineTicks === len) inlineTicks = 0;
      out += line.slice(start, i);
      continue;
    }
    if (inlineTicks === 0 && line[i] === "[") {
      const m = /^\[cite:\s*[\d,\-\u2013\s]*\d[\d,\-\u2013\s]*\]/i.exec(line.slice(i));
      if (m) {
        const afterIdx = i + m[0].length;
        const nextCh = line[afterIdx];
        if ((!nextCh || /[.,;:!?]/.test(nextCh)) && out.endsWith(" ")) {
          out = out.slice(0, -1);
        }
        i = afterIdx;
        continue;
      }
    }
    out += line[i];
    i += 1;
  }
  return out;
}

function extractXmlAttr(attrs: string, name: string): string {
  const dq = new RegExp(`\\b${name}\\s*=\\s*"([^"]*)"`, "i").exec(attrs);
  if (dq) return dq[1].trim();
  const sq = new RegExp(`\\b${name}\\s*=\\s*'([^']*)'`, "i").exec(attrs);
  if (sq) return sq[1].trim();
  return "";
}

function flushMdxStep(
  stepNum: number,
  title: string,
  subtitle: string,
  bodyLines: string[],
): string[] {
  const out: string[] = [];
  const headTitle = title ? `**${title}**` : `**Bước ${stepNum}**`;
  const subPart = subtitle ? ` *(${subtitle})*` : "";
  out.push(`${stepNum}. ${headTitle}${subPart}`);
  for (const rawLine of bodyLines) {
    const t = rawLine.trim();
    if (!t) continue;
    if (/^([-*]|\d+\.)\s+/.test(t)) {
      out.push(`   ${t}`);
    } else {
      out.push(`   - ${t}`);
    }
  }
  return out;
}

/**
 * Tiền xử lý nhẹ ngoài fenced codeblock (không dùng `dangerouslySetInnerHTML`):
 * 1. Chuyển thẻ MDX `<Steps>` / `<Step title="..." subtitle="...">` thành danh sách Markdown chuẩn.
 * 2. Lọc rác `[cite: 1]` của Gemini Web ngoài inline code để cứu cả tin nhắn cũ đã lưu.
 */
function preprocessMarkdownContent(content: string): string {
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  const out: string[] = [];
  let inFence: { ch: string; len: number } | null = null;
  let inSteps = false;
  let stepNum = 0;
  let currentStep: { title: string; subtitle: string; body: string[] } | null = null;

  const closeCurrentStep = () => {
    if (!currentStep) return;
    stepNum += 1;
    out.push(
      ...flushMdxStep(stepNum, currentStep.title, currentStep.subtitle, currentStep.body),
    );
    currentStep = null;
  };

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (inFence) {
      const closeRe = new RegExp(`^${inFence.ch === "`" ? "`" : "~"}{${inFence.len},}\\s*$`);
      if (closeRe.test(trimmed)) inFence = null;
      if (currentStep) currentStep.body.push(rawLine);
      else out.push(rawLine);
      continue;
    }

    const fenceMatch = /^(`{3,}|~{3,})/.exec(trimmed);
    if (fenceMatch) {
      inFence = { ch: fenceMatch[1][0], len: fenceMatch[1].length };
      if (currentStep) currentStep.body.push(rawLine);
      else out.push(rawLine);
      continue;
    }

    const cleanedLine = stripGeminiCiteInLine(rawLine);
    if (cleanedLine !== rawLine && cleanedLine.trim() === "") {
      continue;
    }
    const cleanTrim = cleanedLine.trim();

    if (/^<Steps\s*>$/i.test(cleanTrim)) {
      closeCurrentStep();
      inSteps = true;
      stepNum = 0;
      continue;
    }
    if (/^<\/Steps\s*>$/i.test(cleanTrim)) {
      closeCurrentStep();
      inSteps = false;
      stepNum = 0;
      continue;
    }

    const stepOpen = /^<Step(?:\s+([^>]*?))?\s*(\/)?>$/i.exec(cleanTrim);
    if (stepOpen) {
      closeCurrentStep();
      inSteps = true;
      const attrs = stepOpen[1] || "";
      const title = extractXmlAttr(attrs, "title");
      const subtitle = extractXmlAttr(attrs, "subtitle");
      currentStep = { title, subtitle, body: [] };
      if (stepOpen[2]) {
        closeCurrentStep();
      }
      continue;
    }
    if (/^<\/Step\s*>$/i.test(cleanTrim)) {
      closeCurrentStep();
      continue;
    }

    if (currentStep) {
      currentStep.body.push(cleanedLine);
      continue;
    }
    if (inSteps && !cleanTrim) {
      continue;
    }
    out.push(cleanedLine);
  }
  closeCurrentStep();
  return out.join("\n");
}

function parseListLine(raw: string): ParsedListItem | null {
  const m = /^(\s*)([-*]|\d+\.)\s+(.*)$/.exec(raw);
  if (!m) return null;
  const indent = m[1].replace(/\t/g, "  ").length;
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

function renderListTree(
  items: ParsedListItem[],
  startIdx: number,
  keyPrefix: string,
  onOpenFileLink?: (target: FileLinkTarget) => void,
): { nodes: ReactNode[]; nextIdx: number } {
  const nodes: ReactNode[] = [];
  let idx = startIdx;
  if (idx >= items.length) return { nodes, nextIdx: idx };
  const baseIndent = items[idx].indent;

  while (idx < items.length && items[idx].indent >= baseIndent) {
    if (items[idx].indent > baseIndent) {
      const nested = renderListTree(items, idx, `${keyPrefix}-n${idx}`, onOpenFileLink);
      nodes.push(...nested.nodes);
      idx = nested.nextIdx;
      continue;
    }
    const groupOrdered = items[idx].ordered;
    const groupItems: ReactNode[] = [];
    let groupHasTask = false;
    const groupStart = idx;

    while (
      idx < items.length &&
      items[idx].indent === baseIndent &&
      items[idx].ordered === groupOrdered
    ) {
      const it = items[idx];
      const itemIdx = idx;
      idx += 1;
      let children: ReactNode[] = [];
      if (idx < items.length && items[idx].indent > baseIndent) {
        const nested = renderListTree(
          items,
          idx,
          `${keyPrefix}-sub-${itemIdx}`,
          onOpenFileLink,
        );
        children = nested.nodes;
        idx = nested.nextIdx;
      }
      if (it.checked !== null) {
        groupHasTask = true;
        groupItems.push(
          <li key={`${keyPrefix}-li-${itemIdx}`} className="md-task-item">
            <input type="checkbox" checked={it.checked} readOnly disabled />
            <div className="md-task-body">
              <span className={it.checked ? "md-task-done" : undefined}>
                {renderInline(it.text, `${keyPrefix}-tl-${itemIdx}`, onOpenFileLink)}
              </span>
              {children}
            </div>
          </li>,
        );
      } else {
        groupItems.push(
          <li key={`${keyPrefix}-li-${itemIdx}`}>
            {renderInline(it.text, `${keyPrefix}-l-${itemIdx}`, onOpenFileLink)}
            {children}
          </li>,
        );
      }
    }

    if (groupOrdered) {
      nodes.push(
        <ol key={`${keyPrefix}-ol-${groupStart}`} className="md-list">
          {groupItems}
        </ol>,
      );
    } else {
      nodes.push(
        <ul
          key={`${keyPrefix}-ul-${groupStart}`}
          className={`md-list ${groupHasTask ? "md-task-list" : ""}`}
        >
          {groupItems}
        </ul>,
      );
    }
  }

  return { nodes, nextIdx: idx };
}

function parseMarkdownBlocks(
  content: string,
  onOpenFileLink?: (target: FileLinkTarget) => void,
): ReactNode[] {
  const lines = preprocessMarkdownContent(content).split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i += 1;
      continue;
    }

    // Fenced code block (hỗ trợ cả Mermaid khi fence đã đóng)
    const openFenceMatch = /^(`{3,})(.*)$/.exec(trimmed);
    if (openFenceMatch) {
      const openLen = openFenceMatch[1].length;
      const lang = openFenceMatch[2].trim();
      const closeRe = new RegExp(`^\`{${openLen},}\\s*$`);
      const blockStart = i;
      const buf: string[] = [];
      i += 1;
      while (i < lines.length && !closeRe.test(lines[i].trim())) {
        buf.push(lines[i]);
        i += 1;
      }
      const isClosed = i < lines.length;
      if (isClosed) i += 1;
      const code = buf.join("\n");
      const langToken = lang.split(/\s+/)[0]?.toLowerCase() ?? "";
      if (langToken === "mermaid" && isClosed && code.trim().length > 0) {
        blocks.push(<MermaidBlock key={`mmd-${blockStart}`} code={code} />);
      } else {
        blocks.push(<CodeBlock key={`blk-${blockStart}`} lang={lang} code={code} />);
      }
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

    // List (unordered, ordered, task checklist, nested tree by indent + ordered)
    const firstListItem = parseListLine(line);
    if (firstListItem) {
      const items: ParsedListItem[] = [];
      const listStart = i;
      while (i < lines.length) {
        const parsed = parseListLine(lines[i]);
        if (!parsed) break;
        items.push(parsed);
        i += 1;
      }
      const { nodes } = renderListTree(items, 0, `list-${listStart}`, onOpenFileLink);
      blocks.push(...nodes);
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
