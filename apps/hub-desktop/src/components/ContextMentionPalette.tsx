import { useEffect, useRef } from "react";
import { MessageSquare } from "lucide-react";
import type { AssistantProjectItem, AssistantThread, ProjectTreeEntry } from "../lib/api";
import { FileTypeIcon } from "./FileTypeIcon";

export type ContextMentionTab = "all" | "files" | "threads";

export interface ActiveContextMention {
  start: number;
  end: number;
  query: string;
}

export type ContextMentionOption =
  | { kind: "file"; entry: ProjectTreeEntry }
  | { kind: "thread"; thread: AssistantThread; projectName: string | null };

function foldVi(input: string): string {
  return input
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/đ/g, "d");
}

/**
 * Phát hiện token `@...` đang gõ ngay trước con trỏ (ở đầu dòng hoặc sau khoảng trắng).
 * Không kích hoạt giữa địa chỉ email kiểu `user@domain.com`.
 */
export function findActiveContextMention(
  text: string,
  caretPos: number,
): ActiveContextMention | null {
  const safeCaret = Math.max(0, Math.min(caretPos, text.length));
  const before = text.slice(0, safeCaret);
  const match = before.match(/(?:^|\s)@([^\s@]*)$/);
  if (!match) return null;
  const query = match[1] ?? "";
  const start = safeCaret - query.length - 1;
  return { start, end: safeCaret, query };
}

function formatShortTime(tsMs: number, isVi: boolean): string {
  const diffSec = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diffSec < 60) return isVi ? "vừa xong" : "now";
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return isVi ? `${diffMin}p` : `${diffMin}m`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return isVi ? `${diffHr}g` : `${diffHr}h`;
  const diffDay = Math.floor(diffHr / 24);
  return isVi ? `${diffDay}n` : `${diffDay}d`;
}

function formatCompactBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function filterContextFiles(
  files: ProjectTreeEntry[],
  query: string,
  limit = 16,
): ProjectTreeEntry[] {
  const q = foldVi(query.trim());
  if (!q) return files.slice(0, limit);
  const nameStarts: ProjectTreeEntry[] = [];
  const nameContains: ProjectTreeEntry[] = [];
  const pathContains: ProjectTreeEntry[] = [];
  for (const f of files) {
    const nameF = foldVi(f.name);
    const pathF = foldVi(f.path);
    if (nameF.startsWith(q)) {
      nameStarts.push(f);
    } else if (nameF.includes(q)) {
      nameContains.push(f);
    } else if (pathF.includes(q)) {
      pathContains.push(f);
    }
  }
  return [...nameStarts, ...nameContains, ...pathContains].slice(0, limit);
}

export function filterContextThreads(
  threads: AssistantThread[],
  excludeThreadId: string | null,
  query: string,
  limit = 12,
): AssistantThread[] {
  const q = foldVi(query.trim());
  const pool = excludeThreadId
    ? threads.filter((th) => th.threadId !== excludeThreadId)
    : threads;
  if (!q) return pool.slice(0, limit);
  const starts: AssistantThread[] = [];
  const contains: AssistantThread[] = [];
  for (const th of pool) {
    const titleF = foldVi(th.title);
    if (titleF.startsWith(q)) {
      starts.push(th);
    } else if (titleF.includes(q) || th.threadId.toLowerCase().includes(q)) {
      contains.push(th);
    }
  }
  return [...starts, ...contains].slice(0, limit);
}

