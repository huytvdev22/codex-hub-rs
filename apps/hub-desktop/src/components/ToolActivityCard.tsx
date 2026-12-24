import { memo, useMemo, useState } from "react";
import {
  Brain,
  ChevronDown,
  ChevronRight,
  Clock,
  FilePenLine,
  FileText,
  FolderOpen,
  Image as ImageIcon,
  Loader2,
  Paperclip,
  Plug,
  Search,
  Sparkles,
  TerminalSquare,
  Wrench,
} from "lucide-react";
import { ToolExecutionEventItem } from "../lib/api";
import { formatDurationHuman } from "../lib/formatDuration";
import { FileLinkTarget } from "./MarkdownView";

export type ToolActivityKind =
  | "edit"
  | "read"
  | "list"
  | "search"
  | "command"
  | "mcp"
  | "memory"
  | "skill"
  | "cron"
  | "media"
  | "other";

export interface RunningToolInfo {
  toolName: string;
  target?: string | null;
  checklistStepIndex?: number | null;
}

interface ClassifiedTool {
  kind: ToolActivityKind;
  verbVi: string;
  verbEn: string;
  detail: string;
  filePathCandidate?: string;
}

function splitFirstToken(cmd: string): string {
  const trimmed = cmd.trim();
  // Bỏ qua tiền tố gán biến môi trường hoặc cd <dir> && ... để nhận diện lệnh chính.
  const withoutCd = trimmed.replace(/^cd\s+(?:"[^"]*"|'[^']*'|\S+)\s*(?:&&|;)\s*/, "");
  return (withoutCd.split(/\s+/)[0] ?? "").toLowerCase();
}

function formatMcpName(rawName: string): string {
  const body = rawName.startsWith("mcp__") ? rawName.slice(5) : rawName;
  const idx = body.indexOf("__");
  if (idx === -1) return rawName;
  const server = body.slice(0, idx);
  const tool = body.slice(idx + 2);
  return `MCP ${server} · ${tool}`;
}

function isLikelyFilePath(raw?: string | null): boolean {
  if (!raw) return false;
  const s = raw.trim();
  if (!s || s.includes("&&") || s.includes(";") || s.includes("|")) return false;
  if (s.includes(" · ")) return false;
  return s.includes("/") || s.includes("\\") || /\.[a-z0-9]{1,8}$/i.test(s);
}

function classifyTool(toolName: string, target?: string | null): ClassifiedTool {
  const raw = toolName.trim();
  const lower = raw.toLowerCase();
  const cleanTarget = (target ?? "").trim();

  if (lower === "exec_command" || lower === "shell_command") {
    const first = splitFirstToken(cleanTarget);
    if (first === "ls" || first === "find" || first === "tree" || first === "dir") {
      return {
        kind: "list",
        verbVi: "Liệt kê",
        verbEn: "Listed",
        detail: cleanTarget || "files",
      };
    }
    if (first === "cat" || first === "head" || first === "tail" || first === "wc") {
      return {
        kind: "read",
        verbVi: "Đọc",
        verbEn: "Read",
        detail: cleanTarget || raw,
      };
    }
    if (first === "rg" || first === "grep" || first === "ag") {
      return {
        kind: "search",
        verbVi: "Tìm",
        verbEn: "Searched",
        detail: cleanTarget || raw,
      };
    }
    return {
      kind: "command",
      verbVi: "Chạy",
      verbEn: "Ran",
      detail: cleanTarget || raw,
    };
  }

  if (lower === "read_file") {
    return {
      kind: "read",
      verbVi: "Đọc",
      verbEn: "Read",
      detail: cleanTarget || raw,
      filePathCandidate: isLikelyFilePath(cleanTarget) ? cleanTarget : undefined,
    };
  }

  if (lower === "apply_patch" || lower === "write_file" || lower === "edit_file") {
    return {
      kind: "edit",
      verbVi: "Cập nhật",
      verbEn: "Edited",
      detail: cleanTarget || raw,
      filePathCandidate: isLikelyFilePath(cleanTarget) ? cleanTarget : undefined,
    };
  }

  if (lower === "session_search" || lower === "tool_search" || lower.includes("grep")) {
    return {
      kind: "search",
      verbVi: "Tìm",
      verbEn: "Searched",
      detail: cleanTarget || raw,
    };
  }

  if (lower.startsWith("mcp__") || raw.includes("__")) {
    const label = formatMcpName(raw);
    return {
      kind: "mcp",
      verbVi: label,
      verbEn: label,
      detail: cleanTarget,
    };
  }

  if (lower === "memory_manage" || lower === "memory_search") {
    return {
      kind: "memory",
      verbVi: "Bộ nhớ",
      verbEn: "Memory",
      detail: cleanTarget || raw,
    };
  }

  if (lower === "skill_manage" || lower === "read_skill") {
    return {
      kind: "skill",
      verbVi: "Kỹ năng",
      verbEn: "Skill",
      detail: cleanTarget || raw,
    };
  }

  if (lower === "cronjob_manage") {
    return {
      kind: "cron",
      verbVi: "Lịch chạy",
      verbEn: "Schedule",
      detail: cleanTarget || raw,
    };
  }

  if (lower === "async_exec") {
    return {
      kind: "command",
      verbVi: "Chạy nền",
      verbEn: "Background",
      detail: cleanTarget || raw,
    };
  }

  if (lower === "assistant_send_photo") {
    return {
      kind: "media",
      verbVi: "Gửi ảnh",
      verbEn: "Sent photo",
      detail: cleanTarget || raw,
    };
  }

  if (lower === "assistant_send_file") {
    return {
      kind: "media",
      verbVi: "Gửi tệp",
      verbEn: "Sent file",
      detail: cleanTarget || raw,
    };
  }

  return {
    kind: "other",
    verbVi: raw,
    verbEn: raw,
    detail: cleanTarget,
  };
}

function renderKindIcon(kind: ToolActivityKind, toolName?: string, size = 13) {
  switch (kind) {
    case "edit":
      return <FilePenLine size={size} />;
    case "read":
      return <FileText size={size} />;
    case "list":
      return <FolderOpen size={size} />;
    case "search":
      return <Search size={size} />;
    case "command":
      return <TerminalSquare size={size} />;
    case "mcp":
      return <Plug size={size} />;
    case "memory":
      return <Brain size={size} />;
    case "skill":
      return <Sparkles size={size} />;
    case "cron":
      return <Clock size={size} />;
    case "media":
      return toolName?.toLowerCase().includes("photo") ? (
        <ImageIcon size={size} />
      ) : (
        <Paperclip size={size} />
      );
    default:
      return <Wrench size={size} />;
  }
}

function formatErrorBadge(summary: string, isVi: boolean): string {
  const m = /exit\s+code:\s*(-?\d+)/i.exec(summary);
  if (m) return `Exit ${m[1]}`;
  return isVi ? "Lỗi" : "Error";
}

function buildSummaryHeader(
  tools: ToolExecutionEventItem[],
  runningTool: RunningToolInfo | null | undefined,
  isVi: boolean,
): { text: string; primaryKind: ToolActivityKind } {
  const counts = new Map<ToolActivityKind, number>();
  const allKinds: ToolActivityKind[] = tools.map((ev) => classifyTool(ev.toolName, ev.target).kind);
  if (runningTool) {
    allKinds.push(classifyTool(runningTool.toolName, runningTool.target).kind);
  }
  for (const k of allKinds) {
    counts.set(k, (counts.get(k) ?? 0) + 1);
  }

  let primaryKind: ToolActivityKind = "command";
  let bestCount = -1;
  for (const [k, c] of counts.entries()) {
    if (c > bestCount) {
      bestCount = c;
      primaryKind = k;
    }
  }

  const order: ToolActivityKind[] = [
    "edit",
    "read",
    "list",
    "search",
    "command",
    "mcp",
    "memory",
    "skill",
    "cron",
    "media",
    "other",
  ];
  const phrase = (kind: ToolActivityKind, n: number): string => {
    if (isVi) {
      switch (kind) {
        case "edit":
          return `sửa ${n} tệp`;
        case "read":
          return `đọc ${n} tệp`;
        case "list":
          return `liệt kê ${n} lần`;
        case "search":
          return `tìm ${n} lần`;
        case "command":
          return `chạy ${n} lệnh`;
        case "mcp":
          return `gọi ${n} MCP`;
        case "memory":
          return `cập nhật bộ nhớ (${n})`;
        case "skill":
          return `dùng skill (${n})`;
        case "cron":
          return `lịch chạy (${n})`;
        case "media":
          return `gửi ${n} tệp`;
        default:
          return `gọi ${n} công cụ`;
      }
    }
    switch (kind) {
      case "edit":
        return n === 1 ? "edited a file" : `edited ${n} files`;
      case "read":
        return n === 1 ? "read a file" : `read ${n} files`;
      case "list":
        return n === 1 ? "listed files" : `listed files ${n} times`;
      case "search":
        return n === 1 ? "searched once" : `searched ${n} times`;
      case "command":
        return n === 1 ? "ran a command" : `ran ${n} commands`;
      case "mcp":
        return n === 1 ? "called 1 MCP tool" : `called ${n} MCP tools`;
      case "memory":
        return n === 1 ? "updated memory" : `memory (${n})`;
      case "skill":
        return n === 1 ? "used a skill" : `skills (${n})`;
      case "cron":
        return n === 1 ? "updated schedule" : `schedules (${n})`;
      case "media":
        return n === 1 ? "sent 1 file" : `sent ${n} files`;
      default:
        return n === 1 ? "called 1 tool" : `called ${n} tools`;
    }
  };

  const parts: string[] = [];
  for (const kind of order) {
    const c = counts.get(kind) ?? 0;
    if (c > 0) parts.push(phrase(kind, c));
  }
  const shown = parts.slice(0, 3);
  if (shown.length === 0) {
    return { text: isVi ? "Hoạt động công cụ" : "Tool activity", primaryKind };
  }
  const joined = shown.join(", ");
  const text = isVi ? `Đã ${joined}` : joined.charAt(0).toUpperCase() + joined.slice(1);
  return { text, primaryKind };
}

export const ToolExecutionRows = memo(function ToolExecutionRows({
  tools,
  runningTool = null,
  isVi = true,
  onOpenFileLink,
}: {
  tools: ToolExecutionEventItem[];
  runningTool?: RunningToolInfo | null;
  isVi?: boolean;
  onOpenFileLink?: (target: FileLinkTarget) => void;
}) {
  const [expandedRows, setExpandedRows] = useState<Record<number, boolean>>({});
  const runningInfo = runningTool ? classifyTool(runningTool.toolName, runningTool.target) : null;

  if (tools.length === 0 && !runningTool) return null;

  return (
    <>
      {tools.map((ev, idx) => {
        const info = classifyTool(ev.toolName, ev.target);
        const isExpanded = Boolean(expandedRows[idx]);
        const headline = isVi ? info.verbVi : info.verbEn;
        const detailText = info.detail || ev.summary;
        const tooltip = ev.target ? `${ev.toolName}: ${ev.target}` : `${ev.toolName} · ${ev.summary}`;
        const durLabel =
          typeof ev.durationMs === "number" && ev.durationMs >= 0
            ? formatDurationHuman(ev.durationMs, { isVi, subSecondDetail: true })
            : null;
        return (
          <div
            key={`${ev.step}-${ev.toolName}-${idx}`}
            className={`tool-activity-item ${!ev.ok ? "is-error" : ""}`}
          >
            <button
              type="button"
              className="tool-activity-row"
              title={tooltip}
              onClick={() =>
                setExpandedRows((prev) => ({ ...prev, [idx]: !prev[idx] }))
              }
            >
              <span className={`tool-activity-row-icon ${!ev.ok ? "is-error" : ""}`}>
                {renderKindIcon(info.kind, ev.toolName, 12)}
              </span>
              <span className="tool-activity-row-text">
                <span className="tool-activity-verb">{headline}</span>
                {detailText && (
                  <span className="tool-activity-arg mono">{detailText}</span>
                )}
              </span>
              {durLabel && (
                <span className="tool-activity-duration mono">{durLabel}</span>
              )}
              {!ev.ok && (
                <span className="tool-activity-err-badge">
                  {formatErrorBadge(ev.summary, isVi)}
                </span>
              )}
            </button>

            {isExpanded && (
              <div className="tool-activity-detail">
                <div className="tool-activity-detail-meta mono">
                  <span>{ev.toolName}</span>
                  {info.filePathCandidate && onOpenFileLink && (
                    <button
                      type="button"
                      className="tool-activity-open-btn"
                      onClick={() =>
                        onOpenFileLink({ path: info.filePathCandidate! })
                      }
                    >
                      {isVi ? "Mở tệp" : "Open file"}
                    </button>
                  )}
                </div>
                {ev.target && (
                  <div className="tool-activity-detail-line mono">{ev.target}</div>
                )}
                {ev.summary && (
                  <div className="tool-activity-detail-line mono muted">{ev.summary}</div>
                )}
              </div>
            )}
          </div>
        );
      })}

      {runningTool && runningInfo && (
        <div className="tool-activity-item is-running">
          <div className="tool-activity-row static">
            <span className="tool-activity-row-icon running">
              <Loader2 size={12} className="chat-spin" />
            </span>
            <span className="tool-activity-row-text">
              <span className="tool-activity-verb">
                {isVi ? runningInfo.verbVi : runningInfo.verbEn}
              </span>
              {runningInfo.detail && (
                <span className="tool-activity-arg mono">{runningInfo.detail}</span>
              )}
            </span>
          </div>
        </div>
      )}
    </>
  );
});

export const ToolActivityCard = memo(function ToolActivityCard({
  tools,
  runningTool = null,
  defaultOpen = false,
  isVi = true,
  onOpenFileLink,
}: {
  tools: ToolExecutionEventItem[];
  runningTool?: RunningToolInfo | null;
  defaultOpen?: boolean;
  isVi?: boolean;
  onOpenFileLink?: (target: FileLinkTarget) => void;
}) {
  const [open, setOpen] = useState(defaultOpen);

  const summaryInfo = useMemo(
    () => buildSummaryHeader(tools, runningTool, isVi),
    [tools, runningTool, isVi],
  );
  const errorCount = useMemo(() => tools.filter((ev) => !ev.ok).length, [tools]);

  if (tools.length === 0 && !runningTool) return null;

  return (
    <div className="tool-activity-card">
      <button
        type="button"
        className="tool-activity-toggle"
        onClick={() => setOpen((prev) => !prev)}
        aria-expanded={open}
      >
        <span className="tool-activity-head-icon">
          {renderKindIcon(summaryInfo.primaryKind, undefined, 13)}
        </span>
        <span className="tool-activity-head-text">{summaryInfo.text}</span>
        {errorCount > 0 && (
          <span className="tool-activity-err-badge">
            {isVi ? `${errorCount} lỗi` : `${errorCount} err`}
          </span>
        )}
        <span className="tool-activity-chevron">
          {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
        </span>
      </button>

      {open && (
        <div className="tool-activity-list">
          <ToolExecutionRows
            tools={tools}
            runningTool={runningTool}
            isVi={isVi}
            onOpenFileLink={onOpenFileLink}
          />
        </div>
      )}
    </div>
  );
});