export function ContextMentionPalette({
  tab,
  onTabChange,
  hasActiveProject,
  loadingFiles,
  files,
  threads,
  projectsById,
  activeIndex,
  query,
  isVi,
  onHover,
  onSelect,
}: {
  tab: ContextMentionTab;
  onTabChange: (tab: ContextMentionTab) => void;
  hasActiveProject: boolean;
  loadingFiles: boolean;
  files: ProjectTreeEntry[];
  threads: AssistantThread[];
  projectsById: Map<string, AssistantProjectItem>;
  activeIndex: number;
  query: string;
  isVi: boolean;
  onHover: (idx: number) => void;
  onSelect: (option: ContextMentionOption) => void;
}) {
  const activeRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    activeRef.current?.scrollIntoView({ block: "nearest" });
  }, [activeIndex]);

  const showFiles = tab === "all" || tab === "files";
  const showThreads = tab === "all" || tab === "threads";
  const visibleFiles = showFiles ? files : [];
  const visibleThreads = showThreads ? threads : [];

  const flatOptions: ContextMentionOption[] = [
    ...visibleFiles.map((entry): ContextMentionOption => ({ kind: "file", entry })),
    ...visibleThreads.map((thread): ContextMentionOption => ({
      kind: "thread",
      thread,
      projectName: thread.projectId ? (projectsById.get(thread.projectId)?.name ?? null) : null,
    })),
  ];

  // Nếu người dùng đang gõ dài mà không khớp gì ở tab `all` thì ẩn nhẹ để tránh che khung chat.
  if (tab === "all" && query.length > 0 && flatOptions.length === 0 && !loadingFiles) {
    return null;
  }

  let runningIdx = 0;

  return (
    <div
      className="skill-mention-palette context-mention-palette"
      role="listbox"
      aria-label={isVi ? "Tham chiếu tệp hoặc hội thoại (@)" : "Mention file or conversation (@)"}
    >
      <div className="context-mention-head">
        <div className="context-mention-tabs" role="tablist">
          {(
            [
              ["all", isVi ? "Tất cả" : "All"],
              ["files", isVi ? "Tệp" : "Files"],
              ["threads", isVi ? "Hội thoại" : "Chats"],
            ] as Array<[ContextMentionTab, string]>
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={tab === id}
              className={`context-mention-tab${tab === id ? " active" : ""}`}
              onMouseDown={(e) => {
                e.preventDefault();
                onTabChange(id);
              }}
            >
              {label}
            </button>
          ))}
        </div>
        <span className="context-mention-hint mono">
          {isVi ? "↑↓ chọn · Enter/Tab chèn · Esc đóng" : "↑↓ move · Enter/Tab insert · Esc close"}
        </span>
      </div>

      <div className="skill-mention-list">
        {showFiles && (
          <>
            {(tab === "all" || tab === "files") && (
              <div className="context-mention-group-label">
                {isVi ? "Tệp trong dự án" : "Project files"}
              </div>
            )}
            {!hasActiveProject ? (
              <div className="skill-mention-empty">
                {isVi
                  ? "Chọn một dự án để gợi ý và đính kèm tệp bằng @"
                  : "Select a project to search and mention files with @"}
              </div>
            ) : loadingFiles && visibleFiles.length === 0 ? (
              <div className="skill-mention-empty">
                {isVi ? "Đang tìm tệp..." : "Searching files..."}
              </div>
            ) : visibleFiles.length === 0 ? (
              tab === "files" ? (
                <div className="skill-mention-empty">
                  {isVi ? "Không tìm thấy tệp khớp từ khóa." : "No matching project files."}
                </div>
              ) : null
            ) : (
              visibleFiles.map((entry) => {
                const idx = runningIdx++;
                const isActive = idx === activeIndex;
                const dirHint = entry.path.includes("/")
                  ? entry.path.slice(0, entry.path.lastIndexOf("/"))
                  : "";
                return (
                  <button
                    key={`file:${entry.path}`}
                    ref={isActive ? activeRef : null}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    className={`skill-mention-item ${isActive ? "active" : ""}`}
                    onMouseEnter={() => onHover(idx)}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      onSelect({ kind: "file", entry });
                    }}
                  >
                    <FileTypeIcon name={entry.name} size={14} />
                    <span className="skill-mention-name">{entry.name}</span>
                    {dirHint && <span className="skill-mention-desc mono">{dirHint}</span>}
                    <span className="skill-mention-source mono">
                      {formatCompactBytes(entry.sizeBytes) || (isVi ? "Tệp" : "File")}
                    </span>
                  </button>
                );
              })
            )}
          </>
        )}

        {showThreads && (
          <>
            {(tab === "all" || tab === "threads") && (
              <div className="context-mention-group-label">
                {isVi ? "Cuộc trò chuyện" : "Conversations"}
              </div>
            )}
            {visibleThreads.length === 0 ? (
              <div className="skill-mention-empty">
                {isVi ? "Không có cuộc trò chuyện khác phù hợp." : "No matching conversations."}
              </div>
            ) : (
              visibleThreads.map((thread) => {
                const idx = runningIdx++;
                const isActive = idx === activeIndex;
                const projectName = thread.projectId
                  ? (projectsById.get(thread.projectId)?.name ?? null)
                  : null;
                return (
                  <button
                    key={`thread:${thread.threadId}`}
                    ref={isActive ? activeRef : null}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    className={`skill-mention-item ${isActive ? "active" : ""}`}
                    onMouseEnter={() => onHover(idx)}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      onSelect({ kind: "thread", thread, projectName });
                    }}
                  >
                    <MessageSquare size={14} className="skill-mention-icon" />
                    <span className="skill-mention-name context-mention-truncate">
                      {thread.title}
                    </span>
                    <span className="skill-mention-desc">
                      {projectName ? `${projectName} · ` : ""}
                      {isVi ? `${thread.messageCount} tin` : `${thread.messageCount} msg`}
                    </span>
                    <span className="skill-mention-source">
                      {formatShortTime(thread.updatedAtMs, isVi)}
                    </span>
                  </button>
                );
              })
            )}
          </>
        )}
      </div>
    </div>
  );
}
