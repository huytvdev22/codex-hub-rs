import {
  ClipboardEvent,
  DragEvent,
  KeyboardEvent,
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import {
  AlertCircle,
  ArrowDown,
  ArrowUp,
  Bot,
  Box,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  ChevronsDownUp,
  ChevronsUpDown,
  Copy,
  FileDiff,
  FileText,
  Folder,
  FolderOpen,
  FolderPlus,
  GitFork,
  ImagePlus,
  Loader2,
  MessageSquare,
  Mic,
  Monitor,
  MoreHorizontal,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRightOpen,
  Paperclip,
  Pause,
  Pencil,
  Pin,
  Play,
  Plus,
  RotateCcw,
  Search,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Square,
  Terminal,
  Volume2,
  X,
} from "lucide-react";
import { AgentIcon } from "./AgentIcon";
import {
  AgentProfileItem,
  AssistantMessageItem,
  AssistantProjectItem,
  AssistantThread,
  AsyncJobItem,
  ChatAttachmentItem,
  DesktopChatQuoteInput,
  DesktopImageInput,
  fetchAssistantMediaBlobUrl,
  GitDiffFileItem,
  hubApi,
  McpServer,
  ModelItem,
  pickProjectFolder,
  ProjectTreeEntry,
  SkillsSnapshot,
  StepChecklistItem,
  streamAssistantChat,
  streamAssistantSideQuestion,
  SttStatus,
  subscribeAssistantEvents,
  ToolExecutionEventItem,
  TtsStatus,
  UsageFooterSettings,
} from "../lib/api";
import { LiveVoiceDictation, VoiceDictationState } from "../lib/voiceRecorder";
import { StreamingTtsPlayer, TtsPlaybackState } from "../lib/ttsPlayer";
import type { SettingsSectionId } from "../pages/SettingsPage";
import { useI18n } from "../lib/i18n";
import { parseFileRefSpec } from "../lib/fileRef";
import {
  ChatCommandPalette,
  filterSlashCommands,
  SLASH_COMMANDS,
  SlashCommandDef,
} from "./ChatCommandPalette";
import { ChatMessageNavigator, ChatTurnAnchor } from "./ChatMessageNavigator";
import { ChatQueueBar } from "./ChatQueueBar";
import { ChatSelectionToolbar, ChatTextSelectionPayload } from "./ChatSelectionToolbar";
import { CompactQuotePill } from "./CompactQuotePill";
import {
  loadSavedSideQuestionModel,
  saveSideQuestionModel,
  SideQuestionMessage,
  SideQuestionPanel,
  SideQuestionSessionState,
} from "./SideQuestionPanel";
import {
  buildDollarMentionEntries,
  DollarMentionEntry,
  extractMentionedSkills,
  filterDollarMentions,
  findActiveSkillMention,
  SkillMentionPalette,
  tokenizeInlineMentions,
} from "./SkillMentionPalette";
import {
  ContextMentionOption,
  ContextMentionPalette,
  ContextMentionTab,
  filterContextFiles,
  filterContextThreads,
  findActiveContextMention,
} from "./ContextMentionPalette";
import { DotsGridSpinner, LiveStepsCard } from "./LiveStepsCard";
import { formatDurationHuman } from "../lib/formatDuration";
import { FileTypeIcon } from "./FileTypeIcon";
import { ThreadContextMenu } from "./ThreadContextMenu";
import { ProjectContextMenu } from "./ProjectContextMenu";
import { FileLinkTarget, MarkdownView } from "./MarkdownView";
import { ImageContextMenu, ImageLightbox } from "./ImageLightbox";
import { ModelThinkingPicker } from "./ModelThinkingPicker";
import { RunningToolInfo, ToolActivityCard } from "./ToolActivityCard";
import { WorkspaceSidePane } from "./WorkspaceSidePane";

type SourceFilter = "all" | "desktop" | "telegram" | "cron";

interface LocalSystemCard {
  id: string;
  kind?: string;
  title: string;
  body?: string;
  rows?: Array<{ label: string; value: string; badge?: "ready" | "warning" | "error" | "neutral" }>;
  actions?: Array<{ label: string; cmd?: string; onClick?: () => void; primary?: boolean }>;
}

interface LiveTurnState {
  turnId: string;
  source: string;
  model: string;
  startedAtMs: number;
  phase: string;
  focus: string;
  steps: StepChecklistItem[];
  tools: ToolExecutionEventItem[];
  runningTool: RunningToolInfo | null;
  attachments: ChatAttachmentItem[];
}

const PAGE_SIZE = 30;
const MAX_IMAGES = 4;
const MAX_QUOTES = 5;
const MAX_QUOTE_TEXT_CHARS = 2400;
const MAX_IMAGE_BYTES = 8 * 1024 * 1024;
const VALID_EFFORTS = new Set(["", "low", "medium", "high", "xhigh"]);

function parseQuoteMessageId(relPath?: string | null): number | null {
  if (!relPath || !relPath.startsWith("msg:")) return null;
  const num = Number(relPath.slice(4));
  return Number.isFinite(num) && num > 0 ? num : null;
}

function dedupeChatAttachments(list: ChatAttachmentItem[]): ChatAttachmentItem[] {
  if (list.length <= 1) return list;
  const result: ChatAttachmentItem[] = [];
  const indexByPath = new Map<string, number>();
  for (const item of list) {
    const normPath = (item.relativePath ?? "").trim().replace(/\\/g, "/");
    if (!normPath) {
      result.push(item);
      continue;
    }
    const existingIdx = indexByPath.get(normPath);
    if (existingIdx !== undefined) {
      const existing = result[existingIdx];
      const incomingCaption = typeof item.caption === "string" && item.caption.trim().length > 0
        ? item.caption
        : existing.caption;
      const mergedPreview = existing.previewUrl ?? item.previewUrl ?? null;
      const mergedSize = existing.sizeBytes > 0 ? existing.sizeBytes : item.sizeBytes;
      result[existingIdx] = {
        ...existing,
        caption: incomingCaption,
        previewUrl: mergedPreview,
        sizeBytes: mergedSize,
      };
      continue;
    }
    indexByPath.set(normPath, result.length);
    result.push(item);
  }
  return result;
}

function formatRelativeTime(tsMs: number, isVi: boolean): string {
  const diffSec = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diffSec < 60) return isVi ? "vừa xong" : "just now";
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return isVi ? `${diffMin}p` : `${diffMin}m`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return isVi ? `${diffHr}g` : `${diffHr}h`;
  const diffDay = Math.floor(diffHr / 24);
  return isVi ? `${diffDay}n` : `${diffDay}d`;
}

function formatBytes(bytes: number): string {
  if (!bytes) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatBgElapsed(startedAtMs: number, nowMs: number): string {
  const sec = Math.max(0, Math.floor((nowMs - startedAtMs) / 1000));
  if (sec < 60) return `${sec}s`;
  const min = Math.floor(sec / 60);
  const rem = sec % 60;
  return `${min}m ${String(rem).padStart(2, "0")}s`;
}

function sourceLabel(src?: string): string {
  const s = (src || "desktop").toLowerCase();
  if (s === "telegram") return "TG";
  if (s === "cron") return "CRON";
  if (s === "api") return "API";
  return "DESK";
}

function sourceBadgeClass(src?: string): string {
  const s = (src || "desktop").toLowerCase();
  if (s === "telegram") return "chat-src-badge tg";
  if (s === "cron") return "chat-src-badge cron";
  return "chat-src-badge desk";
}

function parseToolSummary(raw?: string | null): {
  tools: ToolExecutionEventItem[];
  steps: StepChecklistItem[];
  changedFiles: string[] | null;
  interrupted: boolean;
  turnError: boolean;
  errorMessage: string | null;
  turnId: string | null;
  waitingAsyncJobs: string[];
  originTurnId: string | null;
  originMessageId: number | null;
  asyncJobIds: string[];
} {
  const empty = {
    tools: [] as ToolExecutionEventItem[],
    steps: [] as StepChecklistItem[],
    changedFiles: null as string[] | null,
    interrupted: false,
    turnError: false,
    errorMessage: null as string | null,
    turnId: null as string | null,
    waitingAsyncJobs: [] as string[],
    originTurnId: null as string | null,
    originMessageId: null as number | null,
    asyncJobIds: [] as string[],
  };
  if (!raw) return empty;
  try {
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      return {
        ...empty,
        tools: parsed.filter(
          (x): x is ToolExecutionEventItem =>
            typeof x === "object" && x !== null && typeof x.toolName === "string",
        ),
      };
    }
    if (parsed && typeof parsed === "object") {
      const rec = parsed as {
        tools?: unknown;
        steps?: unknown;
        changedFiles?: unknown;
        interrupted?: unknown;
        turnError?: unknown;
        errorMessage?: unknown;
        turnId?: unknown;
        waitingAsyncJobs?: unknown;
        originTurnId?: unknown;
        originMessageId?: unknown;
        asyncJobIds?: unknown;
      };
      const tools = Array.isArray(rec.tools)
        ? rec.tools.filter(
            (x): x is ToolExecutionEventItem =>
              typeof x === "object" && x !== null && typeof (x as ToolExecutionEventItem).toolName === "string",
          )
        : [];
      const steps = Array.isArray(rec.steps)
        ? rec.steps.filter(
            (x): x is StepChecklistItem =>
              typeof x === "object" &&
              x !== null &&
              typeof (x as StepChecklistItem).title === "string" &&
              typeof (x as StepChecklistItem).status === "string",
          )
        : [];
      const changedFiles = Array.isArray(rec.changedFiles)
        ? rec.changedFiles
            .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
            .map((x) => x.replace(/\\/g, "/"))
        : null;
      const toStrArr = (v: unknown) =>
        Array.isArray(v)
          ? v.filter((x): x is string => typeof x === "string" && x.trim().length > 0)
          : [];
      return {
        tools,
        steps,
        changedFiles,
        interrupted: rec.interrupted === true,
        turnError: rec.turnError === true,
        errorMessage:
          typeof rec.errorMessage === "string" && rec.errorMessage.trim()
            ? rec.errorMessage.trim()
            : null,
        turnId: typeof rec.turnId === "string" && rec.turnId.trim() ? rec.turnId.trim() : null,
        waitingAsyncJobs: toStrArr(rec.waitingAsyncJobs),
        originTurnId:
          typeof rec.originTurnId === "string" && rec.originTurnId.trim()
            ? rec.originTurnId.trim()
            : null,
        originMessageId:
          typeof rec.originMessageId === "number" && Number.isFinite(rec.originMessageId)
            ? rec.originMessageId
            : null,
        asyncJobIds: toStrArr(rec.asyncJobIds),
      };
    }
  } catch {
    // Có thể là tóm tắt chuỗi cũ không phải JSON.
  }
  return empty;
}

function formatJobDurationLabel(job: AsyncJobItem, nowMs: number): string {
  if (job.status === "running") {
    return formatBgElapsed(job.startedAtMs, nowMs);
  }
  if (typeof job.elapsedMs === "number" && job.elapsedMs > 0) {
    return `${(job.elapsedMs / 1000).toFixed(1)}s`;
  }
  if (job.finishedAtMs && job.startedAtMs && job.finishedAtMs > job.startedAtMs) {
    return `${((job.finishedAtMs - job.startedAtMs) / 1000).toFixed(1)}s`;
  }
  return "";
}

function InlineAsyncJobsList({
  jobIds,
  jobsMap,
  nowMs,
  cancelingJobIds,
  isVi,
  onCancelJob,
  headerLabel,
  originTurnLabel,
}: {
  jobIds: string[];
  jobsMap: Record<string, AsyncJobItem>;
  nowMs: number;
  cancelingJobIds: Record<string, boolean>;
  isVi: boolean;
  onCancelJob?: (jobId: string) => void;
  headerLabel?: string;
  originTurnLabel?: string | null;
}) {
  if (jobIds.length === 0) return null;
  const doneCount = jobIds.filter((id) => jobsMap[id]?.status === "completed").length;
  return (
    <div className="chat-inline-async-jobs">
      <div className="chat-inline-async-head">
        <span>
          {headerLabel ||
            (isVi
              ? `Tác vụ nền (${doneCount}/${jobIds.length} hoàn tất)`
              : `Background tasks (${doneCount}/${jobIds.length} done)`)}
        </span>
        {originTurnLabel && (
          <span className="mono">{`origin: ${originTurnLabel.slice(0, 10)}…`}</span>
        )}
      </div>
      {jobIds.map((jobId) => {
        const job = jobsMap[jobId];
        const status = job?.status ?? "unknown";
        const isRunning = status === "running";
        const isDone = status === "completed";
        const isFailed = status === "failed" || status === "timed_out";
        const isInterrupted = status === "interrupted";
        const isCanceled = status === "canceled";
        const dotClass = isDone
          ? "is-done"
          : isRunning
            ? "is-running"
            : isFailed
              ? "is-failed"
              : isInterrupted
                ? "is-interrupted"
                : "is-canceled";
        const dur = job ? formatJobDurationLabel(job, nowMs) : "";
        const label = job?.purpose?.trim() || "";
        const cmdText = job?.cmd || jobId;
        const statusBadge = isDone
          ? job?.exitCode != null
            ? `exit ${job.exitCode}`
            : "ok"
          : isInterrupted
            ? "interrupted"
            : isFailed
              ? status === "timed_out"
                ? "timeout"
                : job?.exitCode != null
                  ? `exit ${job.exitCode}`
                  : "failed"
              : isCanceled
                ? "canceled"
                : "";
        const cmdTooltip = job
          ? `${label ? `${label}\n` : ""}${job.cmd}\nID: ${job.id}${job.exitCode != null ? ` · exit=${job.exitCode}` : ""}${job.outputTail ? `\n${job.outputTail.slice(-240)}` : ""}`
          : jobId;
        return (
          <div key={jobId} className="chat-inline-async-row">
            <span className={`chat-inline-async-dot ${dotClass}`} aria-hidden="true">
              {isRunning ? (
                <Loader2 size={12} className="chat-spin" />
              ) : isDone ? (
                <Check size={9} strokeWidth={2.8} />
              ) : isFailed ? (
                <AlertCircle size={10} strokeWidth={2.4} />
              ) : (
                <RotateCcw size={9} strokeWidth={2.4} />
              )}
            </span>
            {!isInterrupted && label ? (
              <>
                <span className="chat-inline-async-purpose is-expanded" title={cmdTooltip}>
                  {label}
                </span>
                <span className="chat-bg-job-id mono">{jobId}</span>
              </>
            ) : (
              <>
                {label && (
                  <span className="chat-inline-async-purpose" title={label}>
                    {label}
                  </span>
                )}
                <code className="chat-inline-async-cmd mono" title={cmdTooltip}>
                  {isInterrupted
                    ? isVi
                      ? `${jobId} · Ứng dụng đã khởi động lại khi đang chạy`
                      : `${jobId} · App restarted while running`
                    : cmdText}
                </code>
              </>
            )}
            {dur && <span className="chat-inline-async-dur mono">{dur}</span>}
            {statusBadge && (
              <span
                className={`chat-msg-source-pill ${
                  isDone ? "async" : isFailed ? "danger" : "warn"
                }`}
              >
                {statusBadge}
              </span>
            )}
            {isRunning && onCancelJob && (
              <button
                type="button"
                className="chat-bg-job-stop"
                disabled={Boolean(cancelingJobIds[jobId])}
                onClick={() => onCancelJob(jobId)}
              >
                <Square size={9} />
                <span>{isVi ? "Dừng" : "Stop"}</span>
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}

function mergeMessagesById(
  existing: AssistantMessageItem[],
  incoming: AssistantMessageItem[],
  resolvedOptimisticId?: number,
): AssistantMessageItem[] {
  const map = new Map<number, AssistantMessageItem>();
  const pendingLocal: AssistantMessageItem[] = [];
  for (const m of existing) {
    if (m.id > 0) {
      map.set(m.id, m);
    } else if (
      m.id !== resolvedOptimisticId &&
      (m.sendStatus === "error" || m.sendStatus === "sending")
    ) {
      pendingLocal.push(m);
    }
  }
  for (const m of incoming) {
    map.set(m.id, m);
  }
  const merged = Array.from(map.values()).sort((a, b) => a.id - b.id);
  return pendingLocal.length > 0 ? [...merged, ...pendingLocal] : merged;
}

const MediaAttachment = memo(function MediaAttachment({
  att,
  onPreview,
  onImageContextMenu,
  onOpenFileRef,
  onOpenThreadRef,
  uploading = false,
  error = false,
}: {
  att: ChatAttachmentItem;
  onPreview: (url: string, name: string) => void;
  onImageContextMenu?: (e: React.MouseEvent, url: string, name: string) => void;
  onOpenFileRef?: (ref: { path: string; startLine?: number; endLine?: number }) => void;
  onOpenThreadRef?: (threadId: string) => void;
  uploading?: boolean;
  error?: boolean;
}) {
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const isImage = att.kind === "image" || att.mimeType?.startsWith("image/");
  const isFileRef = att.kind === "file_ref";
  const isThreadRef = att.kind === "thread_ref";
  const displayUrl = att.previewUrl || blobUrl;

  useEffect(() => {
    if (!isImage || att.previewUrl || !att.relativePath) return;
    let active = true;
    let created: string | null = null;
    fetchAssistantMediaBlobUrl(att.relativePath)
      .then((url) => {
        if (!active) {
          URL.revokeObjectURL(url);
          return;
        }
        created = url;
        setBlobUrl(url);
      })
      .catch(() => {
        if (active) setFailed(true);
      });
    return () => {
      active = false;
      if (created) URL.revokeObjectURL(created);
    };
  }, [att.previewUrl, att.relativePath, isImage]);

  if (isFileRef) {
    const parsed = parseFileRefSpec(att.relativePath || att.fileName);
    return (
      <button
        type="button"
        className="chat-file-chip is-ref"
        title={att.relativePath}
        onClick={() =>
          onOpenFileRef?.({
            path: parsed.path,
            startLine: parsed.startLine,
            endLine: parsed.endLine,
          })
        }
      >
        <FileTypeIcon name={parsed.path || att.fileName} size={13} />
        <span className="mono">{parsed.path}</span>
        {parsed.lineLabel && (
          <span className="chat-chip-line-range mono">:{parsed.lineLabel}</span>
        )}
      </button>
    );
  }

  if (isThreadRef) {
    return (
      <button
        type="button"
        className="chat-file-chip is-thread-ref"
        title={`${att.fileName}${att.caption ? ` · ${att.caption}` : ""}`}
        onClick={() => onOpenThreadRef?.(att.relativePath)}
      >
        <MessageSquare size={13} />
        <span className="chat-chip-label">{att.fileName}</span>
        {att.caption && <span className="chat-muted">{att.caption}</span>}
      </button>
    );
  }

  if (!isImage) {
    return (
      <div className="chat-file-chip">
        <FileText size={14} />
        <span className="mono">{att.fileName}</span>
        {att.sizeBytes > 0 && <span className="chat-muted">{formatBytes(att.sizeBytes)}</span>}
      </div>
    );
  }

  if (failed && !displayUrl) {
    return (
      <div className="chat-file-chip">
        <ImagePlus size={14} />
        <span>{att.fileName}</span>
      </div>
    );
  }

  return (
    <button
      type="button"
      className={`chat-img-thumb-btn${error ? " is-error" : ""}`}
      onClick={() => displayUrl && onPreview(displayUrl, att.fileName)}
      onContextMenu={(e) => {
        if (!displayUrl || !onImageContextMenu) return;
        e.preventDefault();
        e.stopPropagation();
        onImageContextMenu(e, displayUrl, att.fileName);
      }}
      title={att.caption ?? att.fileName}
    >
      {displayUrl ? (
        <img src={displayUrl} alt={att.caption ?? att.fileName} className="chat-img-thumb" />
      ) : (
        <div className="chat-img-skeleton" />
      )}
      {uploading && (
        <div className="chat-img-overlay" aria-hidden="true">
          <Loader2 size={18} className="spin" />
        </div>
      )}
      {!uploading && error && (
        <div className="chat-img-overlay is-error" aria-hidden="true">
          <AlertCircle size={18} />
        </div>
      )}
    </button>
  );
});

const READ_ONLY_WORKSPACE_TOOLS = new Set([
  "read_file",
  "list_dir",
  "search_files",
  "grep_code",
  "session_search",
  "memory_manage",
  "tool_search",
  "tools.describe",
  "skills.describe",
  "view_image",
  "request_user_input",
  "assistant_send_photo",
  "assistant_send_file",
]);

function turnMayHaveModifiedWorkspace(tools: ToolExecutionEventItem[]): boolean {
  if (tools.length === 0) return false;
  return tools.some((t) => {
    const raw = (t.toolName || "").trim().toLowerCase();
    const bare = raw.startsWith("functions.") ? raw.slice("functions.".length) : raw;
    return !READ_ONLY_WORKSPACE_TOOLS.has(bare);
  });
}

const MessageRow = memo(function MessageRow({
  m,
  isLastAssistant,
  isHighlighted = false,
  sending,
  showTokenSpeed = true,
  projectGitStats,
  projectGitFiles,
  mentionSkillMap,
  mentionMcpMap,
  threadAsyncJobsMap,
  bgElapsedNow = 0,
  cancelingJobIds,
  isJoinedContinuation = false,
  hasJoinedContinuationAfter = false,
  onCancelBgJob,
  onSendQuickPrompt,
  onPreview,
  onImageContextMenu,
  onRegenerate,
  onReusePrompt,
  onRetrySend,
  onDismissFailed,
  onOpenFileLink,
  onOpenThreadRef,
  onForkFromMessage,
  onViewChanges,
  onResumeCheckpoint,
  retryPromptText,
  onJumpToMessage,
  ttsActiveState,
  ttsSpeed = 1.0,
  onToggleSpeak,
  onPauseResumeTts,
  onCycleTtsSpeed,
}: {
  m: AssistantMessageItem;
  isLastAssistant: boolean;
  isHighlighted?: boolean;
  sending: boolean;
  showTokenSpeed?: boolean;
  projectGitStats: {
    isGitRepo: boolean;
    dirtyCount: number;
    totalAdded: number;
    totalDeleted: number;
  } | null;
  projectGitFiles: GitDiffFileItem[];
  mentionSkillMap?: ReadonlyMap<string, string>;
  mentionMcpMap?: ReadonlyMap<string, string>;
  threadAsyncJobsMap?: Record<string, AsyncJobItem>;
  bgElapsedNow?: number;
  cancelingJobIds?: Record<string, boolean>;
  isJoinedContinuation?: boolean;
  hasJoinedContinuationAfter?: boolean;
  onCancelBgJob?: (jobId: string) => void;
  onSendQuickPrompt?: (text: string, threadId: string) => void;
  onPreview: (url: string, name: string) => void;
  onImageContextMenu?: (e: React.MouseEvent, url: string, name: string) => void;
  onRegenerate: (messageId: number) => void;
  onReusePrompt: (text: string) => void;
  onRetrySend?: (msg: AssistantMessageItem) => void;
  onDismissFailed?: (msgId: number) => void;
  onOpenFileLink: (target: FileLinkTarget) => void;
  onOpenThreadRef: (threadId: string) => void;
  onForkFromMessage: (messageId: number) => void;
  onViewChanges: (opts?: { scope?: "session" | "git"; files?: string[] }) => void;
  onResumeCheckpoint?: (threadId: string) => void;
  retryPromptText?: string | null;
  onJumpToMessage?: (msgId: number) => void;
  ttsActiveState?: TtsPlaybackState;
  ttsSpeed?: number;
  onToggleSpeak?: (msgId: number, text: string, anchor: HTMLElement) => void;
  onPauseResumeTts?: () => void;
  onCycleTtsSpeed?: (msgId: number, text: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [copied, setCopied] = useState(false);
  const [userExpanded, setUserExpanded] = useState(false);
  const isUser = m.role === "user";
  const userLineCount = useMemo(() => (isUser ? m.content.split("\n").length : 0), [isUser, m.content]);
  const isLongUserMsg = isUser && (m.content.length > 420 || userLineCount > 8);
  const {
    tools,
    steps,
    changedFiles,
    interrupted,
    turnError,
    errorMessage,
    turnId: msgTurnId,
    waitingAsyncJobs,
    asyncJobIds,
  } = useMemo(
    () =>
      isUser
        ? {
            tools: [],
            steps: [],
            changedFiles: null,
            interrupted: false,
            turnError: false,
            errorMessage: null,
            turnId: null,
            waitingAsyncJobs: [],
            asyncJobIds: [],
          }
        : parseToolSummary(m.toolSummary),
    [isUser, m.toolSummary],
  );
  const safeJobsMap = threadAsyncJobsMap ?? {};
  const waitingRunningCount = useMemo(
    () => waitingAsyncJobs.filter((id) => safeJobsMap[id]?.status === "running").length,
    [waitingAsyncJobs, safeJobsMap],
  );
  const hasFailedOrInterruptedWaiting = useMemo(
    () =>
      waitingAsyncJobs.some((id) => {
        const st = safeJobsMap[id]?.status;
        return st === "failed" || st === "timed_out" || st === "interrupted";
      }),
    [waitingAsyncJobs, safeJobsMap],
  );
  const showWaitingRecoveryBar =
    !isUser &&
    hasFailedOrInterruptedWaiting &&
    waitingRunningCount === 0 &&
    !hasJoinedContinuationAfter &&
    !sending &&
    Boolean(onSendQuickPrompt);
  const isCheckpointInterrupted =
    !isUser &&
    !turnError &&
    (interrupted ||
      m.content.startsWith("Lượt chạy bị gián đoạn") ||
      m.content.startsWith("Đã dừng giữa chừng"));
  const sessionMatchedFiles = useMemo(() => {
    if (!changedFiles || changedFiles.length === 0) return [];
    const set = new Set(changedFiles);
    return projectGitFiles.filter((f) => set.has(f.path.replace(/\\/g, "/")));
  }, [changedFiles, projectGitFiles]);
  const sessionAdded = useMemo(
    () => sessionMatchedFiles.reduce((acc, f) => acc + f.added, 0),
    [sessionMatchedFiles],
  );
  const sessionDeleted = useMemo(
    () => sessionMatchedFiles.reduce((acc, f) => acc + f.deleted, 0),
    [sessionMatchedFiles],
  );
  const hasExplicitSessionChanges = changedFiles !== null && changedFiles.length > 0;
  const showLegacyGitBar = Boolean(
    changedFiles === null &&
      isLastAssistant &&
      projectGitStats?.isGitRepo &&
      projectGitStats.dirtyCount > 0 &&
      turnMayHaveModifiedWorkspace(tools),
  );
  const showChangesBar = Boolean(projectGitStats?.isGitRepo && (hasExplicitSessionChanges || showLegacyGitBar));
  const workedLabel =
    typeof m.workedMs === "number" && m.workedMs > 0
      ? isVi
        ? `Đã làm trong ${formatDurationHuman(m.workedMs, { isVi })}`
        : `Worked ${formatDurationHuman(m.workedMs, { isVi })}`
      : null;
  const outputTps = useMemo(() => {
    if (
      typeof m.outputTokensPerSec === "number" &&
      Number.isFinite(m.outputTokensPerSec) &&
      m.outputTokensPerSec > 0
    ) {
      return m.outputTokensPerSec;
    }
    if (
      typeof m.outputTokens === "number" &&
      m.outputTokens > 0 &&
      typeof m.generationMs === "number" &&
      m.generationMs > 0
    ) {
      return Math.round((m.outputTokens / (m.generationMs / 1000)) * 10) / 10;
    }
    return null;
  }, [m.outputTokensPerSec, m.outputTokens, m.generationMs]);
  const outputTpsTooltip = useMemo(() => {
    if (outputTps == null) return undefined;
    const parts: string[] = [
      isVi ? `Tốc độ sinh: ${outputTps.toFixed(1)} tok/s` : `Output speed: ${outputTps.toFixed(1)} tok/s`,
    ];
    if (typeof m.inputTokens === "number" || typeof m.outputTokens === "number") {
      parts.push(
        isVi
          ? `Token: ${(m.inputTokens ?? 0).toLocaleString()} vào / ${(m.outputTokens ?? 0).toLocaleString()} ra`
          : `Tokens: ${(m.inputTokens ?? 0).toLocaleString()} in / ${(m.outputTokens ?? 0).toLocaleString()} out`,
      );
    }
    if (typeof m.generationMs === "number" && m.generationMs > 0) {
      parts.push(
        isVi
          ? `Thời gian sinh LLM: ${formatDurationHuman(m.generationMs, { isVi })}`
          : `LLM generation: ${formatDurationHuman(m.generationMs, { isVi })}`,
      );
    }
    if (
      typeof m.workedMs === "number" &&
      m.workedMs > 0 &&
      typeof m.outputTokens === "number" &&
      m.outputTokens > 0
    ) {
      const e2e = (m.outputTokens / (m.workedMs / 1000)).toFixed(1);
      parts.push(
        isVi
          ? `End-to-end (${formatDurationHuman(m.workedMs, { isVi })}): ${e2e} tok/s`
          : `End-to-end (${formatDurationHuman(m.workedMs, { isVi })}): ${e2e} tok/s`,
      );
    }
    return parts.join(" · ");
  }, [outputTps, m.inputTokens, m.outputTokens, m.generationMs, m.workedMs, isVi]);
  const clockText = useMemo(() => {
    try {
      return new Date(m.createdAtMs).toLocaleTimeString([], {
        hour: "2-digit",
        minute: "2-digit",
      });
    } catch {
      return "";
    }
  }, [m.createdAtMs]);
  const fullDateText = useMemo(() => {
    try {
      return new Date(m.createdAtMs).toLocaleString();
    } catch {
      return "";
    }
  }, [m.createdAtMs]);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(m.content);
    } catch {
      const ta = document.createElement("textarea");
      ta.value = m.content;
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      document.body.removeChild(ta);
    }
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };

  if (isUser) {
    const quoteAtts = (m.attachments ?? []).filter((a) => a.kind === "quote_ref");
    const otherAtts = (m.attachments ?? []).filter((a) => a.kind !== "quote_ref");
    const userAuthorLabel = isVi ? "Bạn" : "You";
    return (
      <div
        className={`chat-msg-row user${isHighlighted ? " is-highlighted" : ""}`}
        data-msg-id={m.id}
        data-msg-role="user"
        data-msg-author={userAuthorLabel}
      >
        <div className="chat-user-bubble">
          {quoteAtts.length > 0 && (
            <div className="chat-bubble-quote-pills">
              {quoteAtts.map((qa, idx) => {
                const targetMsgId = parseQuoteMessageId(qa.relativePath);
                const excerpt = qa.caption || "";
                if (!excerpt.trim()) return null;
                return (
                  <CompactQuotePill
                    key={`q-${idx}-${qa.relativePath}`}
                    text={excerpt}
                    messageId={targetMsgId}
                    onJump={onJumpToMessage}
                    jumpLabel={t("assistant.chat.jumpToQuoted")}
                  />
                );
              })}
            </div>
          )}
          <div
            className={`chat-user-text${isLongUserMsg && !userExpanded ? " collapsed" : ""}`}
          >
            {m.content.includes("$") &&
            ((mentionSkillMap && mentionSkillMap.size > 0) ||
              (mentionMcpMap && mentionMcpMap.size > 0))
              ? tokenizeInlineMentions(
                  m.content,
                  mentionSkillMap ?? new Map(),
                  mentionMcpMap ?? new Map(),
                ).map((seg, i) =>
                  seg.kind === "text" ? (
                    <span key={i}>{seg.value}</span>
                  ) : (
                    <span
                      key={i}
                      className={`chat-msg-mention is-${seg.kind}`}
                      title={
                        seg.kind === "skill"
                          ? isVi
                            ? `Kỹ năng: ${seg.canonicalName}`
                            : `Skill: ${seg.canonicalName}`
                          : isVi
                            ? `Máy chủ MCP: ${seg.canonicalName}`
                            : `MCP server: ${seg.canonicalName}`
                      }
                    >
                      {seg.value}
                    </span>
                  ),
                )
              : m.content}
          </div>
          {isLongUserMsg && (
            <button
              type="button"
              className="chat-user-expand-btn"
              onClick={() => setUserExpanded((v) => !v)}
            >
              {userExpanded ? (
                <>
                  <ChevronUp size={13} />
                  <span>{t("assistant.chat.showLess")}</span>
                </>
              ) : (
                <>
                  <ChevronDown size={13} />
                  <span>
                    {t("assistant.chat.showMore")
                      .replace("{lines}", String(userLineCount))
                      .replace("{chars}", String(m.content.length))}
                  </span>
                </>
              )}
            </button>
          )}

          {otherAtts.length > 0 && (
            <div className="chat-att-grid">
              {otherAtts.map((att, idx) => (
                <MediaAttachment
                  key={`${att.relativePath || att.fileName}-${idx}`}
                  att={att}
                  onPreview={onPreview}
                  onImageContextMenu={onImageContextMenu}
                  onOpenFileRef={(ref) => onOpenFileLink(ref)}
                  onOpenThreadRef={onOpenThreadRef}
                  uploading={m.sendStatus === "sending"}
                  error={m.sendStatus === "error"}
                />
              ))}
            </div>
          )}

          {m.sendStatus === "sending" && otherAtts.length > 0 && (
            <div className="chat-img-uploading-hint">
              <Loader2 size={12} className="spin" />
              <span>{isVi ? "Đang tải ảnh lên..." : "Uploading image(s)..."}</span>
            </div>
          )}

          {m.sendStatus === "error" && (
            <div className="chat-msg-error-bar" role="alert">
              <AlertCircle size={13} />
              <span className="chat-msg-error-text">
                {m.sendError || (isVi ? "Gửi tin nhắn thất bại." : "Failed to send message.")}
              </span>
              <div className="chat-msg-error-actions">
                {onRetrySend && m.retryPayload && (
                  <button
                    type="button"
                    className="chat-msg-error-btn"
                    onClick={() => onRetrySend(m)}
                  >
                    <RotateCcw size={11} />
                    <span>{isVi ? "Thử lại" : "Retry"}</span>
                  </button>
                )}
                {onDismissFailed && (
                  <button
                    type="button"
                    className="chat-msg-error-btn"
                    title={isVi ? "Xóa tin nhắn lỗi" : "Remove failed message"}
                    onClick={() => onDismissFailed(m.id)}
                  >
                    <X size={11} />
                  </button>
                )}
              </div>
            </div>
          )}

          <div className="chat-msg-meta-row">
            <div className="chat-msg-footer mono">
              {clockText && <span title={fullDateText}>{clockText}</span>}
              {m.source && m.source !== "desktop" && <span>· {m.source}</span>}
            </div>
            <div className="chat-msg-actions">
              <button
                type="button"
                className="chat-icon-btn"
                title={copied ? t("assistant.chat.copiedMsg") : t("assistant.chat.copyMsg")}
                onClick={() => void handleCopy()}
              >
                {copied ? <Check size={12} /> : <Copy size={12} />}
              </button>
              <button
                type="button"
                className="chat-icon-btn"
                title={t("assistant.chat.editResend")}
                onClick={() => onReusePrompt(m.content)}
              >
                <Pencil size={12} />
              </button>
            </div>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div
      className={`chat-msg-row assistant${isHighlighted ? " is-highlighted" : ""}${isJoinedContinuation ? " is-joined-continuation" : ""}`}
      data-msg-id={m.id}
      data-msg-role="assistant"
      data-msg-author={m.model || "Assistant"}
    >
      <div className="chat-assistant-row">
        {isJoinedContinuation ? (
          <div className="chat-assistant-body">
            <div className="chat-continuation-divider">
              <span
                className="chat-continuation-tag"
                title={
                  asyncJobIds.length > 0
                    ? t("assistant.chat.continuedFromBg").replace("{n}", String(asyncJobIds.length))
                    : undefined
                }
              >
                {t("assistant.chat.continuationDivider")}
              </span>
              {clockText && (
                <span className="mono chat-muted" title={fullDateText}>
                  {clockText}
                </span>
              )}
            </div>
          </div>
        ) : (
          <div className="chat-assistant-head">
            <span className="chat-assistant-avatar" aria-hidden="true">
              <Bot size={13} />
            </span>
            <span className="chat-assistant-name">{m.model || "Assistant"}</span>
            {m.source === "async_job" && (
              <span className="chat-msg-source-pill async">
                {asyncJobIds.length > 0
                  ? t("assistant.chat.continuedFromBg").replace("{n}", String(asyncJobIds.length))
                  : t("assistant.chat.sourceAsyncJob")}
              </span>
            )}
            {m.source === "cron" && (
              <span className="chat-msg-source-pill cron">{t("assistant.chat.sourceCron")}</span>
            )}
            {waitingRunningCount > 0 && (
              <span className="chat-msg-source-pill waiting">
                {t("assistant.chat.waitingBgJobs").replace("{n}", String(waitingRunningCount))}
              </span>
            )}
            {hasFailedOrInterruptedWaiting && waitingRunningCount === 0 && !hasJoinedContinuationAfter && (
              <span className="chat-msg-source-pill warn">
                {t("assistant.chat.bgJobInterrupted")}
              </span>
            )}
            {clockText && (
              <span className="mono chat-muted" title={fullDateText}>
                {clockText}
              </span>
            )}
          </div>
        )}

        <div className="chat-assistant-body">
          {steps.length > 0 ? (
            <LiveStepsCard
              steps={steps}
              tools={tools}
              isVi={isVi}
              workedMs={m.workedMs}
              onOpenFileLink={onOpenFileLink}
            />
          ) : (
            tools.length > 0 && (
              <ToolActivityCard
                tools={tools}
                isVi={isVi}
                onOpenFileLink={onOpenFileLink}
              />
            )
          )}

          {waitingAsyncJobs.length > 0 && (
            <InlineAsyncJobsList
              jobIds={waitingAsyncJobs}
              jobsMap={safeJobsMap}
              nowMs={bgElapsedNow}
              cancelingJobIds={cancelingJobIds ?? {}}
              isVi={isVi}
              onCancelJob={onCancelBgJob}
              originTurnLabel={msgTurnId}
            />
          )}

          {!isJoinedContinuation && asyncJobIds.length > 0 && waitingAsyncJobs.length === 0 && (
            <InlineAsyncJobsList
              jobIds={asyncJobIds}
              jobsMap={safeJobsMap}
              nowMs={bgElapsedNow}
              cancelingJobIds={cancelingJobIds ?? {}}
              isVi={isVi}
              onCancelJob={onCancelBgJob}
            />
          )}

          {showWaitingRecoveryBar && onSendQuickPrompt && (
            <div className="chat-checkpoint-bar">
              <span className="chat-checkpoint-hint">{t("assistant.chat.bgRecoveryHint")}</span>
              <div className="chat-checkpoint-actions">
                <button
                  type="button"
                  className="chat-checkpoint-resume-btn"
                  onClick={() =>
                    onSendQuickPrompt(
                      isVi
                        ? "Chạy lại các tác vụ nền bị lỗi hoặc gián đoạn vừa rồi rồi tổng kết hợp nhất theo mục tiêu gốc."
                        : "Retry the failed/interrupted background tasks and provide a unified summary for the original goal.",
                      m.threadId,
                    )
                  }
                >
                  <RotateCcw size={12} />
                  <span>{t("assistant.chat.bgRetryBtn")}</span>
                </button>
                <button
                  type="button"
                  className="btn ws-mini-btn"
                  onClick={() =>
                    onSendQuickPrompt(
                      isVi
                        ? "Bỏ qua các tác vụ nền bị lỗi/gián đoạn và tổng kết phần kết quả đã có theo mục tiêu gốc."
                        : "Skip the failed/interrupted background tasks and summarize the available results for the original goal.",
                      m.threadId,
                    )
                  }
                >
                  {t("assistant.chat.bgSummarizeBtn")}
                </button>
              </div>
            </div>
          )}

          {turnError ? (
            <div className="chat-msg-error-bar" role="alert">
              <AlertCircle size={13} />
              <span className="chat-msg-error-text">{errorMessage || m.content}</span>
              {isLastAssistant && !sending && retryPromptText && onSendQuickPrompt && (
                <div className="chat-msg-error-actions">
                  <button
                    type="button"
                    className="chat-msg-error-btn"
                    onClick={() => onSendQuickPrompt(retryPromptText, m.threadId)}
                  >
                    <RotateCcw size={11} />
                    <span>{isVi ? "Thử lại" : "Retry"}</span>
                  </button>
                </div>
              )}
            </div>
          ) : (
            <MarkdownView content={m.content} onOpenFileLink={onOpenFileLink} />
          )}

          {m.attachments && m.attachments.length > 0 && (() => {
            const uniqueAtts = dedupeChatAttachments(m.attachments);
            return (
              <div className="chat-att-grid">
                {uniqueAtts.map((att, idx) => (
                  <MediaAttachment
                    key={`${att.relativePath}-${idx}`}
                    att={att}
                    onPreview={onPreview}
                    onImageContextMenu={onImageContextMenu}
                  />
                ))}
              </div>
            );
          })()}

          {showChangesBar && projectGitStats && (
            <div
              className={`chat-view-changes-bar${hasExplicitSessionChanges ? " is-session" : ""}`}
              role="button"
              tabIndex={0}
              onClick={() =>
                onViewChanges(
                  hasExplicitSessionChanges && changedFiles
                    ? { scope: "session", files: changedFiles }
                    : { scope: "git" },
                )
              }
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  onViewChanges(
                    hasExplicitSessionChanges && changedFiles
                      ? { scope: "session", files: changedFiles }
                      : { scope: "git" },
                  );
                }
              }}
            >
              <span className="chat-view-changes-left">
                <FileDiff size={13} />
                {hasExplicitSessionChanges && changedFiles ? (
                  sessionMatchedFiles.length > 0 ? (
                    <>
                      <span>
                        {t("ws.sessionChangesLabel").replace("{n}", String(changedFiles.length))}
                      </span>
                      <span className="ws-diff-stats mono">
                        <span className="add">+{sessionAdded}</span>
                        <span className="del">-{sessionDeleted}</span>
                      </span>
                    </>
                  ) : (
                    <span>
                      {t("ws.sessionChangesCommitted").replace("{n}", String(changedFiles.length))}
                    </span>
                  )
                ) : (
                  <>
                    <span>
                      {t("ws.gitChangesLabel").replace("{n}", String(projectGitStats.dirtyCount))}
                    </span>
                    <span className="ws-diff-stats mono">
                      <span className="add">+{projectGitStats.totalAdded}</span>
                      <span className="del">-{projectGitStats.totalDeleted}</span>
                    </span>
                  </>
                )}
              </span>
              <button
                type="button"
                className="btn ws-mini-btn"
                onClick={(e) => {
                  e.stopPropagation();
                  onViewChanges(
                    hasExplicitSessionChanges && changedFiles
                      ? { scope: "session", files: changedFiles }
                      : { scope: "git" },
                  );
                }}
              >
                {hasExplicitSessionChanges ? t("ws.viewSessionChanges") : t("ws.viewChanges")}
              </button>
            </div>
          )}

          {isCheckpointInterrupted && isLastAssistant && !sending && onResumeCheckpoint && (
            <div className="chat-checkpoint-bar">
              <span className="chat-checkpoint-hint">
                {isVi
                  ? tools.length > 0
                    ? `Đã lưu tiến độ (${tools.length} lệnh/công cụ). Tiếp tục ngay từ điểm gián đoạn.`
                    : "Đã lưu điểm dừng. Bạn có thể tiếp tục làm tiếp ngay."
                  : tools.length > 0
                    ? `Checkpoint saved (${tools.length} tool call(s)). Resume from here.`
                    : "Checkpoint saved. Continue from where it stopped."}
              </span>
              <button
                type="button"
                className="chat-checkpoint-resume-btn"
                onClick={(e) => {
                  e.stopPropagation();
                  onResumeCheckpoint(m.threadId);
                }}
              >
                <RotateCcw size={12} />
                <span>{isVi ? "Tiếp tục làm tiếp" : "Continue from checkpoint"}</span>
              </button>
            </div>
          )}

          <div className="chat-msg-meta-row">
            <div className="chat-msg-footer mono">
              {m.reasoningEffort && <span>{m.reasoningEffort}</span>}
              {workedLabel && (
                <span>{m.reasoningEffort ? `· ${workedLabel}` : workedLabel}</span>
              )}
              {showTokenSpeed && outputTps != null && outputTps > 0 && (
                <span className="chat-tps-text" title={outputTpsTooltip}>
                  {m.reasoningEffort || workedLabel
                    ? `· ${outputTps.toFixed(1)} tok/s`
                    : `${outputTps.toFixed(1)} tok/s`}
                </span>
              )}
            </div>

            <div
              className={`chat-msg-actions ${
                ttsActiveState && ttsActiveState !== "idle" ? "is-tts-active" : ""
              }`}
            >
              <button
                type="button"
                className="chat-icon-btn"
                title={copied ? t("assistant.chat.copiedMsg") : t("assistant.chat.copyMsg")}
                onClick={() => void handleCopy()}
              >
                {copied ? <Check size={13} /> : <Copy size={13} />}
              </button>
              {onToggleSpeak && !turnError && m.content.trim().length > 0 && (
                ttsActiveState && ttsActiveState !== "idle" ? (
                  <div className="chat-tts-pill">
                    {onPauseResumeTts && ttsActiveState !== "loading" && (
                      <button
                        type="button"
                        className="chat-tts-stop-btn"
                        title={
                          ttsActiveState === "paused"
                            ? t("assistant.chat.ttsResume")
                            : t("assistant.chat.ttsPause")
                        }
                        aria-label={
                          ttsActiveState === "paused"
                            ? t("assistant.chat.ttsResume")
                            : t("assistant.chat.ttsPause")
                        }
                        onClick={onPauseResumeTts}
                      >
                        {ttsActiveState === "paused" ? (
                          <Play size={10} />
                        ) : (
                          <Pause size={10} />
                        )}
                      </button>
                    )}
                    <button
                      type="button"
                      className="chat-tts-stop-btn"
                      title={t("assistant.chat.ttsStop")}
                      aria-label={t("assistant.chat.ttsStop")}
                      onClick={(e) => onToggleSpeak(m.id, m.content, e.currentTarget)}
                    >
                      <Square size={9} />
                    </button>
                    {ttsActiveState === "loading" ? (
                      <Loader2 size={11} className="spin" />
                    ) : (
                      <span
                        className={`chat-tts-eq ${ttsActiveState === "paused" ? "is-paused" : ""}`}
                        aria-hidden="true"
                      >
                        <span />
                        <span />
                        <span />
                        <span />
                      </span>
                    )}
                    <span className="chat-tts-label">
                      {ttsActiveState === "loading"
                        ? t("assistant.chat.ttsLoading")
                        : ttsActiveState === "paused"
                          ? t("assistant.chat.ttsPaused")
                          : t("assistant.chat.ttsPlaying")}
                    </span>
                    {onCycleTtsSpeed && (
                      <button
                        type="button"
                        className="chat-tts-speed-btn"
                        onClick={() => onCycleTtsSpeed(m.id, m.content)}
                      >
                        {ttsSpeed}×
                      </button>
                    )}
                  </div>
                ) : (
                  <button
                    type="button"
                    className="chat-icon-btn"
                    title={t("assistant.chat.ttsSpeak")}
                    aria-label={t("assistant.chat.ttsSpeak")}
                    onClick={(e) => onToggleSpeak(m.id, m.content, e.currentTarget)}
                  >
                    <Volume2 size={13} />
                  </button>
                )
              )}
              {m.id > 0 && (
                <button
                  type="button"
                  className="chat-icon-btn"
                  title={isVi ? "Fork từ tin nhắn này ra chat mới" : "Fork from this message"}
                  onClick={() => onForkFromMessage(m.id)}
                >
                  <GitFork size={13} />
                </button>
              )}
              {isLastAssistant && !sending && (
                <button
                  type="button"
                  className="chat-icon-btn"
                  title={t("assistant.chat.regenerate")}
                  onClick={() => onRegenerate(m.id)}
                >
                  <RotateCcw size={13} />
                </button>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
});

export function AssistantChatTab({
  models,
  defaultModel,
  defaultReasoningEffort,
  securityFullAccess,
  fullBleed = false,
  isActive = true,
  initialThreadId,
  onConsumeInitialThread,
  initialAgentId,
  onConsumeInitialAgent,
  onNavigateAssistantTab,
  onOpenSettings,
  onBusyChange,
  onActiveThreadChange,
  unreadThreadIds,
  onRefreshConfig,
  notify,
}: {
  models: ModelItem[];
  defaultModel: string;
  defaultReasoningEffort: string | null;
  securityFullAccess: boolean;
  fullBleed?: boolean;
  isActive?: boolean;
  initialThreadId?: string | null;
  onConsumeInitialThread?: () => void;
  initialAgentId?: string | null;
  onConsumeInitialAgent?: () => void;
  onNavigateAssistantTab?: (tab: "agents" | "memory" | "schedules" | "settings") => void;
  onOpenSettings?: (section: SettingsSectionId) => void;
  onBusyChange?: (busy: boolean) => void;
  onActiveThreadChange?: (threadId: string | null) => void;
  unreadThreadIds?: string[];
  onRefreshConfig?: () => Promise<void> | void;
  notify: (msg: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const isActiveRef = useRef(isActive);
  isActiveRef.current = isActive;
  const wasActiveRef = useRef(isActive);

  const [threads, setThreads] = useState<AssistantThread[]>([]);
  const [projects, setProjects] = useState<AssistantProjectItem[]>([]);
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(null);
  const [expandedProjects, setExpandedProjects] = useState<Record<string, boolean>>({});
  const [showAllProjThreads, setShowAllProjThreads] = useState<Record<string, boolean>>({});
  const [addProjectModalOpen, setAddProjectModalOpen] = useState(false);
  const [newProjectPath, setNewProjectPath] = useState("");
  const [newProjectName, setNewProjectName] = useState("");
  const [newProjectAgentId, setNewProjectAgentId] = useState<string>("");
  const [agents, setAgents] = useState<AgentProfileItem[]>([]);
  const [agentFilter, setAgentFilter] = useState<string>("all");
  const [selectedAgentId, setSelectedAgentId] = useState<string>("");
  const [showManualPath, setShowManualPath] = useState(false);
  const [pickingFolder, setPickingFolder] = useState(false);
  const [addingProject, setAddingProject] = useState(false);
  const [editingProjectId, setEditingProjectId] = useState<string | null>(null);
  const [editingProjectName, setEditingProjectName] = useState("");
  const [savingProjectRename, setSavingProjectRename] = useState(false);

  const chatLayoutRef = useRef<HTMLDivElement | null>(null);
  const chatMainRef = useRef<HTMLElement | null>(null);
  const [availableMainRightWidth, setAvailableMainRightWidth] = useState<number>(1000);
  // Mặc định ẩn Right Tab mỗi lần mở app; người dùng vẫn mở/đóng tự do trong phiên.
  const [sidePaneOpen, setSidePaneOpen] = useState<boolean>(false);
  const [sidePaneFullView, setSidePaneFullView] = useState(false);
  const [sidePaneWidth, setSidePaneWidth] = useState<number>(() => {
    try {
      const saved = Number(window.localStorage.getItem("codex_hub_ws_pane_width_v1"));
      if (Number.isFinite(saved) && saved >= 280 && saved <= 680) return saved;
    } catch {
      // Bỏ qua lỗi quota.
    }
    return 400;
  });
  const [resizingPane, setResizingPane] = useState(false);
  const [pendingOpenFile, setPendingOpenFile] = useState<{
    path: string;
    startLine?: number;
    endLine?: number;
    seq: number;
  } | null>(null);
  const [pendingTabSwitch, setPendingTabSwitch] = useState<{
    kind: "new" | "files" | "changes" | "terminal";
    changesScope?: "session" | "git";
    sessionFiles?: string[];
    seq: number;
  } | null>(null);
  const [gitStats, setGitStats] = useState<{
    isGitRepo: boolean;
    dirtyCount: number;
    totalAdded: number;
    totalDeleted: number;
  }>({ isGitRepo: false, dirtyCount: 0, totalAdded: 0, totalDeleted: 0 });
  const [projectGitFiles, setProjectGitFiles] = useState<GitDiffFileItem[]>([]);
  const activeProjectIdRef = useRef<string | null>(null);
  const wsSeqRef = useRef(1);

  const syncActiveProjectGitStats = useCallback(
    (
      projectId: string | null,
      stats: {
        isGitRepo: boolean;
        dirtyCount: number;
        totalAdded: number;
        totalDeleted: number;
        files?: GitDiffFileItem[];
      },
    ) => {
      setGitStats({
        isGitRepo: stats.isGitRepo,
        dirtyCount: stats.dirtyCount,
        totalAdded: stats.totalAdded,
        totalDeleted: stats.totalDeleted,
      });
      if (stats.files) setProjectGitFiles(stats.files);
      if (!projectId) {
        setProjectGitFiles([]);
        return;
      }
      setProjects((prev) => {
        let changed = false;
        const next = prev.map((p) => {
          if (p.id === projectId && p.dirtyCount !== stats.dirtyCount) {
            changed = true;
            return { ...p, dirtyCount: stats.dirtyCount };
          }
          return p;
        });
        return changed ? next : prev;
      });
    },
    [],
  );

  const handleSidePaneGitStatsChange = useCallback(
    (stats: {
      isGitRepo: boolean;
      dirtyCount: number;
      totalAdded: number;
      totalDeleted: number;
      files: GitDiffFileItem[];
    }) => {
      syncActiveProjectGitStats(activeProjectIdRef.current, stats);
    },
    [syncActiveProjectGitStats],
  );

  const refreshActiveProjectGitStats = useCallback(
    async (projectId?: string | null) => {
      const pid = projectId ?? activeProjectIdRef.current;
      if (!pid) {
        setGitStats({ isGitRepo: false, dirtyCount: 0, totalAdded: 0, totalDeleted: 0 });
        setProjectGitFiles([]);
        return;
      }
      try {
        const res = await hubApi.getProjectGitDiff(pid);
        if (activeProjectIdRef.current !== pid) return;
        syncActiveProjectGitStats(pid, {
          isGitRepo: res.isGitRepo,
          dirtyCount: res.files.length,
          totalAdded: res.totalAdded,
          totalDeleted: res.totalDeleted,
          files: res.files,
        });
      } catch {
        // Giữ nguyên state hiện tại nếu request lỗi tạm thời.
      }
    },
    [syncActiveProjectGitStats],
  );

  const toggleSidePane = useCallback(() => {
    setSidePaneOpen((prev) => {
      const next = !prev;
      if (!next) setSidePaneFullView(false);
      return next;
    });
  }, []);

  // Phím tắt ⌘\ (macOS) / Ctrl+\ để bật/tắt Side Pane bên phải (chỉ khi đang ở tab Chat).
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (!isActiveRef.current) return;
      if ((e.metaKey || e.ctrlKey) && e.key === "\\") {
        e.preventDefault();
        toggleSidePane();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [toggleSidePane]);

  const loadProjects = useCallback(async () => {
    try {
      const res = await hubApi.listProjects();
      setProjects(res.data);
      setExpandedProjects((prev) => {
        const next = { ...prev };
        for (const p of res.data) {
          if (next[p.id] === undefined) next[p.id] = true;
        }
        return next;
      });
      return res.data;
    } catch {
      return [];
    }
  }, []);

  useEffect(() => {
    void loadProjects();
  }, [loadProjects]);

  const computeRightPaneBounds = (avail: number) => {
    const maxW = Math.max(240, Math.min(680, Math.floor((avail - 6) * 0.46)));
    const minW = Math.min(280, maxW);
    return { minW, maxW };
  };
  const { minW: rightPaneMinW, maxW: rightPaneMaxW } =
    computeRightPaneBounds(availableMainRightWidth);
  const effectiveSidePaneWidth = Math.min(rightPaneMaxW, Math.max(rightPaneMinW, sidePaneWidth));

  const startPaneResize = useCallback(
    (startX: number, threadListCurrentlyOpen: boolean) => {
      const startW = effectiveSidePaneWidth;
      setResizingPane(true);
      const onMove = (e: MouseEvent) => {
        const delta = startX - e.clientX;
        const el = chatLayoutRef.current;
        const layoutW = el?.clientWidth ?? 1264;
        const sidebarEl = el?.querySelector<HTMLElement>(".chat-sidebar");
        const sidebarW = threadListCurrentlyOpen
          ? (sidebarEl?.getBoundingClientRect().width ?? 264)
          : 0;
        const liveAvail = Math.max(480, Math.floor(layoutW - sidebarW));
        const { minW, maxW } = computeRightPaneBounds(liveAvail);
        const clamped = Math.min(maxW, Math.max(minW, startW + delta));
        setSidePaneWidth(clamped);
      };
      const onUp = () => {
        setResizingPane(false);
        document.removeEventListener("mousemove", onMove);
        document.removeEventListener("mouseup", onUp);
        setSidePaneWidth((latest) => {
          try {
            window.localStorage.setItem("codex_hub_ws_pane_width_v1", String(latest));
          } catch {
            // Bỏ qua.
          }
          return latest;
        });
      };
      document.addEventListener("mousemove", onMove);
      document.addEventListener("mouseup", onUp);
    },
    [effectiveSidePaneWidth],
  );

  const [threadListOpen, setThreadListOpen] = useState<boolean>(() => {
    try {
      return window.localStorage.getItem("codex_hub_chat_threads_open_v1") !== "0";
    } catch {
      return true;
    }
  });

  useEffect(() => {
    const el = chatLayoutRef.current;
    if (!el) return;
    const measure = () => {
      const layoutW = el.clientWidth;
      if (layoutW <= 0) return;
      const sidebarEl = el.querySelector<HTMLElement>(".chat-sidebar");
      const sidebarW = threadListOpen ? (sidebarEl?.getBoundingClientRect().width ?? 264) : 0;
      const avail = Math.max(480, Math.floor(layoutW - sidebarW));
      setAvailableMainRightWidth(avail);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [threadListOpen]);

  const commitProjectRename = useCallback(
    async (projectId: string, currentName: string) => {
      if (savingProjectRename) return;
      const trimmed = editingProjectName.trim();
      if (!trimmed) {
        notify(t("ws.projectNameEmpty"));
        return;
      }
      if (trimmed === currentName.trim()) {
        setEditingProjectId(null);
        return;
      }
      setSavingProjectRename(true);
      try {
        const updated = await hubApi.updateProject(projectId, { name: trimmed });
        setProjects((prev) =>
          prev.map((item) => (item.id === projectId ? { ...item, name: updated.name } : item)),
        );
        setEditingProjectId(null);
        notify(t("ws.projectRenamed").replace("{name}", updated.name));
        await loadProjects();
      } catch (e) {
        notify((e as Error).message);
      } finally {
        setSavingProjectRename(false);
      }
    },
    [editingProjectName, loadProjects, notify, savingProjectRename, t],
  );
  const toggleThreadList = useCallback(() => {
    setThreadListOpen((prev) => {
      const next = !prev;
      try {
        window.localStorage.setItem("codex_hub_chat_threads_open_v1", next ? "1" : "0");
      } catch {
        // Bỏ qua lỗi quota.
      }
      return next;
    });
  }, []);

  // Lắng nghe phím tắt ⌘B / Ctrl+B từ App shell để ẩn/hiện cột danh sách hội thoại (chỉ khi đang ở tab Chat).
  useEffect(() => {
    const onToggle = () => {
      if (!isActiveRef.current) return;
      toggleThreadList();
    };
    window.addEventListener("codex-hub:toggle-secondary-sidebar", onToggle);
    return () => window.removeEventListener("codex-hub:toggle-secondary-sidebar", onToggle);
  }, [toggleThreadList]);
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>("all");
  const [searchInput, setSearchInput] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [activeThreadId, setActiveThreadId] = useState<string | null>(null);

  const [messages, setMessages] = useState<AssistantMessageItem[]>([]);
  const [loadingMessages, setLoadingMessages] = useState(false);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [hasMoreHistory, setHasMoreHistory] = useState(false);
  const [showScrollBottom, setShowScrollBottom] = useState(false);
  const [localCards, setLocalCards] = useState<LocalSystemCard[]>([]);

  const [editingThreadId, setEditingThreadId] = useState<string | null>(null);
  const [editingTitle, setEditingTitle] = useState("");
  const [contextMenu, setContextMenu] = useState<{
    threadId: string;
    x: number;
    y: number;
  } | null>(null);
  const [projectContextMenu, setProjectContextMenu] = useState<{
    projectId: string;
    x: number;
    y: number;
  } | null>(null);

  const [selectedModel, setSelectedModel] = useState(defaultModel || "gemini/auto");
  const [selectedEffort, setSelectedEffort] = useState(defaultReasoningEffort || "");
  const [sttStatus, setSttStatus] = useState<SttStatus | null>(null);
  const [ttsStatus, setTtsStatus] = useState<TtsStatus | null>(null);
  const [ttsPlayingMsgId, setTtsPlayingMsgId] = useState<number | null>(null);
  const [ttsPlayState, setTtsPlayState] = useState<TtsPlaybackState>("idle");
  const [ttsSpeed, setTtsSpeed] = useState<number>(1.0);
  const [ttsMissingPopover, setTtsMissingPopover] = useState<{
    msgId: number;
    text: string;
    top: number;
    left: number;
  } | null>(null);
  const ttsPlayerRef = useRef<StreamingTtsPlayer | null>(null);
  const ttsUsedOsRef = useRef<boolean>(false);
  const ttsActiveRef = useRef<{ msgId: number; text: string } | null>(null);
  const ttsPopoverRef = useRef<HTMLDivElement | null>(null);
  const [micState, setMicState] = useState<VoiceDictationState>("idle");
  const [micLang, setMicLang] = useState<"vi" | "en">("vi");
  const [micSecs, setMicSecs] = useState(0);
  const [micLevel, setMicLevel] = useState(0);
  const [micHintOpen, setMicHintOpen] = useState(false);
  const micRecorderRef = useRef<LiveVoiceDictation | null>(null);
  const micPrefixRef = useRef<string>("");
  const micCommittedRef = useRef<string>("");
  const micAnchorRef = useRef<HTMLDivElement | null>(null);
  const micLatestCtxRef = useRef<{
    composerText: string;
    projectId: string | null;
    agentId: string | null;
  }>({ composerText: "", projectId: null, agentId: null });

  const refreshSttStatus = useCallback(async () => {
    try {
      const s = await hubApi.getSttStatus();
      setSttStatus(s);
      if (s.defaultLanguage === "en") setMicLang("en");
      else if (s.defaultLanguage === "vi") setMicLang("vi");
    } catch {
      // Bỏ qua nếu gateway chưa phản hồi.
    }
  }, []);

  const refreshTtsStatus = useCallback(async () => {
    try {
      const s = await hubApi.getTtsStatus();
      setTtsStatus(s);
      if (typeof s.speed === "number" && s.speed >= 0.5 && s.speed <= 2.0) {
        setTtsSpeed(s.speed);
      }
    } catch {
      // Bỏ qua nếu gateway chưa phản hồi.
    }
  }, []);

  useEffect(() => {
    void refreshSttStatus();
    void refreshTtsStatus();
    return () => {
      micRecorderRef.current?.cancel();
      micRecorderRef.current = null;
      ttsPlayerRef.current?.stop();
      ttsPlayerRef.current = null;
    };
  }, [refreshSttStatus, refreshTtsStatus]);

  useEffect(() => {
    if (isActive) {
      void refreshSttStatus();
      void refreshTtsStatus();
    }
  }, [isActive, refreshSttStatus, refreshTtsStatus]);

  useEffect(() => {
    if (!ttsMissingPopover) return;
    const onDocDown = (e: MouseEvent) => {
      if (ttsPopoverRef.current && !ttsPopoverRef.current.contains(e.target as Node)) {
        setTtsMissingPopover(null);
      }
    };
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setTtsMissingPopover(null);
    };
    document.addEventListener("mousedown", onDocDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDocDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [ttsMissingPopover]);

  const stopTtsPlayback = useCallback(() => {
    ttsPlayerRef.current?.stop();
    ttsActiveRef.current = null;
    setTtsPlayState("idle");
    setTtsPlayingMsgId(null);
  }, []);

  const handlePauseResumeTts = useCallback(() => {
    if (ttsPlayState === "playing") {
      void ttsPlayerRef.current?.pause();
    } else if (ttsPlayState === "paused") {
      void ttsPlayerRef.current?.resume();
    }
  }, [ttsPlayState]);

  const playMessageWithVieNeu = useCallback(
    (msgId: number, text: string, speedOverride?: number) => {
      if (!ttsPlayerRef.current) ttsPlayerRef.current = new StreamingTtsPlayer();
      ttsUsedOsRef.current = false;
      ttsActiveRef.current = { msgId, text };
      setTtsMissingPopover(null);
      setTtsPlayingMsgId(msgId);
      const effSpeed = speedOverride ?? ttsSpeed;
      void ttsPlayerRef.current.playVieNeu({
        text,
        voice: ttsStatus?.voice,
        speed: effSpeed,
        onStateChange: (st) => {
          setTtsPlayState(st);
          if (st === "idle") {
            ttsActiveRef.current = null;
            setTtsPlayingMsgId(null);
          }
        },
        onError: (msg) => {
          notify(msg);
          ttsActiveRef.current = null;
          setTtsPlayState("idle");
          setTtsPlayingMsgId(null);
        },
      });
    },
    [ttsSpeed, ttsStatus?.voice, notify],
  );

  const playMessageWithOs = useCallback(
    (msgId: number, text: string, speedOverride?: number) => {
      if (!ttsPlayerRef.current) ttsPlayerRef.current = new StreamingTtsPlayer();
      ttsUsedOsRef.current = true;
      ttsActiveRef.current = { msgId, text };
      setTtsMissingPopover(null);
      setTtsPlayingMsgId(msgId);
      ttsPlayerRef.current.playOsFallback({
        text,
        speed: speedOverride ?? ttsSpeed,
        onStateChange: (st) => {
          setTtsPlayState(st);
          if (st === "idle") {
            ttsActiveRef.current = null;
            setTtsPlayingMsgId(null);
          }
        },
        onError: (msg) => {
          notify(msg);
          ttsActiveRef.current = null;
          setTtsPlayState("idle");
          setTtsPlayingMsgId(null);
        },
      });
    },
    [ttsSpeed, notify],
  );

  const handleToggleSpeakMessage = useCallback(
    (msgId: number, text: string, anchor: HTMLElement) => {
      if (ttsPlayingMsgId === msgId && ttsPlayState !== "idle") {
        stopTtsPlayback();
        return;
      }
      if (ttsStatus?.ready && ttsStatus?.enabled) {
        playMessageWithVieNeu(msgId, text);
        return;
      }
      const rect = anchor.getBoundingClientRect();
      const popW = 292;
      const clampedLeft = Math.max(12, Math.min(rect.left, window.innerWidth - popW - 12));
      const clampedTop = Math.max(12, rect.top - 10);
      setTtsMissingPopover({ msgId, text, top: clampedTop, left: clampedLeft });
    },
    [ttsPlayingMsgId, ttsPlayState, ttsStatus, stopTtsPlayback, playMessageWithVieNeu],
  );

  const handleCycleTtsSpeed = useCallback(
    (msgId: number, text: string) => {
      const cycle = [1.0, 1.25, 1.5, 0.85];
      const idx = cycle.indexOf(ttsSpeed);
      const next = cycle[(idx + 1) % cycle.length];
      setTtsSpeed(next);
      if (ttsUsedOsRef.current) {
        playMessageWithOs(msgId, text, next);
      } else {
        playMessageWithVieNeu(msgId, text, next);
      }
    },
    [ttsSpeed, playMessageWithOs, playMessageWithVieNeu],
  );

  useEffect(() => {
    if (micState !== "listening" && micState !== "connecting") {
      setMicSecs(0);
      return;
    }
    const id = window.setInterval(() => setMicSecs((s) => s + 1), 1000);
    return () => window.clearInterval(id);
  }, [micState]);

  useEffect(() => {
    if (!micHintOpen) return;
    const onDocDown = (e: MouseEvent) => {
      if (micAnchorRef.current && !micAnchorRef.current.contains(e.target as Node)) {
        setMicHintOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocDown);
    return () => document.removeEventListener("mousedown", onDocDown);
  }, [micHintOpen]);

  const composeDictatedText = (prefix: string, committed: string, partial: string) =>
    [prefix.trimEnd(), committed.trim(), partial.trim()].filter(Boolean).join(" ");

  const stopVoiceDictation = useCallback(async (commit: boolean) => {
    const rec = micRecorderRef.current;
    micRecorderRef.current = null;
    if (!rec) {
      setMicState("idle");
      setMicLevel(0);
      return;
    }
    if (commit) {
      await rec.finish();
      setComposerText(composeDictatedText(micPrefixRef.current, micCommittedRef.current, ""));
    } else {
      rec.cancel();
      setComposerText(micPrefixRef.current);
    }
    setMicState("idle");
    setMicLevel(0);
  }, []);

  const startVoiceDictation = useCallback(
    async (langOverride?: "vi" | "en") => {
      if (!sttStatus?.enabled || !sttStatus?.ready) {
        setMicHintOpen((prev) => !prev);
        return;
      }
      setMicHintOpen(false);
      micPrefixRef.current = micLatestCtxRef.current.composerText;
      micCommittedRef.current = "";
      const targetLang = langOverride ?? micLang;
      const rec = new LiveVoiceDictation({
        onStateChange: (st) => {
          setMicState(st);
          if (st === "idle") {
            setMicLevel(0);
          }
        },
        onReady: (resolved) => {
          if (resolved.toLowerCase().startsWith("en")) setMicLang("en");
          else if (resolved.toLowerCase().startsWith("vi")) setMicLang("vi");
        },
        onLevel: (lv) => setMicLevel(lv),
        onPartial: (open, tail) => {
          const partial = [open, tail].map((x) => x.trim()).filter(Boolean).join(" ");
          setComposerText(
            composeDictatedText(micPrefixRef.current, micCommittedRef.current, partial),
          );
        },
        onCommit: (text) => {
          micCommittedRef.current = [micCommittedRef.current, text.trim()]
            .filter(Boolean)
            .join(" ");
          setComposerText(composeDictatedText(micPrefixRef.current, micCommittedRef.current, ""));
        },
        onError: (msg) => {
          notify(msg);
          micRecorderRef.current = null;
          setMicState("idle");
          setMicLevel(0);
        },
      });
      micRecorderRef.current = rec;
      await rec.start({
        lang: targetLang,
        projectId: micLatestCtxRef.current.projectId,
        agentId: micLatestCtxRef.current.agentId,
      });
    },
    [sttStatus, micLang, notify],
  );

  const handleToggleMic = useCallback(() => {
    if (micState === "listening" || micState === "connecting") {
      void stopVoiceDictation(true);
    } else {
      void startVoiceDictation();
    }
  }, [micState, startVoiceDictation, stopVoiceDictation]);
  const [usageFooterSettings, setUsageFooterSettings] = useState<UsageFooterSettings>({
    showUsageFooter: true,
    showProvider: true,
    showTokens: true,
  });
  useEffect(() => {
    let active = true;
    const syncUsageSettings = () => {
      hubApi
        .getUsage()
        .then((res) => {
          if (active && res?.settings) setUsageFooterSettings(res.settings);
        })
        .catch(() => undefined);
    };
    syncUsageSettings();
    const onSettingsChanged = (ev: Event) => {
      const detail = (ev as CustomEvent<UsageFooterSettings>).detail;
      if (detail && typeof detail.showTokens === "boolean") {
        setUsageFooterSettings(detail);
      } else {
        syncUsageSettings();
      }
    };
    window.addEventListener("focus", syncUsageSettings);
    window.addEventListener("codex-hub:usage-settings-changed", onSettingsChanged);
    return () => {
      active = false;
      window.removeEventListener("focus", syncUsageSettings);
      window.removeEventListener("codex-hub:usage-settings-changed", onSettingsChanged);
    };
  }, []);
  const showTokenSpeed = usageFooterSettings.showUsageFooter && usageFooterSettings.showTokens;
  const [skillsSnap, setSkillsSnap] = useState<SkillsSnapshot | null>(null);
  const [mcpServers, setMcpServers] = useState<McpServer[]>([]);
  const [selectedSkills, setSelectedSkills] = useState<string[]>([]);
  const [activePopover, setActivePopover] = useState<
    "model" | "thinking" | "plus" | "safety" | "project" | "agent" | "channel" | null
  >(null);
  const [projectPickerQuery, setProjectPickerQuery] = useState("");
  const [savingSafety, setSavingSafety] = useState(false);

  const [composerText, setComposerText] = useState("");
  const [composerCaret, setComposerCaret] = useState(0);
  const [slashIndex, setSlashIndex] = useState(0);
  const [slashDismissed, setSlashDismissed] = useState(false);
  const [skillMentionIndex, setSkillMentionIndex] = useState(0);
  const [skillMentionDismissed, setSkillMentionDismissed] = useState(false);
  const [contextMentionIndex, setContextMentionIndex] = useState(0);
  const [contextMentionDismissed, setContextMentionDismissed] = useState(false);
  const [contextMentionTab, setContextMentionTab] = useState<ContextMentionTab>("all");
  const [referencedFiles, setReferencedFiles] = useState<string[]>([]);
  const [referencedThreads, setReferencedThreads] = useState<
    Array<{ threadId: string; title: string; messageCount: number }>
  >([]);
  const [pendingQuotes, setPendingQuotes] = useState<DesktopChatQuoteInput[]>([]);
  const [sideSessionsByThread, setSideSessionsByThread] = useState<
    Record<string, SideQuestionSessionState>
  >({});
  const sideSessionsRef = useRef<Record<string, SideQuestionSessionState>>({});
  sideSessionsRef.current = sideSessionsByThread;
  const sideAbortByThreadRef = useRef<Map<string, AbortController>>(new Map());
  const [sideQuestionModel, setSideQuestionModel] = useState<string>(() =>
    loadSavedSideQuestionModel(),
  );
  const [promotingSide, setPromotingSide] = useState(false);
  const [projectFilesCache, setProjectFilesCache] = useState<ProjectTreeEntry[]>([]);
  const [projectFilesTruncated, setProjectFilesTruncated] = useState(false);
  const [remoteContextFiles, setRemoteContextFiles] = useState<ProjectTreeEntry[] | null>(null);
  const [loadingContextFiles, setLoadingContextFiles] = useState(false);
  const [isThreadDropOver, setIsThreadDropOver] = useState(false);
  const [pointerDraggedThread, setPointerDraggedThread] = useState<{
    threadId: string;
    title: string;
    messageCount: number;
    x: number;
    y: number;
  } | null>(null);
  const [isFileDropOver, setIsFileDropOver] = useState(false);
  const [pointerDraggedFile, setPointerDraggedFile] = useState<{
    path: string;
    name: string;
    isDir?: boolean;
    x: number;
    y: number;
  } | null>(null);
  const suppressNextFileDragClickRef = useRef(false);
  const suppressNextThreadClickRef = useRef(false);
  const draggingThreadRef = useRef<{
    threadId: string;
    title: string;
    messageCount: number;
  } | null>(null);
  const composerTextRef = useRef("");
  composerTextRef.current = composerText;
  const [pendingImages, setPendingImages] = useState<DesktopImageInput[]>([]);
  const [isDragging, setIsDragging] = useState(false);

  const [localLiveByThread, setLocalLiveByThread] = useState<Record<string, LiveTurnState>>({});
  const [remoteLiveByThread, setRemoteLiveByThread] = useState<Record<string, LiveTurnState>>({});
  const [runningAsyncJobs, setRunningAsyncJobs] = useState<AsyncJobItem[]>([]);
  const [threadAsyncJobsMap, setThreadAsyncJobsMap] = useState<Record<string, AsyncJobItem>>({});
  const [cancelingJobIds, setCancelingJobIds] = useState<Record<string, boolean>>({});
  const [bgElapsedNow, setBgElapsedNow] = useState<number>(() => Date.now());
  const [liveElapsedSec, setLiveElapsedSec] = useState(0);

  const abortByThreadRef = useRef<Map<string, AbortController>>(new Map());
  const threadsRefreshTimerRef = useRef<number | null>(null);
  const localLiveByThreadRef = useRef<Record<string, LiveTurnState>>({});
  localLiveByThreadRef.current = localLiveByThread;
  const loadThreadsRef = useRef<() => Promise<unknown>>(async () => undefined);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const textareaBackdropRef = useRef<HTMLDivElement | null>(null);
  const messagesContainerRef = useRef<HTMLDivElement | null>(null);
  const messagesContentRef = useRef<HTMLDivElement | null>(null);
  const pendingScrollRestoreRef = useRef<{ scrollHeight: number; scrollTop: number } | null>(null);
  const scrollToBottomOnNextRenderRef = useRef(false);
  const initialScrollLockRef = useRef(false);
  const initialScrollSettleTimerRef = useRef<number | null>(null);
  const initialScrollDeadlineRef = useRef<number>(0);
  const isActiveThreadRunningRef = useRef(false);
  const updateActiveTurnFromScrollRef = useRef<() => void>(() => {});
  const isNearBottomRef = useRef(true);
  const plusPopoverRef = useRef<HTMLDivElement | null>(null);
  const safetyPopoverRef = useRef<HTMLDivElement | null>(null);
  const projectPopoverRef = useRef<HTMLDivElement | null>(null);
  const agentPopoverRef = useRef<HTMLDivElement | null>(null);
  const channelPopoverRef = useRef<HTMLDivElement | null>(null);
  const skipNextInitialLoadThreadRef = useRef<string | null>(null);
  const activeThreadIdRef = useRef<string | null>(null);
  activeThreadIdRef.current = activeThreadId;

  const [lightbox, setLightbox] = useState<{ url: string; name: string } | null>(null);
  const [imgCtxMenu, setImgCtxMenu] = useState<{
    x: number;
    y: number;
    url: string;
    name: string;
  } | null>(null);

  const handlePreview = useCallback((url: string, name: string) => {
    setLightbox({ url, name });
  }, []);

  const handleImageContextMenu = useCallback(
    (e: React.MouseEvent, url: string, name: string) => {
      setImgCtxMenu({ x: e.clientX, y: e.clientY, url, name });
    },
    [],
  );

  const handleStartRightPaneFileDrag = useCallback(
    (
      e: React.PointerEvent,
      payload: { path: string; name: string; isDir?: boolean },
    ) => {
      if (e.button !== 0 || !payload.path) return;
      const startX = e.clientX;
      const startY = e.clientY;
      let startedDrag = false;
      const prevUserSelect = document.body.style.userSelect;
      const isOverChatMain = (cx: number, cy: number) => {
        const rect = chatMainRef.current?.getBoundingClientRect();
        if (!rect) return false;
        return cx >= rect.left && cx <= rect.right && cy >= rect.top && cy <= rect.bottom;
      };
      const cleanup = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        document.body.style.userSelect = prevUserSelect;
        setPointerDraggedFile(null);
        setIsFileDropOver(false);
      };
      const onMove = (ev: PointerEvent) => {
        const dist = Math.hypot(ev.clientX - startX, ev.clientY - startY);
        if (!startedDrag && dist > 6) {
          startedDrag = true;
          document.body.style.userSelect = "none";
        }
        if (!startedDrag) return;
        setPointerDraggedFile({ ...payload, x: ev.clientX, y: ev.clientY });
        setIsFileDropOver(isOverChatMain(ev.clientX, ev.clientY));
      };
      const onUp = (ev: PointerEvent) => {
        const overMain = startedDrag && isOverChatMain(ev.clientX, ev.clientY);
        cleanup();
        if (startedDrag) {
          suppressNextFileDragClickRef.current = true;
          window.setTimeout(() => {
            suppressNextFileDragClickRef.current = false;
          }, 150);
          if (overMain) {
            setSidePaneFullView(false);
            setReferencedFiles((prev) =>
              prev.includes(payload.path) ? prev : [...prev, payload.path],
            );
            window.setTimeout(() => textareaRef.current?.focus(), 20);
          }
        }
      };
      const onCancel = () => {
        cleanup();
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
    },
    [],
  );

  useEffect(() => {
    setSelectedModel(defaultModel || "gemini/auto");
  }, [defaultModel]);

  useEffect(() => {
    setSelectedEffort(defaultReasoningEffort || "");
  }, [defaultReasoningEffort]);

  // Debounce ô tìm kiếm FTS5 250ms.
  useEffect(() => {
    const id = window.setTimeout(() => setDebouncedQuery(searchInput.trim()), 250);
    return () => window.clearTimeout(id);
  }, [searchInput]);

  // Đóng lightbox khi nhấn Escape.
  useEffect(() => {
    if (!lightbox) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setLightbox(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [lightbox]);

  // Đóng popover +, Safety, Project, Agent hoặc Channel khi click ra ngoài hoặc Escape.
  useEffect(() => {
    if (
      activePopover !== "plus" &&
      activePopover !== "safety" &&
      activePopover !== "project" &&
      activePopover !== "agent" &&
      activePopover !== "channel"
    ) {
      return;
    }
    const onClick = (e: MouseEvent) => {
      const target = e.target as Node;
      const refEl =
        activePopover === "plus"
          ? plusPopoverRef.current
          : activePopover === "safety"
            ? safetyPopoverRef.current
            : activePopover === "project"
              ? projectPopoverRef.current
              : activePopover === "agent"
                ? agentPopoverRef.current
                : channelPopoverRef.current;
      if (refEl && !refEl.contains(target)) {
        setActivePopover(null);
        if (activePopover === "project") setProjectPickerQuery("");
      }
    };
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        setActivePopover(null);
        if (activePopover === "project") setProjectPickerQuery("");
      }
    };
    document.addEventListener("mousedown", onClick);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onClick);
      window.removeEventListener("keydown", onKey);
    };
  }, [activePopover]);

  // Khi mở bất kỳ popover toolbar nào (Model/Thinking/+/Safety/Project), tự đóng palette gợi ý /, @, $.
  useEffect(() => {
    if (activePopover !== null) {
      setSlashDismissed(true);
      setSkillMentionDismissed(true);
      setContextMentionDismissed(true);
    }
  }, [activePopover]);

  // (useLayoutEffect resize textarea + ResizeObserver đồng bộ backdrop mention đặt ngay sau `hasComposerMention`)

  const loadAgents = useCallback(async () => {
    try {
      const res = await hubApi.listAssistantAgents();
      setAgents(res.data);
      return res.data;
    } catch {
      return [];
    }
  }, []);

  useEffect(() => {
    void loadAgents();
  }, [loadAgents]);

  useEffect(() => {
    const onAgentsUpdated = () => {
      void loadAgents();
    };
    window.addEventListener("codex-hub:agents-updated", onAgentsUpdated);
    return () => {
      window.removeEventListener("codex-hub:agents-updated", onAgentsUpdated);
    };
  }, [loadAgents]);

  const loadThreads = useCallback(async () => {
    try {
      const res = await hubApi.listAssistantThreads({
        source: sourceFilter,
        agentId: agentFilter !== "all" ? agentFilter : undefined,
        q: debouncedQuery || undefined,
        limit: 1000,
      });
      setThreads(res.data);
      return res.data;
    } catch {
      return [];
    }
  }, [sourceFilter, agentFilter, debouncedQuery]);

  const releaseInitialScrollLock = useCallback(() => {
    initialScrollLockRef.current = false;
    if (initialScrollSettleTimerRef.current !== null) {
      window.clearTimeout(initialScrollSettleTimerRef.current);
      initialScrollSettleTimerRef.current = null;
    }
  }, []);

  const armInitialScrollSettle = useCallback(
    (ms = 750) => {
      if (initialScrollSettleTimerRef.current !== null) {
        window.clearTimeout(initialScrollSettleTimerRef.current);
        initialScrollSettleTimerRef.current = null;
      }
      const remaining = initialScrollDeadlineRef.current - Date.now();
      if (remaining <= 0) {
        initialScrollLockRef.current = false;
        return;
      }
      const delay = Math.min(ms, remaining);
      initialScrollSettleTimerRef.current = window.setTimeout(() => {
        initialScrollSettleTimerRef.current = null;
        initialScrollLockRef.current = false;
      }, delay);
    },
    [],
  );

  useEffect(() => {
    return () => {
      if (initialScrollSettleTimerRef.current !== null) {
        window.clearTimeout(initialScrollSettleTimerRef.current);
        initialScrollSettleTimerRef.current = null;
      }
    };
  }, []);

  const scrollToBottom = useCallback((smooth = false) => {
    const el = messagesContainerRef.current;
    if (!el) return;
    if (smooth) {
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
    } else {
      el.scrollTop = el.scrollHeight;
    }
    isNearBottomRef.current = true;
    setShowScrollBottom(false);
  }, []);

  const loadInitialMessages = useCallback(
    async (threadId: string) => {
      setLoadingMessages(true);
      setHasMoreHistory(false);
      pendingScrollRestoreRef.current = null;
      initialScrollLockRef.current = true;
      initialScrollDeadlineRef.current = Date.now() + 2500;
      scrollToBottomOnNextRenderRef.current = true;
      isNearBottomRef.current = true;
      setShowScrollBottom(false);
      try {
        const [res, jobsRes] = await Promise.all([
          hubApi.listAssistantMessages(threadId, undefined, PAGE_SIZE),
          hubApi.listAssistantAsyncJobs({ threadId }).catch(() => ({ data: [] as AsyncJobItem[] })),
        ]);
        if (activeThreadIdRef.current !== threadId) return;
        setMessages(res.data);
        const nextJobsMap: Record<string, AsyncJobItem> = {};
        for (const j of jobsRes.data ?? []) {
          nextJobsMap[j.id] = j;
        }
        setThreadAsyncJobsMap(nextJobsMap);
        setHasMoreHistory(res.data.length >= PAGE_SIZE);
        initialScrollLockRef.current = true;
        initialScrollDeadlineRef.current = Date.now() + 2200;
        scrollToBottomOnNextRenderRef.current = true;
        armInitialScrollSettle(750);
        window.requestAnimationFrame(() => {
          if (activeThreadIdRef.current !== threadId || !initialScrollLockRef.current) return;
          const el = messagesContainerRef.current;
          if (el) el.scrollTop = el.scrollHeight;
        });
      } catch (e) {
        releaseInitialScrollLock();
        scrollToBottomOnNextRenderRef.current = false;
        notify(t("assistant.chat.loadMsgErr").replace("{e}", (e as Error).message));
      } finally {
        if (activeThreadIdRef.current === threadId) {
          setLoadingMessages(false);
        }
      }
    },
    [armInitialScrollSettle, notify, releaseInitialScrollLock, t],
  );

  const loadOlderMessages = useCallback(async () => {
    if (!activeThreadId || loadingOlder || !hasMoreHistory || messages.length === 0) return;
    const oldestId = messages.find((m) => m.id > 0)?.id;
    if (!oldestId) return;
    const el = messagesContainerRef.current;
    const snapshot = el ? { scrollHeight: el.scrollHeight, scrollTop: el.scrollTop } : null;
    setLoadingOlder(true);
    try {
      const res = await hubApi.listAssistantMessages(activeThreadId, oldestId, PAGE_SIZE);
      if (activeThreadIdRef.current !== activeThreadId) return;
      if (res.data.length === 0) {
        setHasMoreHistory(false);
        return;
      }
      pendingScrollRestoreRef.current = snapshot;
      setHasMoreHistory(res.data.length >= PAGE_SIZE);
      setMessages((prev) => mergeMessagesById(res.data, prev));
    } catch (e) {
      notify(t("assistant.chat.loadMsgErr").replace("{e}", (e as Error).message));
    } finally {
      setLoadingOlder(false);
    }
  }, [activeThreadId, loadingOlder, hasMoreHistory, messages, notify, t]);

  // Giữ vị trí cuộn chuẩn khi chèn tin cũ lên đầu, hoặc cuộn xuống cuối khi mở thread/gửi tin mới.
  useLayoutEffect(() => {
    const el = messagesContainerRef.current;
    if (!el) return;
    if (pendingScrollRestoreRef.current) {
      const { scrollHeight, scrollTop } = pendingScrollRestoreRef.current;
      el.scrollTop = el.scrollHeight - scrollHeight + scrollTop;
      pendingScrollRestoreRef.current = null;
      return;
    }
    if (!loadingMessages && (scrollToBottomOnNextRenderRef.current || initialScrollLockRef.current)) {
      el.scrollTop = el.scrollHeight;
      scrollToBottomOnNextRenderRef.current = false;
      isNearBottomRef.current = true;
      setShowScrollBottom(false);
    }
  }, [activeThreadId, messages, loadingMessages]);

  // Bám đáy khi nội dung tin nhắn dài, ảnh, codeblock hoặc thanh View changes nở ra bất đồng bộ.
  useEffect(() => {
    const contentEl = messagesContentRef.current;
    if (!contentEl || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => {
      if (pendingScrollRestoreRef.current !== null || loadingMessages) return;
      const el = messagesContainerRef.current;
      if (!el) return;
      if (initialScrollLockRef.current) {
        el.scrollTop = el.scrollHeight;
        isNearBottomRef.current = true;
        setShowScrollBottom(false);
        armInitialScrollSettle(450);
      } else if (isActiveThreadRunningRef.current && isNearBottomRef.current) {
        el.scrollTop = el.scrollHeight;
      }
    });
    ro.observe(contentEl);
    return () => ro.disconnect();
  }, [armInitialScrollSettle, loadingMessages]);

  const handleMessagesScroll = useCallback(() => {
    if (loadingMessages || scrollToBottomOnNextRenderRef.current || initialScrollLockRef.current) {
      return;
    }
    const el = messagesContainerRef.current;
    if (!el) return;
    const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    const nearBottom = distFromBottom < 220;
    isNearBottomRef.current = nearBottom;
    setShowScrollBottom(!nearBottom && messages.length > 0);
    if (el.scrollTop < 120 && hasMoreHistory && !loadingOlder && !loadingMessages) {
      void loadOlderMessages();
    }
    updateActiveTurnFromScrollRef.current();
  }, [hasMoreHistory, loadingOlder, loadingMessages, loadOlderMessages, messages.length]);

  useEffect(() => {
    void loadThreads();
  }, [loadThreads]);

  useEffect(() => {
    void hubApi
      .listMcp()
      .then((res) => setMcpServers(res.data))
      .catch(() => undefined);
  }, []);

  const runningAsyncJobsByThread = useMemo(() => {
    const map: Record<string, AsyncJobItem[]> = {};
    for (const job of runningAsyncJobs) {
      if (job.status !== "running") continue;
      if (!map[job.threadId]) map[job.threadId] = [];
      map[job.threadId].push(job);
    }
    return map;
  }, [runningAsyncJobs]);

  const activeThreadAsyncJobs = useMemo(
    () => (activeThreadId ? runningAsyncJobsByThread[activeThreadId] ?? [] : []),
    [activeThreadId, runningAsyncJobsByThread],
  );

  const otherThreadAsyncJobs = useMemo(
    () =>
      runningAsyncJobs.filter(
        (job) => job.status === "running" && job.threadId !== activeThreadId,
      ),
    [runningAsyncJobs, activeThreadId],
  );

  const hasLocalLive = Object.keys(localLiveByThread).length > 0;
  const hasRemoteLive = Object.keys(remoteLiveByThread).length > 0;
  const hasRunningAsyncJobs = runningAsyncJobs.length > 0;
  const activeLocalLive = activeThreadId ? localLiveByThread[activeThreadId] ?? null : null;
  const activeRemoteLive =
    activeThreadId && !activeLocalLive ? remoteLiveByThread[activeThreadId] ?? null : null;
  const activeLiveTurn = activeLocalLive ?? activeRemoteLive;
  const isActiveThreadRunning = Boolean(activeLiveTurn);
  isActiveThreadRunningRef.current = isActiveThreadRunning;

  // --- Card #19: Hàng đợi tin nhắn (Queue/Steer) & Thanh chỉ mục xem nhanh ---
  type QueuedDraft = {
    id: string;
    text: string;
    images: DesktopImageInput[];
    skills: string[];
    referencedFiles: string[];
    referencedThreads: string[];
    quotes: DesktopChatQuoteInput[];
    model?: string;
    reasoningEffort?: string;
    projectId?: string | null;
    agentId?: string | null;
    createdAtMs: number;
  };
  const [queuedByThread, setQueuedByThread] = useState<Record<string, QueuedDraft[]>>({});
  const queuedByThreadRef = useRef<Record<string, QueuedDraft[]>>({});
  queuedByThreadRef.current = queuedByThread;
  const steerNextRef = useRef<Record<string, QueuedDraft | undefined>>({});
  const manualStopThreadsRef = useRef<Set<string>>(new Set());
  const drainingThreadsRef = useRef<Set<string>>(new Set());
  const drainTimersRef = useRef<Map<string, number>>(new Map());

  const activeQueueItems = useMemo(
    () => (activeThreadId ? queuedByThread[activeThreadId] ?? [] : []),
    [activeThreadId, queuedByThread],
  );

  const [bookmarksByThread, setBookmarksByThread] = useState<Record<string, number[]>>(() => {
    try {
      const raw = window.localStorage.getItem("codex_hub_chat_bookmarks_v1");
      if (raw) {
        const parsed = JSON.parse(raw) as Record<string, number[]>;
        if (parsed && typeof parsed === "object") return parsed;
      }
    } catch {
      // Bỏ qua lỗi đọc localStorage.
    }
    return {};
  });
  const [activeTurnId, setActiveTurnId] = useState<number | null>(null);
  const [highlightedMsgId, setHighlightedMsgId] = useState<number | null>(null);
  const highlightTimerRef = useRef<number | null>(null);

  const activeBookmarks = useMemo(
    () => new Set<number>(activeThreadId ? bookmarksByThread[activeThreadId] ?? [] : []),
    [activeThreadId, bookmarksByThread],
  );

  const toggleBookmark = useCallback(
    (msgId: number) => {
      if (!activeThreadId) return;
      setBookmarksByThread((prev) => {
        const list = prev[activeThreadId] ?? [];
        const exists = list.includes(msgId);
        const nextList = exists ? list.filter((x) => x !== msgId) : [...list, msgId];
        const next = { ...prev, [activeThreadId]: nextList };
        try {
          window.localStorage.setItem("codex_hub_chat_bookmarks_v1", JSON.stringify(next));
        } catch {
          // Bỏ qua lỗi ghi localStorage.
        }
        return next;
      });
    },
    [activeThreadId],
  );

  const chatTurnAnchors = useMemo<ChatTurnAnchor[]>(() => {
    const out: ChatTurnAnchor[] = [];
    for (let i = 0; i < messages.length; i += 1) {
      const cur = messages[i];
      if (cur.role !== "user") continue;
      const userText = cur.content.trim().replace(/\s+/g, " ") || (isVi ? "(Tin nhắn)" : "(Message)");
      let assistantText = "";
      for (let j = i + 1; j < messages.length; j += 1) {
        if (messages[j].role === "user") break;
        if (messages[j].role === "assistant" && messages[j].content.trim()) {
          assistantText = messages[j].content;
          break;
        }
      }
      const previewLines = assistantText
        .replace(/```[\s\S]*?```/g, "")
        .split("\n")
        .filter((line) => !/^\s*\|?(?:\s*:?-+:?\s*\|)+\s*:?-*:?\s*$/.test(line))
        .map((line) =>
          line
            .replace(/^\s*#{1,6}\s+/, "")
            .replace(/^\s*>\s?/, "")
            .replace(/^\s*(?:[-*•+]|\d+[.)])\s+/, "")
            .replace(/\[([^\]]+)\]\(([^)]+)\)/g, "$1")
            .replace(/`([^`]*)`/g, "$1")
            .replace(/`/g, "")
            .replace(/\*\*|__|~~/g, "")
            .replace(/^\s*\|/, "")
            .replace(/\|\s*$/, "")
            .replace(/\s*\|\s*/g, " · ")
            .replace(/\s+/g, " ")
            .trim(),
        )
        .filter((line) => line.length > 0)
        .slice(0, 2)
        .map((line) => (line.length > 140 ? `${line.slice(0, 140)}…` : line));
      out.push({
        userMsgId: cur.id,
        userText: userText.length > 80 ? `${userText.slice(0, 80)}…` : userText,
        assistantPreviewLines: previewLines,
        createdAtMs: cur.createdAtMs,
      });
    }
    return out;
  }, [messages, isVi]);

  const jumpToMessage = useCallback((msgId: number) => {
    const el = messagesContainerRef.current?.querySelector(`[data-msg-id="${msgId}"]`);
    if (el instanceof HTMLElement) {
      releaseInitialScrollLock();
      el.scrollIntoView({ behavior: "smooth", block: "start" });
      setActiveTurnId(msgId);
      setHighlightedMsgId(msgId);
      if (highlightTimerRef.current !== null) window.clearTimeout(highlightTimerRef.current);
      highlightTimerRef.current = window.setTimeout(() => {
        setHighlightedMsgId(null);
        highlightTimerRef.current = null;
      }, 1250);
    }
  }, [releaseInitialScrollLock]);

  const sideSessionKey = activeThreadId ?? "__draft__";
  const activeSideSession = sideSessionsByThread[sideSessionKey] ?? null;

  const appendQuoteDraft = useCallback(
    (item: DesktopChatQuoteInput) => {
      const cleanText = item.text.trim();
      if (!cleanText) return;
      const clippedText =
        cleanText.length > MAX_QUOTE_TEXT_CHARS
          ? `${cleanText.slice(0, MAX_QUOTE_TEXT_CHARS)}...`
          : cleanText;
      setPendingQuotes((prev) => {
        const dup = prev.some(
          (q) => (q.messageId ?? null) === (item.messageId ?? null) && q.text === clippedText,
        );
        if (dup) return prev;
        if (prev.length >= MAX_QUOTES) {
          notify(t("assistant.chat.quoteLimit"));
          return prev;
        }
        return [
          ...prev,
          {
            messageId: item.messageId ?? null,
            role: item.role ?? "assistant",
            authorLabel:
              item.authorLabel ||
              (item.role === "user"
                ? t("assistant.chat.quoteFromYou")
                : t("assistant.chat.quoteFromAssistant")),
            text: clippedText,
          },
        ];
      });
      window.setTimeout(() => textareaRef.current?.focus(), 20);
    },
    [notify, t],
  );

  const handleChatQuoteSelection = useCallback(
    (sel: ChatTextSelectionPayload) => {
      appendQuoteDraft({
        messageId: sel.messageId,
        role: sel.role,
        authorLabel: sel.authorLabel,
        text: sel.text,
      });
    },
    [appendQuoteDraft],
  );

  const handleChatSideQuestionSelection = useCallback(
    (sel: ChatTextSelectionPayload) => {
      const key = activeThreadIdRef.current ?? "__draft__";
      setSideSessionsByThread((prev) => {
        const existing = prev[key];
        const sameAnchor =
          existing &&
          existing.anchorMessageId === sel.messageId &&
          existing.selectedText === sel.text;
        if (sameAnchor) {
          return {
            ...prev,
            [key]: {
              ...existing,
              collapsed: false,
              focusSeq: existing.focusSeq + 1,
            },
          };
        }
        // Dừng lượt cũ nếu người dùng chuyển sang đoạn trích mới.
        const oldCtrl = sideAbortByThreadRef.current.get(key);
        if (oldCtrl) {
          oldCtrl.abort();
          sideAbortByThreadRef.current.delete(key);
        }
        if (existing?.running && existing.turnId) {
          void hubApi.stopAssistantChat(existing.turnId).catch(() => undefined);
        }
        return {
          ...prev,
          [key]: {
            anchorMessageId: sel.messageId,
            anchorRole: sel.role,
            anchorAuthorLabel: sel.authorLabel,
            selectedText: sel.text,
            messages: [],
            draft: "",
            running: false,
            turnId: null,
            phase: "",
            collapsed: false,
            focusSeq: (existing?.focusSeq ?? 0) + 1,
          },
        };
      });
    },
    [],
  );

  const handleChangeSideQuestionModel = useCallback((modelId: string) => {
    setSideQuestionModel(modelId);
    saveSideQuestionModel(modelId);
  }, []);

  const handleStopSideQuestion = useCallback(
    (key: string) => {
      const cur = sideSessionsRef.current[key];
      const ctrl = sideAbortByThreadRef.current.get(key);
      if (ctrl) {
        ctrl.abort();
        sideAbortByThreadRef.current.delete(key);
      }
      if (cur?.turnId) {
        void hubApi.stopAssistantChat(cur.turnId).catch(() => undefined);
      }
      setSideSessionsByThread((prev) => {
        const existing = prev[key];
        if (!existing) return prev;
        return {
          ...prev,
          [key]: {
            ...existing,
            running: false,
            turnId: null,
            phase: "",
          },
        };
      });
      notify(t("assistant.chat.sideQuestionStopped"));
    },
    [notify, t],
  );

  const handleSendSideQuestion = useCallback(
    async (key: string, questionText: string) => {
      const cur = sideSessionsRef.current[key];
      const clean = questionText.trim();
      if (!cur || !clean || cur.running) return;
      const modelToUse =
        sideQuestionModel || selectedModel || models[0]?.id || "gemini/auto";
      const userMsg: SideQuestionMessage = {
        id: `su_${Date.now()}`,
        role: "user",
        content: clean,
      };
      const historyPayload = cur.messages
        .filter((m) => !m.error && m.content.trim().length > 0)
        .map((m) => ({ role: m.role, content: m.content }));

      setSideSessionsByThread((prev) => {
        const existing = prev[key];
        if (!existing) return prev;
        return {
          ...prev,
          [key]: {
            ...existing,
            messages: [...existing.messages, userMsg],
            draft: "",
            running: true,
            turnId: null,
            phase: isVi ? "Đang gửi..." : "Submitting...",
          },
        };
      });

      const controller = new AbortController();
      sideAbortByThreadRef.current.set(key, controller);
      let receivedFinal = false;

      try {
        await streamAssistantSideQuestion(
          {
            threadId: key === "__draft__" ? null : key,
            anchorMessageId: cur.anchorMessageId,
            selectedText: cur.selectedText,
            question: clean,
            model: modelToUse,
            history: historyPayload,
          },
          {
            onMeta: (m) => {
              setSideSessionsByThread((prev) => {
                const existing = prev[key];
                if (!existing) return prev;
                return { ...prev, [key]: { ...existing, turnId: m.turnId } };
              });
            },
            onPhase: (p) => {
              setSideSessionsByThread((prev) => {
                const existing = prev[key];
                if (!existing) return prev;
                return {
                  ...prev,
                  [key]: { ...existing, phase: p.label || p.phase },
                };
              });
            },
            onFinal: (res) => {
              receivedFinal = true;
              const aiMsg: SideQuestionMessage = {
                id: `sa_${Date.now()}`,
                role: "assistant",
                content: res.content,
                model: res.model,
                workedMs: res.workedMs,
                outputTokensPerSec: res.outputTokensPerSec ?? null,
              };
              setSideSessionsByThread((prev) => {
                const existing = prev[key];
                if (!existing) return prev;
                return {
                  ...prev,
                  [key]: {
                    ...existing,
                    messages: [...existing.messages, aiMsg],
                    running: false,
                    turnId: null,
                    phase: "",
                  },
                };
              });
            },
            onError: (errMsg) => {
              const errItem: SideQuestionMessage = {
                id: `se_${Date.now()}`,
                role: "assistant",
                content: "",
                error: errMsg,
              };
              setSideSessionsByThread((prev) => {
                const existing = prev[key];
                if (!existing) return prev;
                return {
                  ...prev,
                  [key]: {
                    ...existing,
                    messages: [...existing.messages, errItem],
                    running: false,
                    turnId: null,
                    phase: "",
                  },
                };
              });
              notify(t("assistant.chat.sideQuestionErr").replace("{e}", errMsg));
            },
          },
          controller.signal,
        );
      } catch (e) {
        if ((e as Error).name !== "AbortError") {
          const errMsg = (e as Error).message || String(e);
          if (!receivedFinal) {
            setSideSessionsByThread((prev) => {
              const existing = prev[key];
              if (!existing) return prev;
              return {
                ...prev,
                [key]: {
                  ...existing,
                  messages: [
                    ...existing.messages,
                    { id: `se_${Date.now()}`, role: "assistant", content: "", error: errMsg },
                  ],
                  running: false,
                  turnId: null,
                  phase: "",
                },
              };
            });
          }
          notify(t("assistant.chat.sideQuestionErr").replace("{e}", errMsg));
        }
      } finally {
        if (sideAbortByThreadRef.current.get(key) === controller) {
          sideAbortByThreadRef.current.delete(key);
        }
        setSideSessionsByThread((prev) => {
          const existing = prev[key];
          if (!existing || !existing.running) return prev;
          return {
            ...prev,
            [key]: { ...existing, running: false, turnId: null, phase: "" },
          };
        });
      }
    },
    [isVi, models, notify, selectedModel, sideQuestionModel, t],
  );

  const handleCloseSideQuestion = useCallback(
    (key: string) => {
      const cur = sideSessionsRef.current[key];
      const ctrl = sideAbortByThreadRef.current.get(key);
      if (ctrl) {
        ctrl.abort();
        sideAbortByThreadRef.current.delete(key);
      }
      if (cur?.running && cur.turnId) {
        void hubApi.stopAssistantChat(cur.turnId).catch(() => undefined);
      }
      setSideSessionsByThread((prev) => {
        const next = { ...prev };
        delete next[key];
        return next;
      });
    },
    [],
  );

  const handleInsertSideAnswerToMain = useCallback(
    (answerText: string, modelLabel?: string | null) => {
      appendQuoteDraft({
        messageId: activeSideSession?.anchorMessageId ?? null,
        role: "assistant",
        authorLabel: modelLabel
          ? `${t("assistant.chat.sideQuestion")} · ${modelLabel}`
          : t("assistant.chat.sideQuestion"),
        text: answerText,
      });
      notify(t("assistant.chat.insertedToMainChat"));
    },
    [activeSideSession?.anchorMessageId, appendQuoteDraft, notify, t],
  );

  const handlePromoteSideSession = useCallback(
    async (key: string) => {
      const cur = sideSessionsRef.current[key];
      if (!cur || promotingSide) return;
      const turns = cur.messages
        .filter((m) => !m.error && m.content.trim().length > 0)
        .map((m) => ({ role: m.role, content: m.content }));
      if (turns.length === 0) return;
      setPromotingSide(true);
      try {
        const modelToUse =
          sideQuestionModel || selectedModel || models[0]?.id || "gemini/auto";
        const created = await hubApi.promoteSideQuestion({
          parentThreadId: key === "__draft__" ? null : key,
          projectId: activeProjectIdRef.current ?? null,
          anchorMessageId: cur.anchorMessageId,
          anchorAuthorLabel: cur.anchorAuthorLabel,
          anchorRole: cur.anchorRole,
          selectedText: cur.selectedText,
          model: modelToUse,
          turns,
        });
        handleCloseSideQuestion(key);
        await loadThreads();
        setActiveThreadId(created.threadId);
        setSidePaneFullView(false);
        notify(t("assistant.chat.promotedOk"));
      } catch (e) {
        notify(t("assistant.chat.sideQuestionErr").replace("{e}", (e as Error).message));
      } finally {
        setPromotingSide(false);
      }
    },
    [
      handleCloseSideQuestion,
      loadThreads,
      models,
      notify,
      promotingSide,
      selectedModel,
      sideQuestionModel,
      t,
    ],
  );

  useEffect(
    () => () => {
      if (highlightTimerRef.current !== null) window.clearTimeout(highlightTimerRef.current);
    },
    [],
  );

  // Theo dõi lượt tin nhắn user gần mép trên viewport để tô sáng vạch tương ứng trên minimap.
  const updateActiveTurnFromScroll = useCallback(() => {
    const container = messagesContainerRef.current;
    if (!container || chatTurnAnchors.length < 2) return;
    const cTop = container.getBoundingClientRect().top;
    let current = chatTurnAnchors[0].userMsgId;
    for (const anchor of chatTurnAnchors) {
      const node = container.querySelector(`[data-msg-id="${anchor.userMsgId}"]`);
      if (!(node instanceof HTMLElement)) continue;
      const top = node.getBoundingClientRect().top - cTop;
      if (top <= 140) current = anchor.userMsgId;
      else break;
    }
    setActiveTurnId((prev) => (prev === current ? prev : current));
  }, [chatTurnAnchors]);
  updateActiveTurnFromScrollRef.current = updateActiveTurnFromScroll;

  useEffect(() => {
    if (chatTurnAnchors.length > 0 && activeTurnId === null) {
      setActiveTurnId(chatTurnAnchors[chatTurnAnchors.length - 1].userMsgId);
    }
  }, [chatTurnAnchors, activeTurnId]);

  loadThreadsRef.current = loadThreads;

  // Báo trạng thái đang chạy nền (Desktop, Telegram/Cron hoặc async_exec) lên App Shell để hiện chấm xanh trên Icon Rail.
  useEffect(() => {
    onBusyChange?.(hasLocalLive || hasRemoteLive || hasRunningAsyncJobs);
  }, [hasLocalLive, hasRemoteLive, hasRunningAsyncJobs, onBusyChange]);

  useEffect(() => {
    onActiveThreadChange?.(activeThreadId);
  }, [activeThreadId, onActiveThreadChange]);

  // Đếm thời gian sống cho các tác vụ nền đang chạy.
  useEffect(() => {
    if (!hasRunningAsyncJobs) return;
    setBgElapsedNow(Date.now());
    const id = window.setInterval(() => setBgElapsedNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [hasRunningAsyncJobs]);

  const handleCancelBgJob = useCallback(
    async (jobId: string) => {
      setCancelingJobIds((prev) => ({ ...prev, [jobId]: true }));
      try {
        await hubApi.cancelAssistantAsyncJob(jobId);
        setRunningAsyncJobs((prev) => prev.filter((j) => j.id !== jobId));
        notify(t("assistant.chat.bgTaskCanceled").replace("{id}", jobId));
      } catch (e) {
        notify((e as Error).message);
      } finally {
        setCancelingJobIds((prev) => {
          const next = { ...prev };
          delete next[jobId];
          return next;
        });
      }
    },
    [notify, t],
  );

  useEffect(() => {
    return () => {
      onBusyChange?.(false);
    };
  }, [onBusyChange]);

  // Đăng ký luồng SSE đồng bộ realtime Telegram ↔ Desktop ↔ Cron suốt vòng đời mounted.
  useEffect(() => {
    const controller = new AbortController();
    const scheduleRefreshThreads = () => {
      if (threadsRefreshTimerRef.current) {
        window.clearTimeout(threadsRefreshTimerRef.current);
      }
      threadsRefreshTimerRef.current = window.setTimeout(() => {
        threadsRefreshTimerRef.current = null;
        void loadThreadsRef.current();
      }, 220);
    };

    subscribeAssistantEvents(
      {
        onSnapshot: ({ activeTurns, asyncJobs }) => {
          const nextMap: Record<string, LiveTurnState> = {};
          for (const item of activeTurns) {
            if (localLiveByThreadRef.current[item.threadId]) continue;
            nextMap[item.threadId] = {
              turnId: item.turnId,
              source: item.source,
              model: item.model,
              startedAtMs: item.startedAtMs,
              phase: item.phase ?? "",
              focus: item.focus ?? "",
              steps: Array.isArray(item.steps) ? item.steps : [],
              tools: Array.isArray(item.tools) ? item.tools : [],
              runningTool: item.runningTool
                ? { toolName: item.runningTool.toolName, target: item.runningTool.target ?? null }
                : null,
              attachments: Array.isArray(item.attachments) ? item.attachments : [],
            };
          }
          setRemoteLiveByThread(nextMap);
          setRunningAsyncJobs(
            Array.isArray(asyncJobs)
              ? asyncJobs.filter((j) => j.status === "running")
              : [],
          );
        },
        onAsyncJobUpdated: ({ job }) => {
          setRunningAsyncJobs((prev) => {
            if (job.status === "running") {
              const idx = prev.findIndex((j) => j.id === job.id);
              if (idx >= 0) {
                const next = [...prev];
                next[idx] = job;
                return next;
              }
              return [job, ...prev];
            }
            return prev.filter((j) => j.id !== job.id);
          });
          if (activeThreadIdRef.current === job.threadId) {
            setThreadAsyncJobsMap((prev) => ({ ...prev, [job.id]: job }));
          }
        },
        onTurnStarted: (ev) => {
          if (!localLiveByThreadRef.current[ev.threadId]) {
            setRemoteLiveByThread((prev) => ({
              ...prev,
              [ev.threadId]: {
                turnId: ev.turnId,
                source: ev.source,
                model: ev.model,
                startedAtMs: ev.startedAtMs || Date.now(),
                phase: "",
                focus: ev.focus ?? "",
                steps: [],
                tools: [],
                runningTool: null,
                attachments: [],
              },
            }));
            if (ev.userMessage && activeThreadIdRef.current === ev.threadId) {
              if (isNearBottomRef.current) {
                scrollToBottomOnNextRenderRef.current = true;
              }
              setMessages((prev) => mergeMessagesById(prev, [ev.userMessage!]));
            }
          }
          scheduleRefreshThreads();
        },
        onPhase: (ev) => {
          if (localLiveByThreadRef.current[ev.threadId]) return;
          setRemoteLiveByThread((prev) => {
            const cur = prev[ev.threadId];
            if (!cur || cur.turnId !== ev.turnId) return prev;
            return { ...prev, [ev.threadId]: { ...cur, phase: ev.label || ev.phase } };
          });
        },
        onFocus: (ev) => {
          if (localLiveByThreadRef.current[ev.threadId]) return;
          setRemoteLiveByThread((prev) => {
            const cur = prev[ev.threadId];
            if (!cur || cur.turnId !== ev.turnId) return prev;
            return { ...prev, [ev.threadId]: { ...cur, focus: ev.text } };
          });
        },
        onSteps: (ev) => {
          if (localLiveByThreadRef.current[ev.threadId]) return;
          setRemoteLiveByThread((prev) => {
            const cur = prev[ev.threadId];
            if (!cur || cur.turnId !== ev.turnId) return prev;
            return { ...prev, [ev.threadId]: { ...cur, steps: ev.steps } };
          });
        },
        onToolStart: (ev) => {
          if (localLiveByThreadRef.current[ev.threadId]) return;
          setRemoteLiveByThread((prev) => {
            const cur = prev[ev.threadId];
            if (!cur || cur.turnId !== ev.turnId) return prev;
            return {
              ...prev,
              [ev.threadId]: {
                ...cur,
                runningTool: {
                  toolName: ev.toolName,
                  target: ev.target ?? null,
                  checklistStepIndex: ev.checklistStepIndex ?? null,
                },
              },
            };
          });
        },
        onToolDone: (ev) => {
          if (localLiveByThreadRef.current[ev.threadId]) return;
          setRemoteLiveByThread((prev) => {
            const cur = prev[ev.threadId];
            if (!cur || cur.turnId !== ev.turnId) return prev;
            return {
              ...prev,
              [ev.threadId]: {
                ...cur,
                runningTool: null,
                tools: [
                  ...cur.tools,
                  {
                    step: ev.step,
                    toolName: ev.toolName,
                    ok: ev.ok,
                    summary: ev.summary,
                    target: ev.target ?? null,
                    checklistStepIndex: ev.checklistStepIndex ?? null,
                    durationMs: ev.durationMs ?? null,
                  },
                ],
              },
            };
          });
        },
        onAttachment: (ev) => {
          if (localLiveByThreadRef.current[ev.threadId]) return;
          setRemoteLiveByThread((prev) => {
            const cur = prev[ev.threadId];
            if (!cur || cur.turnId !== ev.turnId) return prev;
            return {
              ...prev,
              [ev.threadId]: {
                ...cur,
                attachments: dedupeChatAttachments([...cur.attachments, ev.attachment]),
              },
            };
          });
        },
        onTurnFinished: (ev) => {
          setRemoteLiveByThread((prev) => {
            if (!prev[ev.threadId] || prev[ev.threadId].turnId !== ev.turnId) return prev;
            const next = { ...prev };
            delete next[ev.threadId];
            return next;
          });
          if (ev.assistantMessage && activeThreadIdRef.current === ev.threadId) {
            if (isNearBottomRef.current) {
              scrollToBottomOnNextRenderRef.current = true;
            }
            setMessages((prev) => mergeMessagesById(prev, [ev.assistantMessage!]));
          } else if (
            !ev.ok &&
            !ev.cancelled &&
            ev.error &&
            !ev.assistantMessage &&
            activeThreadIdRef.current === ev.threadId
          ) {
            notify(t("assistant.chat.sendErr").replace("{e}", ev.error));
          }
          if (activeProjectIdRef.current) {
            void refreshActiveProjectGitStats(activeProjectIdRef.current);
          }
          scheduleRefreshThreads();
        },
      },
      controller.signal,
    );

    return () => {
      controller.abort();
      if (threadsRefreshTimerRef.current) {
        window.clearTimeout(threadsRefreshTimerRef.current);
        threadsRefreshTimerRef.current = null;
      }
    };
  }, []);

  // Đồng bộ Skills và cuộn xuống đáy khi quay lại tab Chat từ menu khác.
  useEffect(() => {
    const becameActive = isActive && !wasActiveRef.current;
    wasActiveRef.current = isActive;
    if (!becameActive) return;
    void hubApi
      .listSkills(activeProjectIdRef.current)
      .then((snap) => setSkillsSnap(snap))
      .catch(() => undefined);
    void hubApi
      .listMcp()
      .then((res) => setMcpServers(res.data))
      .catch(() => undefined);
    void loadAgents();
  }, [isActive, loadAgents]);

  useLayoutEffect(() => {
    if (!isActive || !isNearBottomRef.current) return;
    const el = messagesContainerRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [isActive]);

  // Deep-link từ trang Lịch chạy (mở `assistant:cron:<id>`).
  useEffect(() => {
    if (!initialThreadId) return;
    setSourceFilter("all");
    setAgentFilter("all");
    setActiveThreadId(initialThreadId);
    onConsumeInitialThread?.();
  }, [initialThreadId, onConsumeInitialThread]);

  // Deep-link từ trang Chuyên gia (mở draft chat mới gắn đúng chuyên gia).
  useEffect(() => {
    if (!initialAgentId) return;
    setSourceFilter("all");
    setAgentFilter("all");
    setSelectedProjectId(null);
    setSelectedAgentId(initialAgentId);
    setActiveThreadId(null);
    setMessages([]);
    setLocalCards([]);
    setHasMoreHistory(false);
    setShowScrollBottom(false);
    setSidePaneFullView(false);
    window.requestAnimationFrame(() => textareaRef.current?.focus());
    onConsumeInitialAgent?.();
  }, [initialAgentId, onConsumeInitialAgent]);

  // Tải tin nhắn khi đổi thread.
  useEffect(() => {
    setLocalCards([]);
    if (!activeThreadId) {
      setMessages([]);
      setHasMoreHistory(false);
      return;
    }
    if (skipNextInitialLoadThreadRef.current === activeThreadId) {
      skipNextInitialLoadThreadRef.current = null;
      return;
    }
    void loadInitialMessages(activeThreadId);
    const found = threads.find((th) => th.threadId === activeThreadId);
    if (found) {
      if (found.lastModel) setSelectedModel(found.lastModel);
      setSelectedEffort(found.reasoningEffort ?? "");
      setSelectedAgentId(found.agentId || defaultAgentId);
    }
    // Chỉ chạy lại khi đổi threadId để tránh ghi đè model người dùng vừa chọn.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeThreadId, loadInitialMessages]);

  // Đếm giây live thống nhất theo lượt đang xem (Desktop hoặc Telegram/Cron).
  useEffect(() => {
    if (!activeLiveTurn) {
      setLiveElapsedSec(0);
      return;
    }
    const update = () => {
      setLiveElapsedSec(
        Math.max(0, Math.floor((Date.now() - activeLiveTurn.startedAtMs) / 1000)),
      );
    };
    update();
    const id = window.setInterval(update, 500);
    return () => window.clearInterval(id);
  }, [activeLiveTurn]);

  // Tự cuộn nhẹ khi có tool progress mới nếu người dùng đang ở gần đáy.
  const activeLiveToolsCount = activeLiveTurn?.tools.length ?? 0;
  useEffect(() => {
    if (isNearBottomRef.current && (isActiveThreadRunning || activeLiveToolsCount > 0)) {
      scrollToBottom(true);
    }
  }, [isActiveThreadRunning, activeLiveToolsCount, localCards.length, scrollToBottom]);

  const activeThread = useMemo(
    () => threads.find((th) => th.threadId === activeThreadId) ?? null,
    [threads, activeThreadId],
  );

  const activeProject = useMemo(() => {
    if (activeThread) {
      return activeThread.projectId
        ? projects.find((p) => p.id === activeThread.projectId) ?? null
        : null;
    }
    if (selectedProjectId) {
      return projects.find((p) => p.id === selectedProjectId) ?? null;
    }
    return null;
  }, [activeThread, selectedProjectId, projects]);

  // Đồng bộ tạm thời skills của project đang mở (.agents/skills, .agent/skills, .claude/skills)
  // mà KHÔNG ghi vào cấu hình skills toàn cục.
  useEffect(() => {
    const pid = activeProject?.id ?? null;
    let cancelled = false;
    void hubApi
      .listSkills(pid)
      .then((snap) => {
        if (!cancelled) setSkillsSnap(snap);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [activeProject?.id]);

  useEffect(() => {
    const pid = activeProject?.id ?? null;
    activeProjectIdRef.current = pid;
    let cancelled = false;
    if (!pid) {
      setGitStats({ isGitRepo: false, dirtyCount: 0, totalAdded: 0, totalDeleted: 0 });
      return;
    }
    setGitStats({ isGitRepo: false, dirtyCount: 0, totalAdded: 0, totalDeleted: 0 });
    void hubApi
      .getProjectGitDiff(pid)
      .then((res) => {
        if (cancelled || activeProjectIdRef.current !== pid) return;
        syncActiveProjectGitStats(pid, {
          isGitRepo: res.isGitRepo,
          dirtyCount: res.files.length,
          totalAdded: res.totalAdded,
          totalDeleted: res.totalDeleted,
        });
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [activeProject?.id, syncActiveProjectGitStats]);

  // Tự đồng bộ gitStats khi quay lại cửa sổ Codex Hub (throttle 3s).
  useEffect(() => {
    let lastFocusMs = 0;
    const onFocus = () => {
      if (!activeProjectIdRef.current) return;
      const now = Date.now();
      if (now - lastFocusMs < 3000) return;
      lastFocusMs = now;
      void refreshActiveProjectGitStats(activeProjectIdRef.current);
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refreshActiveProjectGitStats]);

  const pinnedThreads = useMemo(
    () => (debouncedQuery ? [] : threads.filter((th) => th.pinned)),
    [threads, debouncedQuery],
  );
  const projectThreadsMap = useMemo(() => {
    const map: Record<string, AssistantThread[]> = {};
    for (const th of threads) {
      if (th.projectId) {
        if (!map[th.projectId]) map[th.projectId] = [];
        map[th.projectId].push(th);
      }
    }
    return map;
  }, [threads]);
  const generalThreads = useMemo(
    () =>
      debouncedQuery
        ? threads
        : threads.filter((th) => !th.pinned && !th.projectId),
    [threads, debouncedQuery],
  );

  const handleOpenFileLink = useCallback(
    (target: FileLinkTarget) => {
      if (!activeProject && target.path.startsWith("/")) {
        const matched = projects.find((p) => {
          const normRoot = p.rootPath.replace(/\/+$/, "");
          return target.path.startsWith(normRoot + "/");
        });
        if (matched) setSelectedProjectId(matched.id);
      }
      setSidePaneOpen(true);
      setPendingOpenFile({
        path: target.path,
        startLine: target.startLine,
        endLine: target.endLine,
        seq: wsSeqRef.current++,
      });
    },
    [activeProject, projects],
  );

  const latestSessionChangedFiles = useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i -= 1) {
      const m = messages[i];
      if (m.role !== "assistant") continue;
      const { changedFiles } = parseToolSummary(m.toolSummary);
      if (changedFiles && changedFiles.length > 0) return changedFiles;
    }
    return [];
  }, [messages]);

  const handleViewChanges = useCallback(
    (opts?: { scope?: "session" | "git"; files?: string[] }) => {
      setSidePaneOpen(true);
      setPendingTabSwitch({
        kind: "changes",
        changesScope: opts?.scope ?? "git",
        sessionFiles: opts?.files,
        seq: wsSeqRef.current++,
      });
    },
    [],
  );

  const handlePickProjectFolder = useCallback(async () => {
    if (pickingFolder) return;
    setPickingFolder(true);
    try {
      const picked = await pickProjectFolder();
      if (!picked) return;
      const oldBase = newProjectPath.replace(/\/+$/, "").split("/").pop() ?? "";
      const nextBase = picked.replace(/\/+$/, "").split("/").pop() ?? "";
      setNewProjectPath(picked);
      setNewProjectName((prev) => {
        const trimmed = prev.trim();
        if (!trimmed || (oldBase && trimmed === oldBase)) {
          return nextBase;
        }
        return prev;
      });
    } catch (e) {
      notify(t("ws.pickFolderErr").replace("{e}", (e as Error).message));
      setShowManualPath(true);
    } finally {
      setPickingFolder(false);
    }
  }, [pickingFolder, newProjectPath, notify, t]);

  const handleSelectProjectFromPane = useCallback(
    async (pid: string) => {
      setSelectedProjectId(pid);
      setExpandedProjects((prev) => ({ ...prev, [pid]: true }));
      const isUnassignedDesktop =
        activeThread &&
        (activeThread.source || "desktop").toLowerCase() === "desktop" &&
        !activeThread.projectId;
      if (isUnassignedDesktop && activeThread) {
        try {
          await hubApi.updateAssistantThread(activeThread.threadId, { projectId: pid });
          await Promise.all([loadProjects(), loadThreads()]);
        } catch (e) {
          notify((e as Error).message);
        }
      }
    },
    [activeThread, loadProjects, loadThreads, notify],
  );

  const handleAddProject = useCallback(async () => {
    if (addingProject) return;
    const rootPath = newProjectPath.trim();
    if (!rootPath) return;
    setAddingProject(true);
    try {
      const created = await hubApi.createProject({
        name: newProjectName.trim() || undefined,
        rootPath,
        defaultAgentId: newProjectAgentId || null,
      });
      setNewProjectAgentId("");
      const isUnassignedDesktop =
        activeThread &&
        (activeThread.source || "desktop").toLowerCase() === "desktop" &&
        !activeThread.projectId;
      if (isUnassignedDesktop && activeThread) {
        await hubApi
          .updateAssistantThread(activeThread.threadId, { projectId: created.id })
          .catch(() => undefined);
      }
      setAddProjectModalOpen(false);
      setNewProjectPath("");
      setNewProjectName("");
      setShowManualPath(false);
      setSelectedProjectId(created.id);
      setExpandedProjects((prev) => ({ ...prev, [created.id]: true }));
      await Promise.all([loadProjects(), loadThreads()]);
      notify(t("ws.projectAdded").replace("{name}", created.name));
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setAddingProject(false);
    }
  }, [addingProject, newProjectPath, newProjectName, activeThread, loadProjects, loadThreads, notify, t]);

  const enabledSkills = useMemo(
    () => (skillsSnap?.skills ?? []).filter((s) => s.enabled),
    [skillsSnap],
  );

  const slashSuggestions = useMemo(() => {
    if (slashDismissed) return [];
    return filterSlashCommands(composerText, isVi);
  }, [composerText, isVi, slashDismissed]);

  useEffect(() => {
    setSlashIndex(0);
  }, [slashSuggestions.length, composerText]);

  const projectsById = useMemo(() => {
    const map = new Map<string, AssistantProjectItem>();
    for (const p of projects) map.set(p.id, p);
    return map;
  }, [projects]);

  useEffect(() => {
    const pid = activeProject?.id;
    if (!pid) {
      setProjectFilesCache([]);
      setProjectFilesTruncated(false);
      setRemoteContextFiles(null);
      return;
    }
    let cancelled = false;
    void hubApi
      .getProjectTree(pid, { maxEntries: 300 })
      .then((res) => {
        if (cancelled) return;
        setProjectFilesCache(res.entries.filter((e) => !e.isDir));
        setProjectFilesTruncated(res.truncated);
      })
      .catch(() => {
        if (!cancelled) {
          setProjectFilesCache([]);
          setProjectFilesTruncated(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activeProject?.id]);

  const activeContextMention = useMemo(() => {
    if (contextMentionDismissed) return null;
    return findActiveContextMention(composerText, composerCaret);
  }, [composerText, composerCaret, contextMentionDismissed]);

  const localContextFiles = useMemo(() => {
    if (!activeContextMention) return [];
    return filterContextFiles(projectFilesCache, activeContextMention.query, 16);
  }, [activeContextMention, projectFilesCache]);

  useEffect(() => {
    const pid = activeProject?.id;
    const q = activeContextMention?.query.trim() ?? "";
    if (!pid || !activeContextMention || !q) {
      setRemoteContextFiles(null);
      setLoadingContextFiles(false);
      return;
    }
    if (!projectFilesTruncated && localContextFiles.length >= 6) {
      setRemoteContextFiles(null);
      setLoadingContextFiles(false);
      return;
    }
    let cancelled = false;
    setLoadingContextFiles(true);
    const timer = window.setTimeout(() => {
      void hubApi
        .getProjectTree(pid, { q, maxEntries: 40 })
        .then((res) => {
          if (cancelled) return;
          setRemoteContextFiles(res.entries.filter((e) => !e.isDir).slice(0, 16));
        })
        .catch(() => {
          if (!cancelled) setRemoteContextFiles(null);
        })
        .finally(() => {
          if (!cancelled) setLoadingContextFiles(false);
        });
    }, 140);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [activeProject?.id, activeContextMention, projectFilesTruncated, localContextFiles.length]);

  const contextFileSuggestions = useMemo(() => {
    if (!activeContextMention) return [];
    return remoteContextFiles !== null && remoteContextFiles.length > 0
      ? remoteContextFiles
      : localContextFiles;
  }, [activeContextMention, remoteContextFiles, localContextFiles]);

  const contextThreadSuggestions = useMemo(() => {
    if (!activeContextMention) return [];
    return filterContextThreads(threads, activeThreadId, activeContextMention.query, 12);
  }, [activeContextMention, threads, activeThreadId]);

  const contextFlatOptions = useMemo<ContextMentionOption[]>(() => {
    const out: ContextMentionOption[] = [];
    if (contextMentionTab === "all" || contextMentionTab === "files") {
      for (const entry of contextFileSuggestions) {
        out.push({ kind: "file", entry });
      }
    }
    if (contextMentionTab === "all" || contextMentionTab === "threads") {
      for (const thread of contextThreadSuggestions) {
        out.push({
          kind: "thread",
          thread,
          projectName: thread.projectId ? (projectsById.get(thread.projectId)?.name ?? null) : null,
        });
      }
    }
    return out;
  }, [contextMentionTab, contextFileSuggestions, contextThreadSuggestions, projectsById]);

  useEffect(() => {
    setContextMentionIndex(0);
  }, [activeContextMention?.query, contextMentionTab, contextFlatOptions.length]);

  const enabledMcpServers = useMemo(
    () => mcpServers.filter((s) => s.enabled && s.policy !== "deny"),
    [mcpServers],
  );

  const mentionSkillMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const sk of skillsSnap?.skills ?? []) {
      map.set(sk.name.toLowerCase(), sk.name);
    }
    return map;
  }, [skillsSnap]);

  const mentionMcpMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const srv of mcpServers) {
      map.set(srv.name.toLowerCase(), srv.name);
    }
    return map;
  }, [mcpServers]);

  const dollarMentionEntries = useMemo(
    () => buildDollarMentionEntries(enabledSkills, enabledMcpServers),
    [enabledSkills, enabledMcpServers],
  );

  const composerMentionSegments = useMemo(
    () =>
      composerText.includes("$")
        ? tokenizeInlineMentions(composerText, mentionSkillMap, mentionMcpMap)
        : null,
    [composerText, mentionSkillMap, mentionMcpMap],
  );

  const hasComposerMention = useMemo(
    () => Boolean(composerMentionSegments?.some((seg) => seg.kind !== "text")),
    [composerMentionSegments],
  );

  // Tự co giãn chiều cao textarea theo nội dung (28px – 180px) và đồng bộ kích thước backdrop mention.
  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(180, Math.max(28, el.scrollHeight))}px`;
    const bd = textareaBackdropRef.current;
    if (bd) {
      bd.style.width = `${el.clientWidth}px`;
      bd.style.height = `${el.clientHeight}px`;
      bd.scrollTop = el.scrollTop;
    }
  }, [composerText, hasComposerMention, sidePaneOpen]);

  useEffect(() => {
    if (!hasComposerMention) return;
    const el = textareaRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const syncBackdrop = () => {
      const bd = textareaBackdropRef.current;
      if (bd && textareaRef.current) {
        bd.style.width = `${textareaRef.current.clientWidth}px`;
        bd.style.height = `${textareaRef.current.clientHeight}px`;
        bd.scrollTop = textareaRef.current.scrollTop;
      }
    };
    syncBackdrop();
    const ro = new ResizeObserver(syncBackdrop);
    ro.observe(el);
    return () => ro.disconnect();
  }, [hasComposerMention]);

  const activeSkillMention = useMemo(() => {
    if (skillMentionDismissed) return null;
    return findActiveSkillMention(composerText, composerCaret);
  }, [composerText, composerCaret, skillMentionDismissed]);

  const skillSuggestions = useMemo(() => {
    if (!activeSkillMention) return [];
    return filterDollarMentions(dollarMentionEntries, activeSkillMention.query);
  }, [activeSkillMention, dollarMentionEntries]);

  useEffect(() => {
    setSkillMentionIndex(0);
  }, [activeSkillMention?.query, skillSuggestions.length]);

  const insertTriggerIntoComposer = useCallback((trigger: "@" | "$" | "/") => {
    setActivePopover(null);
    if (trigger === "/") {
      setSlashDismissed(false);
      setSkillMentionDismissed(true);
      setContextMentionDismissed(true);
      setComposerText((prev) => (prev.startsWith("/") ? prev : "/"));
      setComposerCaret(1);
      window.setTimeout(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        el.setSelectionRange(1, 1);
      }, 0);
      return;
    }
    setSlashDismissed(true);
    if (trigger === "@") {
      setSkillMentionDismissed(true);
      setContextMentionDismissed(false);
      setContextMentionTab("all");
    } else {
      setContextMentionDismissed(true);
      setSkillMentionDismissed(false);
    }
    const el = textareaRef.current;
    const curText = composerTextRef.current;
    const rawPos =
      el && document.activeElement === el
        ? (el.selectionStart ?? curText.length)
        : curText.length;
    const safePos = Math.max(0, Math.min(rawPos, curText.length));
    const before = curText.slice(0, safePos);
    const after = curText.slice(safePos);
    const needSpace = before.length > 0 && !/\s$/.test(before);
    const inserted = needSpace ? ` ${trigger}` : trigger;
    const nextText = `${before}${inserted}${after}`;
    const nextCaret = before.length + inserted.length;
    setComposerText(nextText);
    setComposerCaret(nextCaret);
    window.setTimeout(() => {
      const inputEl = textareaRef.current;
      if (!inputEl) return;
      inputEl.focus();
      inputEl.setSelectionRange(nextCaret, nextCaret);
    }, 0);
  }, []);

  const attachReferencedThread = useCallback(
    (item: { threadId: string; title: string; messageCount: number }) => {
      if (item.threadId === activeThreadIdRef.current) {
        notify(
          isVi
            ? "Đang ở trong chính cuộc trò chuyện này."
            : "You are already in this conversation.",
        );
        return false;
      }
      let added = false;
      setReferencedThreads((prev) => {
        if (prev.some((x) => x.threadId === item.threadId)) return prev;
        added = true;
        return [...prev, item].slice(0, 5);
      });
      if (added) {
        notify(
          isVi
            ? `Đã đính kèm ngữ cảnh: "${item.title}"`
            : `Attached conversation context: "${item.title}"`,
        );
      }
      return true;
    },
    [isVi, notify],
  );

  const handleSelectContextMention = useCallback(
    (option: ContextMentionOption) => {
      if (!activeContextMention) return;
      const before = composerText.slice(0, activeContextMention.start);
      const after = composerText.slice(activeContextMention.end);
      let token = "";
      if (option.kind === "file") {
        const rel = option.entry.path;
        token = `@${rel} `;
        setReferencedFiles((prev) => (prev.includes(rel) ? prev : [...prev, rel].slice(0, 8)));
      } else {
        const shortTitle =
          option.thread.title.length > 36
            ? `${option.thread.title.slice(0, 36).trimEnd()}…`
            : option.thread.title;
        token = `@${shortTitle} `;
        setReferencedThreads((prev) =>
          prev.some((x) => x.threadId === option.thread.threadId)
            ? prev
            : [
                ...prev,
                {
                  threadId: option.thread.threadId,
                  title: option.thread.title,
                  messageCount: option.thread.messageCount,
                },
              ].slice(0, 5),
        );
      }
      const nextText = `${before}${token}${after}`;
      const nextCaret = before.length + token.length;
      setComposerText(nextText);
      setComposerCaret(nextCaret);
      setContextMentionDismissed(true);
      window.setTimeout(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        el.setSelectionRange(nextCaret, nextCaret);
      }, 0);
    },
    [activeContextMention, composerText],
  );

  const handleForkThread = useCallback(
    async (
      sourceThreadId: string,
      opts?: { upToMessageId?: number; title?: string },
    ) => {
      try {
        const forked = await hubApi.forkAssistantThread(sourceThreadId, opts);
        await loadThreads();
        setSelectedProjectId(forked.projectId ?? null);
        if (forked.projectId) {
          setExpandedProjects((prev) => ({ ...prev, [forked.projectId!]: true }));
        }
        setLocalCards([]);
        setReferencedFiles([]);
        setReferencedThreads([]);
        setSidePaneFullView(false);
        setActiveThreadId(forked.threadId);
        notify(
          isVi
            ? `Đã fork sang chat mới: "${forked.title}"`
            : `Forked to new chat: "${forked.title}"`,
        );
        window.setTimeout(() => textareaRef.current?.focus(), 60);
      } catch (e) {
        notify(
          isVi
            ? `Lỗi fork hội thoại: ${(e as Error).message}`
            : `Failed to fork conversation: ${(e as Error).message}`,
        );
      }
    },
    [isVi, loadThreads, notify],
  );

  const handleSelectSkillMention = useCallback(
    (entry: DollarMentionEntry) => {
      if (!activeSkillMention) return;
      const before = composerText.slice(0, activeSkillMention.start);
      const after = composerText.slice(activeSkillMention.end);
      const token = `$${entry.name} `;
      const nextText = `${before}${token}${after}`;
      const nextCaret = before.length + token.length;
      setComposerText(nextText);
      setComposerCaret(nextCaret);
      setSkillMentionDismissed(true);
      window.setTimeout(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        el.setSelectionRange(nextCaret, nextCaret);
      }, 0);
    },
    [activeSkillMention, composerText],
  );

  const pushLocalCard = useCallback((card: Omit<LocalSystemCard, "id">) => {
    setLocalCards((prev) => {
      const base = card.kind ? prev.filter((c) => c.kind !== card.kind) : prev;
      return [...base, { ...card, id: `lc_${Date.now()}_${Math.random()}` }];
    });
    window.setTimeout(() => scrollToBottom(true), 20);
  }, [scrollToBottom]);

  const handleChangeSafetyMode = useCallback(
    async (nextFull: boolean) => {
      if (savingSafety) return;
      setSavingSafety(true);
      try {
        const cur = await hubApi.getAssistant();
        await hubApi.saveAssistant({
          ...cur,
          securityFullAccess: nextFull,
        });
        await onRefreshConfig?.();
        setLocalCards((prev) => prev.filter((c) => c.kind !== "approval"));
        notify(
          nextFull
            ? isVi
              ? "Đã bật Full access."
              : "Enabled Full access."
            : isVi
              ? "Đã chuyển về Safe mode."
              : "Switched to Safe mode.",
        );
      } catch (e) {
        notify((e as Error).message);
      } finally {
        setSavingSafety(false);
      }
    },
    [savingSafety, onRefreshConfig, notify, isVi],
  );

  const handleSelectModel = useCallback(
    async (modelId: string) => {
      setSelectedModel(modelId);
      if (activeThreadId) {
        await hubApi
          .updateAssistantThread(activeThreadId, { model: modelId })
          .catch(() => undefined);
        void loadThreads();
      }
    },
    [activeThreadId, loadThreads],
  );

  const handleSelectEffort = useCallback(
    async (effort: string) => {
      setSelectedEffort(effort);
      if (activeThreadId) {
        await hubApi
          .updateAssistantThread(activeThreadId, {
            reasoningEffort: effort || "default",
          })
          .catch(() => undefined);
        void loadThreads();
      }
    },
    [activeThreadId, loadThreads],
  );

  const defaultAgentId = useMemo(
    () => agents.find((a) => a.isDefault)?.id ?? agents[0]?.id ?? "",
    [agents],
  );

  useEffect(() => {
    if (agents.length === 0) return;
    if (!selectedAgentId || !agents.some((a) => a.id === selectedAgentId)) {
      setSelectedAgentId(defaultAgentId);
    }
  }, [agents, defaultAgentId, selectedAgentId]);

  const activeSpecialist = useMemo(
    () =>
      agents.find((a) => a.id === selectedAgentId) ??
      agents.find((a) => a.id === defaultAgentId) ??
      agents[0] ??
      null,
    [agents, defaultAgentId, selectedAgentId],
  );

  micLatestCtxRef.current = {
    composerText,
    projectId: activeProject?.id ?? null,
    agentId: activeSpecialist?.id ?? null,
  };

  const handleSelectAgent = useCallback(
    async (agentId: string) => {
      setActivePopover(null);
      setSelectedAgentId(agentId);
      const picked = agents.find((a) => a.id === agentId);
      if (!activeThreadId && picked) {
        if (picked.defaultModel) setSelectedModel(picked.defaultModel);
        if (picked.defaultReasoningEffort) setSelectedEffort(picked.defaultReasoningEffort);
      }
      if (activeThreadId) {
        await hubApi
          .updateAssistantThread(activeThreadId, { agentId })
          .catch(() => undefined);
        void loadThreads();
      }
      textareaRef.current?.focus();
    },
    [activeThreadId, agents, loadThreads],
  );

  const startDraftChat = useCallback(
    (projectId: string | null) => {
      setActivePopover(null);
      setProjectPickerQuery("");
      setSelectedProjectId(projectId);
      if (projectId) {
        setExpandedProjects((prev) => ({ ...prev, [projectId]: true }));
        const proj = projects.find((p) => p.id === projectId);
        if (proj?.defaultAgentId) {
          setSelectedAgentId(proj.defaultAgentId);
        } else if (agentFilter !== "all") {
          setSelectedAgentId(agentFilter);
        } else {
          setSelectedAgentId(defaultAgentId);
        }
      } else if (agentFilter !== "all") {
        setSelectedAgentId(agentFilter);
      } else {
        setSelectedAgentId(defaultAgentId);
      }
      if (activeThreadId === null && messages.length === 0) {
        textareaRef.current?.focus();
        return;
      }
      setActiveThreadId(null);
      setMessages([]);
      setLocalCards([]);
      setHasMoreHistory(false);
      setShowScrollBottom(false);
      setSidePaneFullView(false);
      window.requestAnimationFrame(() => textareaRef.current?.focus());
    },
    [activeThreadId, agentFilter, defaultAgentId, messages.length, projects],
  );

  const handleSelectComposerProject = useCallback(
    async (pid: string | null) => {
      setActivePopover(null);
      setProjectPickerQuery("");
      setSelectedProjectId(pid);
      if (pid) {
        setExpandedProjects((prev) => ({ ...prev, [pid]: true }));
      }
      if (activeThreadId) {
        try {
          await hubApi.updateAssistantThread(activeThreadId, { projectId: pid });
          await loadThreads();
        } catch (e) {
          notify(t("assistant.chat.sendErr").replace("{e}", (e as Error).message));
        }
      }
      textareaRef.current?.focus();
    },
    [activeThreadId, loadThreads, notify, t],
  );

  const createNewThread = useCallback(
    async (
      projectIdOverride?: string | null,
      initialTitle?: string,
    ): Promise<string | null> => {
      try {
        const targetPid =
          projectIdOverride !== undefined ? projectIdOverride : selectedProjectId ?? null;
        const created = await hubApi.createAssistantThread({
          title: initialTitle,
          model: selectedModel || defaultModel || "gemini/auto",
          reasoningEffort: selectedEffort || null,
          projectId: targetPid,
          agentId: selectedAgentId || null,
        });
        skipNextInitialLoadThreadRef.current = created.threadId;
        setSelectedProjectId(targetPid);
        if (targetPid) {
          setExpandedProjects((prev) => ({ ...prev, [targetPid]: true }));
        }
        setLocalCards([]);
        setHasMoreHistory(false);
        setActiveThreadId(created.threadId);
        setSidePaneFullView(false);
        await loadThreads();
        void loadProjects();
        textareaRef.current?.focus();
        return created.threadId;
      } catch (e) {
        notify(t("assistant.chat.sendErr").replace("{e}", (e as Error).message));
        return null;
      }
    },
    [selectedProjectId, selectedModel, defaultModel, selectedEffort, loadThreads, loadProjects, notify, t],
  );

  const addImageFiles = useCallback(
    async (files: FileList | File[]) => {
      const list = Array.from(files).filter((f) => f.type.startsWith("image/"));
      if (list.length === 0) return;
      const slots = MAX_IMAGES - pendingImages.length;
      if (slots <= 0) {
        notify(t("assistant.chat.maxImages"));
        return;
      }
      const next: DesktopImageInput[] = [];
      for (const file of list.slice(0, slots)) {
        if (file.size > MAX_IMAGE_BYTES) {
          notify(t("assistant.chat.imageTooLarge").replace("{name}", file.name));
          continue;
        }
        const dataUrl = await new Promise<string>((resolve, reject) => {
          const reader = new FileReader();
          reader.onload = () => resolve(String(reader.result || ""));
          reader.onerror = () => reject(new Error("read failed"));
          reader.readAsDataURL(file);
        }).catch(() => "");
        if (dataUrl) {
          next.push({
            name: file.name || `image-${Date.now()}.png`,
            mimeType: file.type || "image/png",
            dataUrl,
          });
        }
      }
      if (next.length > 0) {
        setPendingImages((prev) => [...prev, ...next].slice(0, MAX_IMAGES));
      }
    },
    [pendingImages.length, notify, t],
  );

  const handlePaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const items = Array.from(e.clipboardData?.items ?? []);
    const imgFiles: File[] = [];
    for (const item of items) {
      if (item.type.startsWith("image/")) {
        const f = item.getAsFile();
        if (f) imgFiles.push(f);
      }
    }
    if (imgFiles.length > 0) {
      e.preventDefault();
      void addImageFiles(imgFiles);
    }
  };

  const isInternalThreadDrag = (dt: DataTransfer | null): boolean => {
    if (draggingThreadRef.current) return true;
    if (!dt) return false;
    return Array.from(dt.types ?? []).includes("application/x-codex-hub-thread");
  };

  const handleDrop = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setIsDragging(false);
    setIsThreadDropOver(false);

    // Ưu tiên ref nội bộ (phòng WKWebView macOS làm rỗng custom MIME khi drop).
    let droppedThread = draggingThreadRef.current;
    draggingThreadRef.current = null;
    if (!droppedThread) {
      const rawJson = e.dataTransfer?.getData("application/x-codex-hub-thread");
      if (rawJson) {
        try {
          const parsed = JSON.parse(rawJson) as {
            threadId?: string;
            title?: string;
            messageCount?: number;
          };
          if (parsed.threadId) {
            droppedThread = {
              threadId: parsed.threadId,
              title: parsed.title || parsed.threadId,
              messageCount: parsed.messageCount ?? 0,
            };
          }
        } catch {
          // Bỏ qua lỗi parse.
        }
      }
    }
    if (!droppedThread) {
      const plain = e.dataTransfer?.getData("text/plain") ?? "";
      if (plain.startsWith("codex-hub-thread:")) {
        const tid = plain.slice("codex-hub-thread:".length).trim();
        const found = threads.find((th) => th.threadId === tid);
        if (found) {
          droppedThread = {
            threadId: found.threadId,
            title: found.title,
            messageCount: found.messageCount,
          };
        }
      }
    }
    if (droppedThread) {
      attachReferencedThread(droppedThread);
      window.setTimeout(() => textareaRef.current?.focus(), 20);
      return;
    }

    if (e.dataTransfer?.files?.length) {
      void addImageFiles(e.dataTransfer.files);
    }
  };

  const handleStop = useCallback(
    async (targetThreadIdOverride?: string, opts?: { isSteer?: boolean }) => {
      const targetTid = targetThreadIdOverride ?? activeThreadIdRef.current;
      if (!targetTid) return;
      if (!opts?.isSteer) {
        manualStopThreadsRef.current.add(targetTid);
      } else {
        manualStopThreadsRef.current.delete(targetTid);
      }

      const localTurn = localLiveByThreadRef.current[targetTid];
      if (localTurn) {
        // Giữ lại ngay các bước/tool đã render hoặc chèn thông báo dừng chủ động (tránh xóa trắng giao diện).
        const hasPartial =
          localTurn.tools.length > 0 ||
          localTurn.steps.length > 0 ||
          localTurn.attachments.length > 0;
        const shouldShowStopNotice = !opts?.isSteer && activeThreadIdRef.current === targetTid;
        const stoppedTempId = -Date.now();
        if (shouldShowStopNotice) {
          const toolSummary = hasPartial
            ? localTurn.steps.length > 0
              ? JSON.stringify({
                  version: 2,
                  steps: localTurn.steps,
                  tools: localTurn.tools,
                })
              : JSON.stringify(localTurn.tools)
            : null;
          const stoppedMsg: AssistantMessageItem = {
            id: stoppedTempId,
            threadId: targetTid,
            role: "assistant",
            source: localTurn.source || "desktop",
            content: hasPartial
              ? isVi
                ? `Đã dừng giữa chừng (đã chạy ${localTurn.tools.length} lệnh/công cụ). Nhắn "check tiếp" hoặc "tiếp tục" để AI làm tiếp từ tiến độ này.`
                : `Stopped mid-turn (${localTurn.tools.length} tool call(s) completed). Send "continue" to resume from this progress.`
              : isVi
                ? "Bạn đã dừng câu trả lời."
                : "You stopped this response.",
            toolSummary,
            attachments: hasPartial ? localTurn.attachments : [],
            model: localTurn.model || null,
            reasoningEffort: null,
            workedMs: Math.max(0, Date.now() - localTurn.startedAtMs),
            createdAtMs: Date.now(),
          };
          setMessages((prev) => [
            ...prev
              .filter((m) => m.id > 0)
              .map((m) =>
                m.role === "user" && m.sendStatus === "sending"
                  ? { ...m, sendStatus: undefined, sendError: null }
                  : m,
              ),
            stoppedMsg,
          ]);
        }

        abortByThreadRef.current.get(targetTid)?.abort();
        abortByThreadRef.current.delete(targetTid);
        if (localTurn.turnId) {
          await hubApi.stopAssistantChat(localTurn.turnId).catch(() => undefined);
        }
        setLocalLiveByThread((prev) => {
          if (!prev[targetTid]) return prev;
          const next = { ...prev };
          delete next[targetTid];
          return next;
        });
        if (shouldShowStopNotice) {
          window.setTimeout(() => {
            if (activeThreadIdRef.current !== targetTid) return;
            void hubApi
              .listAssistantMessages(targetTid, undefined, 10)
              .then((res) => {
                if (activeThreadIdRef.current !== targetTid) return;
                const hasServerStopMsg = res.data.some(
                  (m) =>
                    m.role === "assistant" &&
                    (m.content.includes("Bạn đã dừng câu trả lời") ||
                      m.content.includes("Đã dừng giữa chừng")),
                );
                setMessages((prev) => {
                  const base = hasServerStopMsg
                    ? prev.filter((m) => m.id > 0)
                    : prev.filter((m) => m.id > 0 || m.id === stoppedTempId);
                  return mergeMessagesById(base, res.data);
                });
              })
              .catch(() => undefined);
          }, 500);
        }
        return;
      }

      const remoteTurn = remoteLiveByThread[targetTid];
      if (remoteTurn?.turnId) {
        await hubApi
          .stopAssistantChat(remoteTurn.turnId)
          .catch((e: unknown) => notify((e as Error).message));
        if (!opts?.isSteer && activeThreadIdRef.current === targetTid) {
          window.setTimeout(() => {
            if (activeThreadIdRef.current !== targetTid) return;
            void hubApi
              .listAssistantMessages(targetTid, undefined, 10)
              .then((res) => {
                if (activeThreadIdRef.current !== targetTid) return;
                setMessages((prev) => mergeMessagesById(prev.filter((m) => m.id > 0), res.data));
              })
              .catch(() => undefined);
          }, 500);
        }
      }
    },
    [remoteLiveByThread, notify, isVi],
  );

  const executeSlashCommand = useCallback(
    async (raw: string): Promise<boolean> => {
      if (!raw.startsWith("/")) return false;
      const spaceIdx = raw.indexOf(" ");
      const cmd = (spaceIdx === -1 ? raw.slice(1) : raw.slice(1, spaceIdx)).toLowerCase();
      const arg = spaceIdx === -1 ? "" : raw.slice(spaceIdx + 1).trim();

      if (!SLASH_COMMANDS.some((c) => c.name === cmd)) {
        return false;
      }

      setComposerText("");
      setSlashDismissed(false);

      switch (cmd) {
        case "new":
          startDraftChat(activeProject?.id ?? null);
          return true;
        case "fork":
          if (!activeThreadId) {
            notify(
              isVi
                ? "Chưa có cuộc trò chuyện nào để fork."
                : "No active conversation to fork.",
            );
            return true;
          }
          await handleForkThread(activeThreadId, arg ? { title: arg } : undefined);
          return true;
        case "stop":
          if (isActiveThreadRunning) {
            await handleStop();
          } else {
            notify(t("assistant.chat.noActiveTurn"));
          }
          return true;
        case "threads":
          searchInputRef.current?.focus();
          return true;
        case "skills":
          insertTriggerIntoComposer("$");
          return true;
        case "memory":
          onNavigateAssistantTab?.("memory");
          return true;
        case "cron":
          onNavigateAssistantTab?.("schedules");
          return true;
        case "model": {
          if (arg) {
            const needle = arg.toLowerCase();
            const found = models.find(
              (m) =>
                m.enabled &&
                (m.id.toLowerCase() === needle ||
                  m.id.toLowerCase().includes(needle) ||
                  m.display_name.toLowerCase().includes(needle)),
            );
            if (found) {
              await handleSelectModel(found.id);
              notify(t("assistant.chat.modelSwitched").replace("{m}", found.display_name || found.id));
              return true;
            }
          }
          setActivePopover("model");
          return true;
        }
        case "thinking": {
          const norm = arg.toLowerCase() === "default" ? "" : arg.toLowerCase();
          if (arg && VALID_EFFORTS.has(norm)) {
            await handleSelectEffort(norm);
            notify(
              t("assistant.chat.thinkingSwitched").replace(
                "{level}",
                norm || t("assistant.effortDefault"),
              ),
            );
            return true;
          }
          setActivePopover("thinking");
          return true;
        }
        case "remember": {
          if (!arg) {
            setComposerText("/remember ");
            textareaRef.current?.focus();
            return true;
          }
          try {
            const res = await hubApi.rememberAssistantNote(arg);
            notify(res.message || t("assistant.chat.rememberOk"));
          } catch (e) {
            notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
          }
          return true;
        }
        case "status": {
          try {
            const [hz, asst, tg] = await Promise.all([
              hubApi.healthz(),
              hubApi.getAssistant(),
              hubApi.getTelegram(),
            ]);
            pushLocalCard({
              kind: "status",
              title: isVi ? "Trạng thái hệ thống (/status)" : "System status (/status)",
              rows: [
                {
                  label: "Gateway",
                  value: `${hz.status} · v${hz.version} · active=${hz.activeTurns}`,
                  badge: hz.ok ? "ready" : "error",
                },
                {
                  label: isVi ? "Model mặc định" : "Default model",
                  value: asst.defaultModel,
                  badge: "neutral",
                },
                {
                  label: isVi ? "Tự học (Learning Tools)" : "Learning tools",
                  value: asst.learningToolsEnabled !== false ? "ON" : "OFF",
                  badge: asst.learningToolsEnabled !== false ? "ready" : "neutral",
                },
                {
                  label: "Telegram Bridge",
                  value: tg.running
                    ? `${isVi ? "Đang chạy" : "Running"} · ${tg.processedMessages} msg`
                    : isVi
                      ? "Đã dừng"
                      : "Stopped",
                  badge: tg.running ? "ready" : "neutral",
                },
              ],
            });
          } catch (e) {
            notify((e as Error).message);
          }
          return true;
        }
        case "limits": {
          try {
            const res = await hubApi.listLimits();
            const items = res.data ?? [];
            pushLocalCard({
              kind: "limits",
              title: isVi ? "Quota tài khoản AI Web (/limits)" : "Web AI quotas (/limits)",
              body:
                items.length === 0
                  ? isVi
                    ? "Chưa có dữ liệu hạn mức."
                    : "No quota records yet."
                  : undefined,
              rows: items.map((it) => {
                const bucketText =
                  it.buckets && it.buckets.length > 0
                    ? it.buckets
                        .map((b) =>
                          b.percentUsed !== null
                            ? `${b.label}: ${b.usedText || `${b.percentUsed}%`}`
                            : `${b.label}: ${b.remainingText || "—"}`,
                        )
                        .join(" · ")
                    : "";
                return {
                  label: `${it.provider} / ${it.profileId}`,
                  value: bucketText || it.summary || it.status,
                  badge:
                    it.status === "ok" || it.status === "ready"
                      ? "ready"
                      : it.status === "blocked" || it.status === "exhausted" || it.status === "error"
                        ? "error"
                        : "warning",
                };
              }),
            });
          } catch (e) {
            notify((e as Error).message);
          }
          return true;
        }
        case "mcp": {
          try {
            const res = await hubApi.listMcp();
            const items = res.data ?? [];
            pushLocalCard({
              kind: "mcp",
              title: isVi ? `Trạng thái MCP (${items.length})` : `MCP status (${items.length})`,
              body:
                items.length === 0
                  ? isVi
                    ? "Chưa cấu hình MCP server nào."
                    : "No MCP servers configured yet."
                  : undefined,
              rows: items.map((srv) => ({
                label: srv.name,
                value: `${srv.transport} · policy=${srv.policy}`,
                badge: srv.enabled ? "ready" : "neutral",
              })),
            });
          } catch (e) {
            notify((e as Error).message);
          }
          return true;
        }
        case "approval": {
          const isFull = Boolean(securityFullAccess);
          pushLocalCard({
            kind: "approval",
            title: isVi ? "Chế độ duyệt thao tác (/approval)" : "Safety mode (/approval)",
            body: isFull ? t("assistant.chat.approvalFull") : t("assistant.chat.approvalSafe"),
            rows: [
              {
                label: isVi ? "Chế độ hiện tại" : "Current mode",
                value: isFull ? "Full access" : "Safe mode",
                badge: isFull ? "warning" : "ready",
              },
            ],
            actions: [
              {
                label: isFull
                  ? isVi
                    ? "Chuyển về Safe mode"
                    : "Switch to Safe mode"
                  : isVi
                    ? "Bật Full access"
                    : "Enable Full access",
                primary: isFull,
                onClick: () => {
                  void handleChangeSafetyMode(!isFull);
                },
              },
              {
                label: isVi ? "Mở Cấu hình & Telegram" : "Open Settings & Telegram",
                onClick: () => onNavigateAssistantTab?.("settings"),
              },
            ],
          });
          return true;
        }
        case "menu": {
          pushLocalCard({
            kind: "menu",
            title: isVi ? "Bảng lệnh nhanh (/menu)" : "Quick command menu (/menu)",
            actions: [
              { label: isVi ? "Trạng thái" : "Status", cmd: "/status" },
              { label: "Quota", cmd: "/limits" },
              { label: "Model", cmd: "/model" },
              { label: "Thinking", cmd: "/thinking" },
              { label: "Skills", cmd: "/skills" },
              { label: "MCP", cmd: "/mcp" },
              { label: isVi ? "Bộ nhớ" : "Memory", cmd: "/memory" },
              { label: "Cron", cmd: "/cron" },
              { label: isVi ? "Hội thoại mới" : "New chat", cmd: "/new" },
              { label: isVi ? "Dừng lượt" : "Stop", cmd: "/stop" },
              { label: isVi ? "An toàn" : "Approval", cmd: "/approval" },
              { label: isVi ? "Trợ giúp" : "Help", cmd: "/help" },
            ],
          });
          return true;
        }
        case "help": {
          pushLocalCard({
            kind: "help",
            title: isVi ? "Hướng dẫn lệnh nhanh (/help)" : "Quick commands guide (/help)",
            rows: SLASH_COMMANDS.map((c) => ({
              label: `/${c.name}${c.argsHint ? ` ${c.argsHint}` : ""}`,
              value: isVi ? c.descVi : c.descEn,
              badge: "neutral",
            })),
          });
          return true;
        }
        default:
          return false;
      }
    },
    [
      createNewThread,
      isActiveThreadRunning,
      handleStop,
      notify,
      t,
      onNavigateAssistantTab,
      models,
      handleSelectModel,
      handleSelectEffort,
      pushLocalCard,
      handleChangeSafetyMode,
      isVi,
      securityFullAccess,
      onRefreshConfig,
      insertTriggerIntoComposer,
      activeThreadId,
      handleForkThread,
    ],
  );

  const handleSelectSlashItem = useCallback(
    (cmd: SlashCommandDef) => {
      if (cmd.needsArgs) {
        setComposerText(`/${cmd.name} `);
        setSlashDismissed(true);
        textareaRef.current?.focus();
      } else {
        void executeSlashCommand(`/${cmd.name}`);
      }
    },
    [executeSlashCommand],
  );

  const handleSend = async (
    overrideText?: string,
    opts?: {
      bypassQueue?: boolean;
      imagesOverride?: DesktopImageInput[];
      skillsOverride?: string[];
      referencedFilesOverride?: string[];
      referencedThreadsOverride?: string[];
      quotesOverride?: DesktopChatQuoteInput[];
      targetThreadOverride?: string;
      modelOverride?: string;
      reasoningEffortOverride?: string;
      projectIdOverride?: string | null;
      agentIdOverride?: string | null;
      isRetry?: boolean;
    },
  ) => {
    const raw = (overrideText ?? composerText).trim();
    const imagesDraft = opts?.imagesOverride ?? pendingImages;
    const filesDraft = opts?.referencedFilesOverride ?? referencedFiles;
    const threadsDraft =
      opts?.referencedThreadsOverride ?? referencedThreads.map((x) => x.threadId);
    const quotesDraft = opts?.quotesOverride ?? pendingQuotes;
    if (
      !raw &&
      imagesDraft.length === 0 &&
      filesDraft.length === 0 &&
      threadsDraft.length === 0 &&
      quotesDraft.length === 0
    ) {
      return;
    }

    if (!opts?.bypassQueue && !opts?.isRetry && raw.startsWith("/")) {
      const handled = await executeSlashCommand(raw);
      if (handled) return;
    }

    let targetThreadId = opts?.targetThreadOverride ?? activeThreadId;
    if (!targetThreadId) {
      const normalized = raw.replace(/\s+/g, " ").trim();
      const autoTitle = normalized
        ? normalized.length > 60
          ? `${normalized.slice(0, 60).trimEnd()}…`
          : normalized
        : undefined;
      targetThreadId = await createNewThread(selectedProjectId, autoTitle);
      if (!targetThreadId) return;
    }
    const isBusy = Boolean(
      localLiveByThreadRef.current[targetThreadId] || remoteLiveByThread[targetThreadId],
    );
    if (isBusy && !opts?.bypassQueue) {
      const queuedItem: QueuedDraft = {
        id: `q_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`,
        text: raw,
        images: [...imagesDraft],
        skills: [...(opts?.skillsOverride ?? selectedSkills)],
        referencedFiles: [...filesDraft],
        referencedThreads: [...threadsDraft],
        quotes: [...quotesDraft],
        model: selectedModel,
        reasoningEffort: selectedEffort,
        projectId: activeProject?.id ?? null,
        agentId: selectedAgentId || null,
        createdAtMs: Date.now(),
      };
      manualStopThreadsRef.current.delete(targetThreadId);
      setQueuedByThread((prev) => ({
        ...prev,
        [targetThreadId]: [...(prev[targetThreadId] ?? []), queuedItem],
      }));
      setComposerText("");
      setSlashDismissed(false);
      setContextMentionDismissed(false);
      setPendingImages([]);
      setReferencedFiles([]);
      setReferencedThreads([]);
      setPendingQuotes([]);
      textareaRef.current?.focus();
      return;
    }

    manualStopThreadsRef.current.delete(targetThreadId);
    const effectiveModel = opts?.modelOverride ?? selectedModel;
    const effectiveEffort = opts?.reasoningEffortOverride ?? selectedEffort;
    const effectiveProjectId =
      opts?.projectIdOverride !== undefined
        ? opts.projectIdOverride
        : (activeProject?.id ?? null);
    const effectiveAgentId =
      opts?.agentIdOverride !== undefined
        ? opts.agentIdOverride
        : (selectedAgentId || null);
    const isViewingTarget = activeThreadIdRef.current === targetThreadId;
    const imagesToSend = [...imagesDraft];
    const filesToSend = [...filesDraft];
    const threadsToSend = [...threadsDraft];
    const quotesToSend = [...quotesDraft];
    const mentionedSkills = extractMentionedSkills(raw, enabledSkills);
    const skillsToSend = opts?.isRetry
      ? [...(opts.skillsOverride ?? [])]
      : Array.from(
          new Set([...(opts?.skillsOverride ?? selectedSkills), ...mentionedSkills]),
        );
    const optimisticId = -Date.now();
    const optimisticAttachments: ChatAttachmentItem[] = [
      ...quotesToSend.map((q) => ({
        relativePath: q.messageId && q.messageId > 0 ? `msg:${q.messageId}` : "",
        fileName:
          q.authorLabel ||
          (q.role === "user"
            ? t("assistant.chat.quoteFromYou")
            : t("assistant.chat.quoteFromAssistant")),
        kind: "quote_ref",
        mimeType: q.role || "assistant",
        caption: q.text,
        sizeBytes: q.text.length,
      })),
      ...imagesToSend.map((img, idx) => ({
        relativePath: "",
        fileName: img.name || `image-${idx + 1}.png`,
        kind: "image",
        mimeType: img.mimeType || "image/png",
        sizeBytes: 0,
        previewUrl: img.dataUrl,
      })),
      ...filesToSend.map((rel) => {
        const parsed = parseFileRefSpec(rel);
        return {
          relativePath: rel,
          fileName: parsed.path.split("/").pop() || parsed.path,
          kind: "file_ref",
          mimeType: "text/plain",
          caption: rel,
          sizeBytes: 0,
        };
      }),
      ...threadsToSend.map((tid) => {
        const meta =
          referencedThreads.find((x) => x.threadId === tid) ??
          threads.find((x) => x.threadId === tid);
        return {
          relativePath: tid,
          fileName: meta?.title || tid,
          kind: "thread_ref",
          mimeType: "application/x-codex-hub-thread",
          caption: meta ? `${meta.messageCount} tin nhắn` : null,
          sizeBytes: meta?.messageCount ?? 0,
        };
      }),
    ];
    const optimisticUser: AssistantMessageItem = {
      id: optimisticId,
      threadId: targetThreadId,
      role: "user",
      source: "desktop",
      content:
        raw ||
        (imagesToSend.length > 0
          ? isVi
            ? "Hãy xem ảnh đính kèm."
            : "Please inspect the attached image(s)."
          : isVi
            ? "Hãy xem các ngữ cảnh đính kèm."
            : "Please inspect the attached context."),
      attachments: optimisticAttachments,
      model: effectiveModel,
      reasoningEffort: effectiveEffort || null,
      createdAtMs: Date.now(),
      sendStatus: imagesToSend.length > 0 ? "sending" : undefined,
      sendError: null,
      retryPayload: {
        message: raw,
        images: imagesToSend,
        skillNames: skillsToSend,
        referencedFiles: filesToSend,
        referencedThreads: threadsToSend,
        quotes: quotesToSend,
      },
    };

    const prevMaxMessageId = messagesRef.current.reduce(
      (mx, item) => (item.threadId === targetThreadId && item.id > mx ? item.id : mx),
      0,
    );

    const markOptimisticError = (msg: string) => {
      if (activeThreadIdRef.current !== targetThreadId) return;
      setMessages((prev) =>
        prev.map((item) =>
          item.id === optimisticId
            ? { ...item, sendStatus: "error", sendError: msg }
            : item,
        ),
      );
    };

    const syncCheckpointOrMarkError = async (msg: string) => {
      try {
        const res = await hubApi.listAssistantMessages(targetThreadId, undefined, 10);
        const hasNewAssistantCheckpoint = res.data.some(
          (item) => item.role === "assistant" && item.id > prevMaxMessageId,
        );
        if (hasNewAssistantCheckpoint) {
          const hasNewTurnError = res.data.some(
            (item) =>
              item.role === "assistant" &&
              item.id > prevMaxMessageId &&
              parseToolSummary(item.toolSummary).turnError,
          );
          if (hasNewTurnError) {
            notify(t("assistant.chat.sendErr").replace("{e}", msg));
          }
          if (activeThreadIdRef.current === targetThreadId) {
            setMessages((prev) => mergeMessagesById(prev, res.data, optimisticId));
          }
          void loadThreads();
          if (activeProjectIdRef.current) {
            void refreshActiveProjectGitStats(activeProjectIdRef.current);
          }
          return;
        }
      } catch {
        // Bỏ qua lỗi fetch phụ và hiển thị thông báo lỗi như bình thường.
      }
      markOptimisticError(msg);
      notify(t("assistant.chat.sendErr").replace("{e}", msg));
    };

    const updateLocalTurn = (patch: (cur: LiveTurnState) => LiveTurnState) => {
      setLocalLiveByThread((prev) => {
        const cur = prev[targetThreadId];
        if (!cur) return prev;
        return { ...prev, [targetThreadId]: patch(cur) };
      });
    };

    if (isViewingTarget) {
      scrollToBottomOnNextRenderRef.current = true;
      setMessages((prev) => [...prev, optimisticUser]);
    }
    if (raw) {
      const normalized = raw.replace(/\s+/g, " ").trim();
      const autoTitle =
        normalized.length > 60 ? `${normalized.slice(0, 60).trimEnd()}…` : normalized;
      setThreads((prev) =>
        prev.map((th) => {
          if (th.threadId !== targetThreadId) return th;
          const lower = th.title.trim().toLowerCase();
          const isPlaceholder =
            !lower ||
            lower === "cuộc trò chuyện mới" ||
            lower === "new conversation" ||
            lower === "new chat";
          return isPlaceholder ? { ...th, title: autoTitle } : th;
        }),
      );
    }
    if (!opts?.isRetry && !opts?.bypassQueue) {
      setComposerText("");
      setSlashDismissed(false);
      setContextMentionDismissed(false);
      setPendingImages([]);
      setReferencedFiles([]);
      setReferencedThreads([]);
      setPendingQuotes([]);
    }
    setLocalLiveByThread((prev) => ({
      ...prev,
      [targetThreadId]: {
        turnId: "",
        source: "desktop",
        model: effectiveModel,
        startedAtMs: Date.now(),
        phase: isVi ? "Đang gửi yêu cầu..." : "Submitting...",
        focus: "",
        steps: [],
        tools: [],
        runningTool: null,
        attachments: [],
      },
    }));

    const controller = new AbortController();
    abortByThreadRef.current.set(targetThreadId, controller);

    try {
      await streamAssistantChat(
        {
          threadId: targetThreadId,
          message: raw,
          model: effectiveModel || null,
          reasoningEffort: effectiveEffort || null,
          skillNames: skillsToSend,
          images: imagesToSend,
          projectId: effectiveProjectId,
          agentId: effectiveAgentId,
          referencedFiles: filesToSend,
          referencedThreads: threadsToSend,
          quotes: quotesToSend,
        },
        {
          onMeta: (m) => {
            updateLocalTurn((cur) => ({ ...cur, turnId: m.turnId }));
          },
          onPhase: (p) => updateLocalTurn((cur) => ({ ...cur, phase: p.label || p.phase })),
          onFocus: (ev) => {
            if (ev.text) updateLocalTurn((cur) => ({ ...cur, focus: ev.text }));
          },
          onSteps: (ev) => {
            if (Array.isArray(ev.steps)) updateLocalTurn((cur) => ({ ...cur, steps: ev.steps }));
          },
          onToolStart: (ev) => {
            updateLocalTurn((cur) => ({
              ...cur,
              runningTool: {
                toolName: ev.toolName,
                target: ev.target ?? null,
                checklistStepIndex: ev.checklistStepIndex ?? null,
              },
            }));
          },
          onToolDone: (ev) => {
            updateLocalTurn((cur) => ({
              ...cur,
              runningTool: null,
              tools: [...cur.tools, ev],
            }));
          },
          onUserAttachments: (atts) => {
            if (activeThreadIdRef.current !== targetThreadId) return;
            setMessages((prev) =>
              prev.map((item) => {
                if (item.id !== optimisticId) return item;
                const mergedAtts = atts.map((serverAtt, idx) => ({
                  ...serverAtt,
                  previewUrl: item.attachments[idx]?.previewUrl ?? null,
                }));
                return {
                  ...item,
                  sendStatus: undefined,
                  sendError: null,
                  attachments: mergedAtts.length > 0 ? mergedAtts : item.attachments,
                };
              }),
            );
          },
          onAttachment: (att) => {
            updateLocalTurn((cur) => ({
              ...cur,
              attachments: dedupeChatAttachments([...cur.attachments, att]),
            }));
          },
          onFinal: async () => {
            if (targetThreadId && activeThreadIdRef.current === targetThreadId) {
              try {
                const res = await hubApi.listAssistantMessages(targetThreadId, undefined, 10);
                if (activeThreadIdRef.current === targetThreadId) {
                  scrollToBottomOnNextRenderRef.current = true;
                  setMessages((prev) => mergeMessagesById(prev, res.data, optimisticId));
                }
              } catch {
                setMessages((prev) =>
                  prev.map((item) =>
                    item.id === optimisticId ? { ...item, sendStatus: undefined } : item,
                  ),
                );
              }
            }
            void loadThreads();
            if (activeProjectIdRef.current) {
              void refreshActiveProjectGitStats(activeProjectIdRef.current);
            }
          },
          onError: (msg) => {
            if (manualStopThreadsRef.current.has(targetThreadId)) {
              if (activeThreadIdRef.current === targetThreadId) {
                setMessages((prev) =>
                  prev.map((item) =>
                    item.id === optimisticId ? { ...item, sendStatus: undefined, sendError: null } : item,
                  ),
                );
              }
              return;
            }
            void syncCheckpointOrMarkError(msg);
          },
        },
        controller.signal,
      );
    } catch (e) {
      if ((e as Error).name !== "AbortError") {
        if (manualStopThreadsRef.current.has(targetThreadId)) {
          if (activeThreadIdRef.current === targetThreadId) {
            setMessages((prev) =>
              prev.map((item) =>
                item.id === optimisticId ? { ...item, sendStatus: undefined, sendError: null } : item,
              ),
            );
          }
        } else {
          const errMsg = (e as Error).message;
          void syncCheckpointOrMarkError(errMsg);
        }
      } else if (manualStopThreadsRef.current.has(targetThreadId)) {
        if (activeThreadIdRef.current === targetThreadId) {
          setMessages((prev) =>
            prev.map((item) =>
              item.id === optimisticId ? { ...item, sendStatus: undefined, sendError: null } : item,
            ),
          );
        }
      } else {
        markOptimisticError(isVi ? "Đã hủy gửi." : "Send cancelled.");
      }
    } finally {
      drainingThreadsRef.current.delete(targetThreadId);
      abortByThreadRef.current.delete(targetThreadId);
      setLocalLiveByThread((prev) => {
        if (!prev[targetThreadId]) return prev;
        const next = { ...prev };
        delete next[targetThreadId];
        return next;
      });
    }
  };

  const dispatchQueuedDraft = (tid: string, draft: QueuedDraft) => {
    void handleSend(draft.text, {
      bypassQueue: true,
      imagesOverride: draft.images,
      skillsOverride: draft.skills,
      referencedFilesOverride: draft.referencedFiles,
      referencedThreadsOverride: draft.referencedThreads,
      quotesOverride: draft.quotes,
      targetThreadOverride: tid,
      modelOverride: draft.model,
      reasoningEffortOverride: draft.reasoningEffort,
      projectIdOverride: draft.projectId,
      agentIdOverride: draft.agentId,
    });
  };

  const handleSteerQueued = useCallback(
    async (itemId: string) => {
      if (!activeThreadId) return;
      const list = queuedByThreadRef.current[activeThreadId] ?? [];
      const found = list.find((x) => x.id === itemId);
      if (!found) return;
      setQueuedByThread((prev) => ({
        ...prev,
        [activeThreadId]: (prev[activeThreadId] ?? []).filter((x) => x.id !== itemId),
      }));
      steerNextRef.current[activeThreadId] = found;
      manualStopThreadsRef.current.delete(activeThreadId);
      if (localLiveByThreadRef.current[activeThreadId] || remoteLiveByThread[activeThreadId]) {
        await handleStop(activeThreadId, { isSteer: true });
      } else {
        const next = steerNextRef.current[activeThreadId];
        delete steerNextRef.current[activeThreadId];
        if (next) {
          drainingThreadsRef.current.add(activeThreadId);
          dispatchQueuedDraft(activeThreadId, next);
        }
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [activeThreadId, remoteLiveByThread, handleStop],
  );

  // Dọn timer xả queue khi unmount component (không hủy timer khi người dùng đổi thread).
  useEffect(() => {
    const timers = drainTimersRef.current;
    return () => {
      timers.forEach((timerId) => window.clearTimeout(timerId));
      timers.clear();
    };
  }, []);

  // Tự động xả hàng đợi toàn cục theo từng threadId (Steer ưu tiên trước, sau đó FIFO)
  // ngay cả khi người dùng đã chuyển sang cuộc trò chuyện khác.
  useEffect(() => {
    const candidateIds = new Set<string>();
    for (const tid of Object.keys(steerNextRef.current)) {
      if (steerNextRef.current[tid]) candidateIds.add(tid);
    }
    for (const [tid, list] of Object.entries(queuedByThreadRef.current)) {
      if (list && list.length > 0) candidateIds.add(tid);
    }

    for (const tid of candidateIds) {
      const isBusy = Boolean(localLiveByThread[tid] || remoteLiveByThread[tid]);
      if (isBusy || drainingThreadsRef.current.has(tid) || drainTimersRef.current.has(tid)) {
        continue;
      }

      const steered = steerNextRef.current[tid];
      if (steered) {
        delete steerNextRef.current[tid];
        drainingThreadsRef.current.add(tid);
        const timerId = window.setTimeout(() => {
          drainTimersRef.current.delete(tid);
          dispatchQueuedDraft(tid, steered);
        }, 120);
        drainTimersRef.current.set(tid, timerId);
        continue;
      }

      if (manualStopThreadsRef.current.has(tid)) continue;
      const list = queuedByThreadRef.current[tid] ?? [];
      if (list.length === 0) continue;
      const [head, ...rest] = list;
      setQueuedByThread((p) => ({ ...p, [tid]: rest }));
      drainingThreadsRef.current.add(tid);
      const timerId = window.setTimeout(() => {
        drainTimersRef.current.delete(tid);
        dispatchQueuedDraft(tid, head);
      }, 150);
      drainTimersRef.current.set(tid, timerId);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [localLiveByThread, remoteLiveByThread, queuedByThread, activeThreadId]);

  const handleKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (activeContextMention && slashSuggestions.length === 0) {
      if (contextFlatOptions.length > 0) {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          setContextMentionIndex((i) => (i + 1) % contextFlatOptions.length);
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          setContextMentionIndex(
            (i) => (i - 1 + contextFlatOptions.length) % contextFlatOptions.length,
          );
          return;
        }
        if (e.key === "Escape") {
          e.preventDefault();
          setContextMentionDismissed(true);
          return;
        }
        if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
          e.preventDefault();
          const item = contextFlatOptions[contextMentionIndex] ?? contextFlatOptions[0];
          if (item) handleSelectContextMention(item);
          return;
        }
      } else if (e.key === "Escape") {
        e.preventDefault();
        setContextMentionDismissed(true);
        return;
      }
    }

    if (activeSkillMention && slashSuggestions.length === 0) {
      if (skillSuggestions.length > 0) {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          setSkillMentionIndex((i) => (i + 1) % skillSuggestions.length);
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          setSkillMentionIndex(
            (i) => (i - 1 + skillSuggestions.length) % skillSuggestions.length,
          );
          return;
        }
        if (e.key === "Escape") {
          e.preventDefault();
          setSkillMentionDismissed(true);
          return;
        }
        if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
          e.preventDefault();
          const item = skillSuggestions[skillMentionIndex] ?? skillSuggestions[0];
          if (item) handleSelectSkillMention(item);
          return;
        }
      } else if (activeSkillMention.query === "" && e.key === "Escape") {
        e.preventDefault();
        setSkillMentionDismissed(true);
        return;
      }
    }

    if (slashSuggestions.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSlashIndex((i) => (i + 1) % slashSuggestions.length);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setSlashIndex((i) => (i - 1 + slashSuggestions.length) % slashSuggestions.length);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setSlashDismissed(true);
        return;
      }
      if (e.key === "Tab") {
        e.preventDefault();
        const item = slashSuggestions[slashIndex] ?? slashSuggestions[0];
        if (item) {
          setComposerText(`/${item.name}${item.needsArgs ? " " : ""}`);
          if (item.needsArgs) setSlashDismissed(true);
        }
        return;
      }
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        const item = slashSuggestions[slashIndex] ?? slashSuggestions[0];
        if (item) handleSelectSlashItem(item);
        return;
      }
    }

    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleSend();
    }
  };

  const handleReusePrompt = useCallback((text: string) => {
    setComposerText(text);
    setSlashDismissed(true);
    textareaRef.current?.focus();
  }, []);

  const lastAssistantMessageId = useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i -= 1) {
      if (messages[i].role !== "user") return messages[i].id;
    }
    return null;
  }, [messages]);

  const continuationLinks = useMemo(() => {
    const joinedSet = new Set<number>();
    const hasAfterSet = new Set<number>();
    const originIdByTurn = new Map<string, number>();
    for (const msg of messages) {
      if (msg.role === "user") continue;
      const meta = parseToolSummary(msg.toolSummary);
      if (meta.turnId && (meta.waitingAsyncJobs.length > 0 || msg.source !== "async_job")) {
        originIdByTurn.set(meta.turnId, msg.id);
      }
      if (msg.source === "async_job") {
        const originId =
          (meta.originMessageId && messages.some((x) => x.id === meta.originMessageId)
            ? meta.originMessageId
            : null) ??
          (meta.originTurnId ? originIdByTurn.get(meta.originTurnId) ?? null : null);
        if (originId !== null && originId !== msg.id) {
          joinedSet.add(msg.id);
          hasAfterSet.add(originId);
        }
      }
    }
    return { joinedSet, hasAfterSet };
  }, [messages]);

  const messagesRef = useRef<AssistantMessageItem[]>(messages);
  messagesRef.current = messages;

  const activeSource = (activeThread?.source || "").toLowerCase();
  const isTelegramThread =
    activeSource === "telegram" || (activeThreadId?.includes("tg:") ?? false);
  const isCronThread =
    activeSource === "cron" || (activeThreadId?.includes("cron:") ?? false);

  const handleRegenerate = useCallback(
    (assistantMsgId: number) => {
      if (isActiveThreadRunning) return;
      const list = messagesRef.current;
      const idx = list.findIndex((x) => x.id === assistantMsgId);
      if (idx <= 0) return;
      for (let i = idx - 1; i >= 0; i -= 1) {
        if (list[i].role === "user" && list[i].content.trim()) {
          void handleSend(list[i].content);
          return;
        }
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [isActiveThreadRunning],
  );

  const renderThreadRow = (th: AssistantThread) => {
    const isSelected = th.threadId === activeThreadId;
    const isEditing = editingThreadId === th.threadId;
    const hasTurnLive = Boolean(
      localLiveByThread[th.threadId] || remoteLiveByThread[th.threadId],
    );
    const threadBgJobs = runningAsyncJobsByThread[th.threadId] ?? [];
    const hasThreadBgJobs = threadBgJobs.length > 0;
    const isThreadRunning = hasTurnLive || hasThreadBgJobs;
    const isUnread =
      !isSelected &&
      !isThreadRunning &&
      Boolean(unreadThreadIds?.includes(th.threadId));
    const bgTooltip = hasThreadBgJobs
      ? `${t("assistant.chat.bgTaskRunning")}: ${threadBgJobs.map((j) => j.cmd).join(" · ")}`
      : isVi
        ? "Đang xử lý..."
        : "Running...";
    return (
      <div
        key={th.threadId}
        onPointerDown={(e) => {
          if (isEditing || e.button !== 0) return;
          const targetEl = e.target as HTMLElement | null;
          if (targetEl?.closest("button, input, a")) return;
          const startX = e.clientX;
          const startY = e.clientY;
          const payload = {
            threadId: th.threadId,
            title: th.title,
            messageCount: th.messageCount,
          };
          let startedDrag = false;
          const prevUserSelect = document.body.style.userSelect;
          const cleanup = () => {
            window.removeEventListener("pointermove", onMove);
            window.removeEventListener("pointerup", onUp);
            window.removeEventListener("pointercancel", onCancel);
            document.body.style.userSelect = prevUserSelect;
            draggingThreadRef.current = null;
            setPointerDraggedThread(null);
            setIsThreadDropOver(false);
          };
          const isOverChatMain = (cx: number, cy: number) => {
            const rect = chatMainRef.current?.getBoundingClientRect();
            if (!rect) return false;
            return cx >= rect.left && cx <= rect.right && cy >= rect.top && cy <= rect.bottom;
          };
          const onMove = (ev: PointerEvent) => {
            const dist = Math.hypot(ev.clientX - startX, ev.clientY - startY);
            if (!startedDrag && dist > 6) {
              startedDrag = true;
              draggingThreadRef.current = payload;
              document.body.style.userSelect = "none";
            }
            if (!startedDrag) return;
            setPointerDraggedThread({ ...payload, x: ev.clientX, y: ev.clientY });
            setIsThreadDropOver(isOverChatMain(ev.clientX, ev.clientY));
          };
          const onUp = (ev: PointerEvent) => {
            const overMain = startedDrag && isOverChatMain(ev.clientX, ev.clientY);
            cleanup();
            if (startedDrag) {
              suppressNextThreadClickRef.current = true;
              window.setTimeout(() => {
                suppressNextThreadClickRef.current = false;
              }, 150);
              if (overMain) {
                attachReferencedThread(payload);
                window.setTimeout(() => textareaRef.current?.focus(), 20);
              }
            }
          };
          const onCancel = () => {
            cleanup();
          };
          window.addEventListener("pointermove", onMove);
          window.addEventListener("pointerup", onUp);
          window.addEventListener("pointercancel", onCancel);
        }}
        className={`chat-thread-item ${isSelected ? "active" : ""} ${
          isUnread ? "is-unread" : ""
        } ${
          pointerDraggedThread?.threadId === th.threadId ? "is-pointer-dragging" : ""
        } ${
          isThreadRunning ? "is-running" : ""
        } ${
          contextMenu?.threadId === th.threadId ? "is-context-open" : ""
        }`}
        onContextMenu={(e) => {
          if (isEditing) return;
          e.preventDefault();
          e.stopPropagation();
          setContextMenu({ threadId: th.threadId, x: e.clientX, y: e.clientY });
        }}
        onClick={() => {
          if (suppressNextThreadClickRef.current) {
            suppressNextThreadClickRef.current = false;
            return;
          }
          if (!isEditing) {
            setActiveThreadId(th.threadId);
            setSidePaneFullView(false);
            setSelectedProjectId(th.projectId ?? null);
          }
        }}
      >
        <div className="chat-thread-top">
          {isThreadRunning && (
            <span
              className="chat-thread-live-indicator"
              title={bgTooltip}
              aria-hidden="true"
            >
              {hasTurnLive ? (
                <DotsGridSpinner className="chat-thread-live-spinner" />
              ) : (
                <Loader2 size={12} className="chat-spin chat-thread-bg-spinner" />
              )}
            </span>
          )}
          {th.pinned && <Pin size={11} className="chat-pin-mark" />}
          {isEditing ? (
            <div className="row" style={{ flex: 1, gap: 4, flexWrap: "nowrap" }}>
              <input
                className="input"
                style={{ height: 24, padding: "0 6px", fontSize: 12, flex: 1, minWidth: 0 }}
                value={editingTitle}
                autoFocus
                onChange={(e) => setEditingTitle(e.target.value)}
                onKeyDown={async (e) => {
                  if (e.key === "Enter") {
                    await hubApi
                      .updateAssistantThread(th.threadId, { title: editingTitle })
                      .catch(() => undefined);
                    setEditingThreadId(null);
                    await loadThreads();
                  } else if (e.key === "Escape") {
                    setEditingThreadId(null);
                  }
                }}
              />
              <button
                type="button"
                className="chat-icon-btn"
                onClick={async (e) => {
                  e.stopPropagation();
                  await hubApi
                    .updateAssistantThread(th.threadId, { title: editingTitle })
                    .catch(() => undefined);
                  setEditingThreadId(null);
                  await loadThreads();
                }}
              >
                <Check size={12} />
              </button>
            </div>
          ) : (
            <span
              className="chat-thread-title"
              title={`${sourceLabel(th.source)} · ${th.title}`}
            >
              {th.title}
            </span>
          )}
          {!isEditing && isUnread && (
            <span
              className="chat-thread-unread-dot"
              title={t("settings.notifications.unread")}
              aria-hidden="true"
            />
          )}
          {!isEditing && (
            <span className="chat-thread-time">{formatRelativeTime(th.updatedAtMs, isVi)}</span>
          )}
        </div>
      </div>
    );
  };

  return (
    <div
      ref={chatLayoutRef}
      className={`chat-layout ${fullBleed ? "full-bleed" : ""} ${
        threadListOpen ? "" : "threads-collapsed"
      } ${sidePaneOpen ? "with-side-pane" : ""} ${
        sidePaneOpen && sidePaneFullView ? "side-pane-full" : ""
      } ${isDragging ? "dragging" : ""}`}
      onDragOver={(e) => {
        e.preventDefault();
        if (isInternalThreadDrag(e.dataTransfer)) {
          setIsThreadDropOver(true);
          setIsDragging(false);
        } else {
          setIsDragging(true);
        }
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node)) {
          setIsDragging(false);
          setIsThreadDropOver(false);
        }
      }}
      onDrop={handleDrop}
    >
      {/* Cột trái: Danh sách luồng hội thoại hợp nhất */}
      <aside className="chat-sidebar" aria-hidden={!threadListOpen}>
        <div className="chat-sidebar-top">
          <div className="chat-search-wrap">
            <Search size={13} className="chat-search-icon" />
            <input
              ref={searchInputRef}
              className="input chat-search-input"
              placeholder={t("assistant.chat.searchPlaceholder")}
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
            />
            {searchInput && (
              <button
                type="button"
                className="chat-icon-btn"
                onClick={() => setSearchInput("")}
                aria-label="Clear"
              >
                <X size={12} />
              </button>
            )}
          </div>
          <div ref={channelPopoverRef} className="picker-anchor channel-anchor">
            <button
              type="button"
              className={`chat-channel-filter-btn ${sourceFilter !== "all" ? "active" : ""}`}
              title={
                isVi
                  ? "Lọc theo kênh nguồn (Desktop / Telegram / Cron)"
                  : "Filter by source channel (Desktop / Telegram / Cron)"
              }
              aria-label={isVi ? "Lọc theo kênh nguồn" : "Filter by channel"}
              onClick={() =>
                setActivePopover((prev) => (prev === "channel" ? null : "channel"))
              }
            >
              <SlidersHorizontal size={13} />
              {sourceFilter !== "all" && (
                <span className="chat-channel-filter-code">{sourceLabel(sourceFilter)}</span>
              )}
            </button>
            {activePopover === "channel" && (
              <div
                className="picker-popover channel-filter-menu"
                role="menu"
                onContextMenu={(e) => e.preventDefault()}
              >
                <div className="picker-group-label" style={{ padding: "2px 8px 4px" }}>
                  {isVi ? "Lọc theo kênh nguồn" : "Filter by channel"}
                </div>
                {(
                  [
                    ["all", t("assistant.chat.filterAll")],
                    ["desktop", "Desktop"],
                    ["telegram", "Telegram"],
                    ["cron", "Cron"],
                  ] as Array<[SourceFilter, string]>
                ).map(([id, label]) => (
                  <button
                    key={id}
                    type="button"
                    role="menuitem"
                    className={`picker-item ${sourceFilter === id ? "active" : ""}`}
                    onClick={() => {
                      setSourceFilter(id);
                      setActivePopover(null);
                    }}
                  >
                    <span className="picker-item-title" style={{ flex: 1 }}>
                      {label}
                    </span>
                    {sourceFilter === id && <Check size={13} className="picker-check" />}
                  </button>
                ))}
              </div>
            )}
          </div>
          <button
            type="button"
            className="chat-new-icon-btn"
            title={t("assistant.chat.newThread")}
            aria-label={t("assistant.chat.newThread")}
            onClick={() => startDraftChat(null)}
          >
            <Plus size={16} />
          </button>
        </div>

        <div className="chat-filter-pills agent-strip">
          <button
            type="button"
            className={`chat-pill ${agentFilter === "all" ? "active" : ""}`}
            onClick={() => setAgentFilter("all")}
          >
            {t("assistant.chat.filterAll")}
          </button>
          {agents.map((ag) => (
            <button
              key={ag.id}
              type="button"
              className={`chat-pill ${agentFilter === ag.id ? "active" : ""}`}
              title={`${ag.name} (${ag.handle})`}
              onClick={() => {
                setAgentFilter(ag.id);
                if (!activeThreadId && messages.length === 0) {
                  setSelectedAgentId(ag.id);
                }
              }}
            >
              <AgentIcon icon={ag.icon} size={12} /> <span>{ag.name}</span>
            </button>
          ))}
        </div>

        <div className="chat-thread-list">
          {/* Nhóm Ghim */}
          {pinnedThreads.length > 0 && (
            <div className="chat-section-block">
              <div className="chat-section-head">
                <span>{t("ws.pinnedSection")}</span>
              </div>
              {pinnedThreads.map((th) => renderThreadRow(th))}
            </div>
          )}

          {/* Nhóm Projects (giống Codex Desktop) */}
          {!debouncedQuery && (
            <div className="chat-section-block">
              <div className="chat-section-head">
                <span>{t("ws.projectsSection")}</span>
                <div className="chat-section-head-actions">
                  {projects.length > 0 && (() => {
                    const allCollapsed = projects.every((p) => expandedProjects[p.id] === false);
                    return (
                      <button
                        type="button"
                        className="chat-icon-btn"
                        title={allCollapsed ? (isVi ? "Mở rộng tất cả project" : "Expand all projects") : (isVi ? "Thu gọn tất cả project" : "Collapse all projects")}
                        aria-label={allCollapsed ? (isVi ? "Mở rộng tất cả project" : "Expand all projects") : (isVi ? "Thu gọn tất cả project" : "Collapse all projects")}
                        onClick={() => {
                          const nextExpanded = allCollapsed;
                          setExpandedProjects(
                            Object.fromEntries(projects.map((p) => [p.id, nextExpanded])),
                          );
                          if (!nextExpanded) {
                            setShowAllProjThreads({});
                          }
                        }}
                      >
                        {allCollapsed ? <ChevronsUpDown size={13} /> : <ChevronsDownUp size={13} />}
                      </button>
                    );
                  })()}
                  <button
                    type="button"
                    className="chat-icon-btn"
                    title={t("ws.addProject")}
                    aria-label={t("ws.addProject")}
                    onClick={() => setAddProjectModalOpen(true)}
                  >
                    <FolderPlus size={13} />
                  </button>
                </div>
              </div>
              {projects.map((p) => {
                const isExpanded = expandedProjects[p.id] !== false;
                const pThreads = projectThreadsMap[p.id] ?? [];
                const showAll = showAllProjThreads[p.id] === true;
                const visibleThreads = showAll ? pThreads : pThreads.slice(0, 5);
                const isActiveProj = activeProject?.id === p.id;
                const hasActiveChildThread = Boolean(
                  activeThread && activeThread.projectId === p.id,
                );
                const isProjectSelectedAlone =
                  isActiveProj && (!hasActiveChildThread || !isExpanded);
                const isEditingProj = editingProjectId === p.id;
                return (
                  <div
                    key={p.id}
                    className={`chat-project-group ${
                      hasActiveChildThread && isExpanded ? "has-active-child" : ""
                    }`}
                  >
                    <div
                      className={`chat-project-row ${
                        isProjectSelectedAlone
                          ? "active"
                          : hasActiveChildThread && isExpanded
                            ? "has-active-child"
                            : ""
                      } ${isEditingProj ? "is-confirming" : ""} ${
                        projectContextMenu?.projectId === p.id ? "is-context-open" : ""
                      }`}
                      onClick={() => {
                        if (isEditingProj) return;
                        setSelectedProjectId(p.id);
                        setExpandedProjects((prev) => ({ ...prev, [p.id]: !isExpanded }));
                        if (isExpanded) {
                          setShowAllProjThreads((prev) =>
                            prev[p.id] ? { ...prev, [p.id]: false } : prev,
                          );
                        }
                      }}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                        setContextMenu(null);
                        setProjectContextMenu({ projectId: p.id, x: e.clientX, y: e.clientY });
                      }}
                    >
                      <div className="chat-project-row-left">
                        {isExpanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                        {isExpanded ? (
                          <FolderOpen size={13} className="chat-project-folder-icon" />
                        ) : (
                          <Folder size={13} className="chat-project-folder-icon" />
                        )}
                        {isEditingProj ? (
                          <div
                            className="row"
                            style={{ flex: 1, gap: 4, flexWrap: "nowrap", minWidth: 0 }}
                            onClick={(e) => e.stopPropagation()}
                          >
                            <input
                              className="input"
                              style={{ height: 22, padding: "0 6px", fontSize: 12, flex: 1, minWidth: 0 }}
                              value={editingProjectName}
                              maxLength={80}
                              autoFocus
                              disabled={savingProjectRename}
                              onChange={(e) => setEditingProjectName(e.target.value)}
                              onKeyDown={(e) => {
                                if (e.key === "Enter") {
                                  e.preventDefault();
                                  void commitProjectRename(p.id, p.name);
                                } else if (e.key === "Escape") {
                                  e.preventDefault();
                                  setEditingProjectId(null);
                                }
                              }}
                            />
                            <button
                              type="button"
                              className="chat-icon-btn"
                              title={t("ws.renameProject")}
                              disabled={savingProjectRename}
                              onClick={() => void commitProjectRename(p.id, p.name)}
                            >
                              <Check size={12} />
                            </button>
                            <button
                              type="button"
                              className="chat-icon-btn"
                              title={isVi ? "Hủy" : "Cancel"}
                              disabled={savingProjectRename}
                              onClick={() => setEditingProjectId(null)}
                            >
                              <X size={12} />
                            </button>
                          </div>
                        ) : (
                          <span className="chat-project-name" title={p.rootPath}>
                            {p.name}
                          </span>
                        )}
                        {!isExpanded &&
                          !isEditingProj &&
                          pThreads.some((th) =>
                            Boolean(
                              localLiveByThread[th.threadId] ||
                                remoteLiveByThread[th.threadId] ||
                                (runningAsyncJobsByThread[th.threadId]?.length ?? 0) > 0,
                            ),
                          ) && (
                            <span
                              className="chat-thread-live-indicator"
                              title={isVi ? "Có hội thoại / tác vụ nền đang chạy" : "Has running chat or background task"}
                              aria-hidden="true"
                            >
                              <DotsGridSpinner className="chat-thread-live-spinner" />
                            </span>
                          )}
                        {!isEditingProj && p.defaultAgentId && (() => {
                          const defAg = agents.find((a) => a.id === p.defaultAgentId);
                          return defAg ? (
                            <span
                              className="chat-project-agent-tag"
                              title={`${isVi ? "Chuyên gia mặc định" : "Default specialist"}: ${defAg.name}`}
                            >
                              <AgentIcon icon={defAg.icon} size={11.5} />
                            </span>
                          ) : null;
                        })()}
                        {!isEditingProj && p.dirtyCount > 0 && (
                          <span
                            className="chat-project-dirty"
                            title={
                              isVi
                                ? `${p.dirtyCount} tệp thay đổi Git chưa commit`
                                : `${p.dirtyCount} uncommitted Git changes`
                            }
                          >
                            {p.dirtyCount}
                          </span>
                        )}
                      </div>
                      {!isEditingProj && (
                        <div
                          className="chat-project-row-actions"
                          onClick={(e) => e.stopPropagation()}
                        >
                          <button
                            type="button"
                            className="chat-icon-btn chat-project-action-btn"
                            title={isVi ? "Mở đoạn chat mới trong project" : "New chat in project"}
                            aria-label={isVi ? "Mở đoạn chat mới trong project" : "New chat in project"}
                            onClick={(e) => {
                              e.stopPropagation();
                              setExpandedProjects((prev) => ({ ...prev, [p.id]: true }));
                              startDraftChat(p.id);
                            }}
                          >
                            <Plus size={13} />
                          </button>
                          <button
                            type="button"
                            className="chat-icon-btn chat-project-action-btn"
                            title={isVi ? "Tùy chọn project" : "Project options"}
                            aria-label={isVi ? "Tùy chọn project" : "Project options"}
                            onClick={(e) => {
                              e.stopPropagation();
                              const rect = e.currentTarget.getBoundingClientRect();
                              setContextMenu(null);
                              setProjectContextMenu({
                                projectId: p.id,
                                x: rect.left,
                                y: rect.bottom + 4,
                              });
                            }}
                          >
                            <MoreHorizontal size={13} />
                          </button>
                        </div>
                      )}
                    </div>
                    {isExpanded && pThreads.length > 0 && (
                      <div className="chat-project-threads">
                        {visibleThreads.map((th) => renderThreadRow(th))}
                        {pThreads.length > 5 &&
                          (!showAll ? (
                            <button
                              key="show-more"
                              type="button"
                              className="chat-show-more-btn"
                              onClick={() =>
                                setShowAllProjThreads((prev) => ({ ...prev, [p.id]: true }))
                              }
                            >
                              {t("ws.showMore").replace("{n}", String(pThreads.length - 5))}
                            </button>
                          ) : (
                            <button
                              key="show-less"
                              type="button"
                              className="chat-show-more-btn"
                              onClick={() =>
                                setShowAllProjThreads((prev) => ({ ...prev, [p.id]: false }))
                              }
                            >
                              {t("ws.showLess")}
                            </button>
                          ))}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {/* Nhóm Chung / Telegram / Cron */}
          <div className="chat-section-block">
            {!debouncedQuery && (
              <div className="chat-section-head">
                <span>{t("ws.generalSection")}</span>
              </div>
            )}
            {generalThreads.length === 0 ? (
              threads.length === 0 ? (
                <div className="chat-empty-hint">{t("assistant.chat.noThreads")}</div>
              ) : null
            ) : (
              generalThreads.map((th) => renderThreadRow(th))
            )}
          </div>
        </div>
      </aside>

      {/* Cột phải: Khung hội thoại */}
      <section ref={chatMainRef} className="chat-main">
        {/* Header tối giản */}
        <header className="chat-header">
          <div className="chat-header-title">
            <button
              type="button"
              className="chat-icon-btn chat-threads-toggle-btn"
              title={t("assistant.chat.toggleThreads")}
              aria-label={t("assistant.chat.toggleThreads")}
              onClick={toggleThreadList}
            >
              {threadListOpen ? <PanelLeftClose size={15} /> : <PanelLeftOpen size={15} />}
            </button>
            {activeThread && (
              <span className={sourceBadgeClass(activeThread.source)}>
                {sourceLabel(activeThread.source)}
              </span>
            )}
            {activeProject && (
              <span className="chat-project-chip" title={activeProject.rootPath}>
                <Folder size={11} />
                <span>{activeProject.name}</span>
              </span>
            )}
            <strong title={activeThread?.title || t("assistant.chat.newThread")}>
              {activeThread?.title || t("assistant.chat.newThread")}
            </strong>
            {activeThread && (
              <span className="mono chat-muted chat-header-count" style={{ fontSize: 11 }}>
                {messages.length}/{Math.max(activeThread.messageCount, messages.length)}
              </span>
            )}
          </div>

          <div className="chat-header-right">
            {otherThreadAsyncJobs.length > 0 && (
              <button
                type="button"
                className="chat-header-bg-pill"
                title={t("assistant.chat.bgTaskCount").replace(
                  "{n}",
                  String(otherThreadAsyncJobs.length),
                )}
                onClick={() => {
                  const target = otherThreadAsyncJobs[0];
                  setActiveThreadId(target.threadId);
                  setSidePaneFullView(false);
                  const found = threads.find((th) => th.threadId === target.threadId);
                  setSelectedProjectId(found?.projectId ?? null);
                }}
              >
                <Loader2 size={12} className="chat-spin" />
                <span>
                  {isVi
                    ? `${otherThreadAsyncJobs.length} tác vụ nền`
                    : `${otherThreadAsyncJobs.length} bg task`}
                </span>
              </button>
            )}
            {activeThread && messages.length > 0 && (
              <button
                type="button"
                className="chat-icon-btn"
                title={
                  isVi
                    ? "Fork cuộc trò chuyện ra chat mới (/fork)"
                    : "Fork conversation to new chat (/fork)"
                }
                aria-label={isVi ? "Fork cuộc trò chuyện" : "Fork conversation"}
                onClick={() => void handleForkThread(activeThread.threadId)}
              >
                <GitFork size={14} />
              </button>
            )}
            {!sidePaneOpen && (
              <button
                type="button"
                className="chat-icon-btn chat-pane-toggle-btn"
                title={
                  gitStats.dirtyCount > 0
                    ? `${t("ws.showTab")} (${gitStats.dirtyCount}) (⌘\\)`
                    : `${t("ws.showTab")} (⌘\\)`
                }
                aria-label={t("ws.showTab")}
                onClick={toggleSidePane}
              >
                <PanelRightOpen size={15} />
                {gitStats.dirtyCount > 0 && <span className="chat-pane-dirty-dot" />}
              </button>
            )}
          </div>
        </header>

        {/* Banner ngữ cảnh Telegram / Cron */}
        {activeThreadId && isTelegramThread && (
          <div className="chat-context-banner tg">{t("assistant.chat.telegramBanner")}</div>
        )}
        {activeThreadId && isCronThread && (
          <div className="chat-context-banner cron">{t("assistant.chat.cronBanner")}</div>
        )}

        {/* Vùng tin nhắn + Lazy Load */}
        <div className="chat-messages-stage">
          {!sidePaneOpen && (
            <ChatMessageNavigator
              turns={chatTurnAnchors}
              activeTurnId={activeTurnId}
              bookmarkedIds={activeBookmarks}
              isVi={isVi}
              onJumpTo={jumpToMessage}
              onToggleBookmark={toggleBookmark}
            />
          )}
          <div
            ref={messagesContainerRef}
            className="chat-messages"
            onScroll={handleMessagesScroll}
            onWheel={(e) => {
              if (e.deltaY < 0 && initialScrollLockRef.current) {
                releaseInitialScrollLock();
              }
            }}
            onTouchStart={() => {
              if (initialScrollLockRef.current) {
                releaseInitialScrollLock();
              }
            }}
            onPointerDown={(e) => {
              if (initialScrollLockRef.current) {
                const el = messagesContainerRef.current;
                if (el && e.clientX >= el.getBoundingClientRect().right - 20) {
                  releaseInitialScrollLock();
                }
              }
            }}
          >
            <div ref={messagesContentRef} className="chat-messages-inner">
            {activeThreadId && hasMoreHistory && (
              <div className="chat-history-bar">
                <button
                  type="button"
                  className="btn chat-load-older-btn"
                  disabled={loadingOlder}
                  onClick={() => void loadOlderMessages()}
                >
                  {loadingOlder ? <Loader2 size={13} className="chat-spin" /> : null}
                  <span>
                    {loadingOlder
                      ? t("assistant.chat.loadingOlder")
                      : t("assistant.chat.loadOlder").replace("{n}", String(PAGE_SIZE))}
                  </span>
                </button>
              </div>
            )}
            {activeThreadId && !hasMoreHistory && messages.length >= PAGE_SIZE && (
              <div className="chat-history-start">{t("assistant.chat.historyStart")}</div>
            )}

            {loadingMessages ? (
              <div className="chat-empty-hint">{t("common.loading")}</div>
            ) : messages.length === 0 && localCards.length === 0 ? (
              <div className="chat-welcome">
                <div className="chat-welcome-badge" aria-hidden="true">
                  <Sparkles size={20} />
                </div>
                <div className="chat-welcome-title">{t("assistant.chat.welcomeTitle")}</div>
                <p className="chat-welcome-desc">{t("assistant.chat.welcomeDesc")}</p>
              </div>
            ) : (
              messages.map((m, idx) => {
                const prevMsg = idx > 0 ? messages[idx - 1] : null;
                const retryPromptText =
                  m.role === "assistant" && prevMsg?.role === "user" && prevMsg.content.trim()
                    ? prevMsg.content
                    : null;
                return (
                <MessageRow
                  key={m.id}
                  m={m}
                  isLastAssistant={m.id === lastAssistantMessageId}
                  isHighlighted={m.id === highlightedMsgId}
                  retryPromptText={retryPromptText}
                  sending={isActiveThreadRunning}
                  showTokenSpeed={showTokenSpeed}
                  projectGitStats={activeProject ? gitStats : null}
                  projectGitFiles={activeProject ? projectGitFiles : []}
                  mentionSkillMap={mentionSkillMap}
                  mentionMcpMap={mentionMcpMap}
                  threadAsyncJobsMap={threadAsyncJobsMap}
                  bgElapsedNow={bgElapsedNow}
                  cancelingJobIds={cancelingJobIds}
                  isJoinedContinuation={continuationLinks.joinedSet.has(m.id)}
                  hasJoinedContinuationAfter={continuationLinks.hasAfterSet.has(m.id)}
                  onCancelBgJob={(jobId) => void handleCancelBgJob(jobId)}
                  onSendQuickPrompt={(text, tid) => {
                    void handleSend(text, { targetThreadOverride: tid });
                  }}
                  onPreview={handlePreview}
                  onImageContextMenu={handleImageContextMenu}
                  onRegenerate={handleRegenerate}
                  onReusePrompt={handleReusePrompt}
                  onRetrySend={(failedMsg) => {
                    const payload = failedMsg.retryPayload;
                    if (!payload) return;
                    setMessages((prev) => prev.filter((item) => item.id !== failedMsg.id));
                    void handleSend(payload.message, {
                      imagesOverride: payload.images,
                      skillsOverride: payload.skillNames,
                      referencedFilesOverride: payload.referencedFiles,
                      referencedThreadsOverride: payload.referencedThreads,
                      quotesOverride: payload.quotes,
                      targetThreadOverride: failedMsg.threadId,
                      isRetry: true,
                    });
                  }}
                  onDismissFailed={(msgId) => {
                    setMessages((prev) => prev.filter((item) => item.id !== msgId));
                  }}
                  onOpenFileLink={handleOpenFileLink}
                  onOpenThreadRef={(tid) => {
                    const found = threads.find((th) => th.threadId === tid);
                    setActiveThreadId(tid);
                    setSidePaneFullView(false);
                    if (found) setSelectedProjectId(found.projectId ?? null);
                  }}
                  onResumeCheckpoint={(tid) => {
                    void handleSend(isVi ? "Tiếp tục làm tiếp" : "Continue from checkpoint", {
                      targetThreadOverride: tid,
                    });
                  }}
                  onForkFromMessage={(msgId) => {
                    if (!activeThreadId) return;
                    void handleForkThread(activeThreadId, { upToMessageId: msgId });
                  }}
                  onViewChanges={handleViewChanges}
                  onJumpToMessage={jumpToMessage}
                  ttsActiveState={ttsPlayingMsgId === m.id ? ttsPlayState : "idle"}
                  ttsSpeed={ttsSpeed}
                  onToggleSpeak={handleToggleSpeakMessage}
                  onPauseResumeTts={handlePauseResumeTts}
                  onCycleTtsSpeed={handleCycleTtsSpeed}
                />
                );
              })
            )}

            {/* Các thẻ hệ thống cục bộ tạm thời (0 lượt Web AI, không lưu DB) */}
            {localCards.map((card) => (
              <div key={card.id} className="chat-local-card">
                <div className="between" style={{ gap: 8 }}>
                  <strong style={{ fontSize: 13 }}>{card.title}</strong>
                  <button
                    type="button"
                    className="chat-icon-btn"
                    title={t("assistant.chat.localCardClose")}
                    onClick={() => setLocalCards((prev) => prev.filter((c) => c.id !== card.id))}
                  >
                    <X size={13} />
                  </button>
                </div>
                {card.body && <div className="chat-local-body">{card.body}</div>}
                {card.rows && card.rows.length > 0 && (
                  <div className="chat-local-rows">
                    {card.rows.map((r, idx) => (
                      <div key={`${r.label}-${idx}`} className="chat-local-row">
                        <span className="mono chat-local-label">{r.label}</span>
                        <span className={`badge ${r.badge ?? "neutral"}`}>{r.value}</span>
                      </div>
                    ))}
                  </div>
                )}
                {card.actions && card.actions.length > 0 && (
                  <div className="chat-menu-grid">
                    {card.actions.map((act) => (
                      <button
                        key={act.label}
                        type="button"
                        className={`btn ${act.primary ? "primary" : ""}`}
                        style={{ height: 28, fontSize: 12 }}
                        onClick={() => {
                          if (act.cmd) void executeSlashCommand(act.cmd);
                          else act.onClick?.();
                        }}
                      >
                        {act.label}
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ))}

            {/* Khối tiến độ live của đúng hội thoại đang mở (Desktop hoặc Telegram/Cron) */}
            {activeLiveTurn && (
              <div className="chat-msg-row assistant">
                <div className="chat-live-progress-wrap">
                  <LiveStepsCard
                    live
                    isVi={isVi}
                    steps={activeLiveTurn.steps}
                    tools={activeLiveTurn.tools}
                    runningTool={activeLiveTurn.runningTool}
                    onOpenFileLink={handleOpenFileLink}
                    focusText={
                      activeLiveTurn.focus ||
                      (activeLiveTurn.runningTool
                        ? t("assistant.chat.runningTool").replace(
                            "{tool}",
                            activeLiveTurn.runningTool.toolName,
                          )
                        : activeLiveTurn.phase ||
                          (activeLiveTurn.source === "telegram"
                            ? isVi
                              ? "Telegram · Đang xử lý..."
                              : "Telegram · Working..."
                            : activeLiveTurn.source === "async_job"
                              ? t("assistant.chat.workingAsyncJob")
                              : activeLiveTurn.source === "cron"
                                ? t("assistant.chat.workingCron")
                                : isVi
                                  ? "Đang xử lý..."
                                  : "Working..."))
                    }
                    elapsedSec={liveElapsedSec}
                  />
                  {activeLiveTurn.steps.length === 0 &&
                    (activeLiveTurn.tools.length > 0 || activeLiveTurn.runningTool) && (
                      <ToolActivityCard
                        tools={activeLiveTurn.tools}
                        runningTool={activeLiveTurn.runningTool}
                        defaultOpen
                        isVi={isVi}
                        onOpenFileLink={handleOpenFileLink}
                      />
                    )}
                  {activeLiveTurn.attachments.length > 0 && (() => {
                    const uniqueLiveAtts = dedupeChatAttachments(activeLiveTurn.attachments);
                    return (
                      <div className="chat-att-grid">
                        {uniqueLiveAtts.map((att, idx) => (
                          <MediaAttachment
                            key={`live-${att.relativePath}-${idx}`}
                            att={att}
                            onPreview={handlePreview}
                            onImageContextMenu={handleImageContextMenu}
                          />
                        ))}
                      </div>
                    );
                  })()}
                </div>
              </div>
            )}
            </div>
          </div>

          {showScrollBottom && (
            <button
              type="button"
              className="btn chat-scroll-bottom-btn"
              onClick={() => scrollToBottom(true)}
            >
              <ArrowDown size={13} /> {t("assistant.chat.scrollBottom")}
            </button>
          )}
        </div>

        {/* Thanh tác vụ nền đang chạy tường minh kèm icon xoay xoay */}
        {activeThreadAsyncJobs.length > 0 && (
          <div className="chat-bg-jobs-panel" role="status" aria-live="polite">
            {activeThreadAsyncJobs.length > 1 && (
              <div className="chat-bg-job-row">
                <Loader2 size={13} className="chat-spin chat-bg-job-spinner" />
                <span className="chat-bg-job-label">
                  {t("assistant.chat.bgFooterWaiting").replace(
                    "{n}",
                    String(activeThreadAsyncJobs.length),
                  )}
                </span>
              </div>
            )}
            {activeThreadAsyncJobs.map((job) => {
              const canceling = Boolean(cancelingJobIds[job.id]);
              const purposeText = job.purpose?.trim() || "";
              const fullJobTooltip = `${purposeText ? `${purposeText}\n` : ""}${job.cmd}\nID: ${job.id}${job.pid ? ` · PID: ${job.pid}` : ""}\nCWD: ${job.workdir}`;
              return (
                <div key={job.id} className="chat-bg-job-row">
                  {activeThreadAsyncJobs.length === 1 && (
                    <Loader2 size={13} className="chat-spin chat-bg-job-spinner" />
                  )}
                  <span className="chat-bg-job-label">{t("assistant.chat.bgTaskRunning")}</span>
                  {purposeText ? (
                    <span className="chat-bg-job-purpose is-expanded" title={fullJobTooltip}>
                      {purposeText}
                    </span>
                  ) : (
                    <code className="chat-bg-job-cmd mono" title={fullJobTooltip}>
                      {job.cmd}
                    </code>
                  )}
                  <span className="chat-bg-job-id mono">{job.id}</span>
                  <span className="chat-bg-job-elapsed mono">
                    {formatBgElapsed(job.startedAtMs, bgElapsedNow)}
                  </span>
                  <button
                    type="button"
                    className="chat-bg-job-stop"
                    disabled={canceling}
                    title={t("assistant.chat.bgTaskCancel")}
                    onClick={() => void handleCancelBgJob(job.id)}
                  >
                    <Square size={10} />
                    <span>{t("assistant.chat.stop")}</span>
                  </button>
                </div>
              );
            })}
          </div>
        )}

        {/* Khung nhập liệu kiểu Chatbot 2 tầng */}
        {(() => {
          const showSlashPalette = !activePopover && slashSuggestions.length > 0;
          const showContextPalette =
            !activePopover && Boolean(activeContextMention) && slashSuggestions.length === 0;
          const showSkillPalette =
            !activePopover &&
            Boolean(activeSkillMention) &&
            !activeContextMention &&
            slashSuggestions.length === 0;
          const hasOpenComposerPalette =
            showSlashPalette || showContextPalette || showSkillPalette;
          return (
        <footer className="chat-composer-wrap">
          {showSlashPalette && (
            <ChatCommandPalette
              commands={slashSuggestions}
              activeIndex={slashIndex}
              isVi={isVi}
              onHover={setSlashIndex}
              onSelect={handleSelectSlashItem}
            />
          )}
          {showContextPalette && activeContextMention && (
            <ContextMentionPalette
              tab={contextMentionTab}
              onTabChange={setContextMentionTab}
              hasActiveProject={Boolean(activeProject)}
              loadingFiles={loadingContextFiles}
              files={contextFileSuggestions}
              threads={contextThreadSuggestions}
              projectsById={projectsById}
              activeIndex={contextMentionIndex}
              query={activeContextMention.query}
              isVi={isVi}
              onHover={setContextMentionIndex}
              onSelect={handleSelectContextMention}
            />
          )}
          {showSkillPalette && activeSkillMention && (
            <SkillMentionPalette
              entries={skillSuggestions}
              activeIndex={skillMentionIndex}
              query={activeSkillMention.query}
              isVi={isVi}
              onHover={setSkillMentionIndex}
              onSelect={handleSelectSkillMention}
            />
          )}

          <div className="chat-composer-stack">
            {activeThreadId && activeQueueItems.length > 0 && (
              <ChatQueueBar
                items={activeQueueItems.map((q) => ({
                  id: q.id,
                  text: q.text,
                  imageCount: q.images.length,
                  quoteCount: q.quotes?.length ?? 0,
                  createdAtMs: q.createdAtMs,
                }))}
                isVi={isVi}
                onSteer={(id) => void handleSteerQueued(id)}
                onDelete={(id) =>
                  setQueuedByThread((prev) => ({
                    ...prev,
                    [activeThreadId]: (prev[activeThreadId] ?? []).filter((x) => x.id !== id),
                  }))
                }
                onEdit={(id) => {
                  const found = (queuedByThreadRef.current[activeThreadId] ?? []).find(
                    (x) => x.id === id,
                  );
                  if (!found) return;
                  setQueuedByThread((prev) => ({
                    ...prev,
                    [activeThreadId]: (prev[activeThreadId] ?? []).filter((x) => x.id !== id),
                  }));
                  setComposerText(found.text);
                  if (found.images.length > 0) setPendingImages(found.images);
                  if (found.quotes && found.quotes.length > 0) setPendingQuotes(found.quotes);
                  textareaRef.current?.focus();
                }}
                onMoveTop={(id) =>
                  setQueuedByThread((prev) => {
                    const list = prev[activeThreadId] ?? [];
                    const found = list.find((x) => x.id === id);
                    if (!found) return prev;
                    return {
                      ...prev,
                      [activeThreadId]: [found, ...list.filter((x) => x.id !== id)],
                    };
                  })
                }
                onClearAll={() =>
                  setQueuedByThread((prev) => ({ ...prev, [activeThreadId]: [] }))
                }
              />
            )}
            {(() => {
              const showProjectContextBar =
                !hasOpenComposerPalette &&
                activeQueueItems.length === 0 &&
                (!activeThreadId || (messages.length === 0 && !isActiveThreadRunning));
              const filteredProjects = projects.filter((p) => {
                const q = projectPickerQuery.trim().toLowerCase();
                if (!q) return true;
                return (
                  p.name.toLowerCase().includes(q) ||
                  p.rootPath.toLowerCase().includes(q)
                );
              });
              return (
                <>
                  {showProjectContextBar && (
                    <div className="chat-project-context-bar">
                      <span className="chat-ctx-host-pill">
                        <Monitor size={13} />
                        <span>{isVi ? "Máy tính này" : "This computer"}</span>
                      </span>
                      <div ref={projectPopoverRef} className="chat-project-picker-anchor">
                        <button
                          type="button"
                          className={`chat-project-picker-btn${activeProject ? " has-project" : ""}${activePopover === "project" ? " is-open" : ""}`}
                          aria-haspopup="listbox"
                          aria-expanded={activePopover === "project"}
                          onClick={() => {
                            setActivePopover((prev) => {
                              const next = prev === "project" ? null : "project";
                              if (next !== "project") setProjectPickerQuery("");
                              return next;
                            });
                          }}
                        >
                          <Folder size={13} />
                          <span className="chat-project-picker-label">
                            {activeProject
                              ? activeProject.name
                              : isVi
                                ? "Chọn dự án"
                                : "Choose project"}
                          </span>
                        </button>

                        {activePopover === "project" && (
                          <div
                            className="chat-project-picker-popover"
                            role="dialog"
                            aria-label={isVi ? "Chọn dự án" : "Choose project"}
                          >
                            <div className="chat-project-picker-search">
                              <Search size={13} />
                              <input
                                type="text"
                                autoFocus
                                placeholder={isVi ? "Tìm dự án..." : "Search projects"}
                                value={projectPickerQuery}
                                onChange={(e) => setProjectPickerQuery(e.target.value)}
                              />
                            </div>
                            <div className="chat-project-picker-list" role="listbox">
                              {filteredProjects.length === 0 ? (
                                <div className="chat-project-picker-empty">
                                  {isVi ? "Không tìm thấy dự án" : "No projects found"}
                                </div>
                              ) : (
                                filteredProjects.map((p) => {
                                  const parts = p.rootPath.split(/[\\/]/).filter(Boolean);
                                  const folderName = parts[parts.length - 1] ?? "";
                                  const showFolderHint =
                                    Boolean(folderName) &&
                                    folderName.toLowerCase() !== p.name.toLowerCase();
                                  const isSelected = activeProject?.id === p.id;
                                  return (
                                    <button
                                      key={p.id}
                                      type="button"
                                      role="option"
                                      aria-selected={isSelected}
                                      className={`chat-project-picker-item${isSelected ? " is-selected" : ""}`}
                                      onClick={() => void handleSelectComposerProject(p.id)}
                                    >
                                      <Folder size={14} className="chat-project-picker-icon" />
                                      <span className="chat-project-picker-item-text">
                                        <span className="chat-project-picker-name">{p.name}</span>
                                        {showFolderHint && (
                                          <span className="chat-project-picker-sub">
                                            {folderName}
                                          </span>
                                        )}
                                      </span>
                                      {isSelected && <Check size={14} />}
                                    </button>
                                  );
                                })
                              )}
                            </div>
                            <div className="chat-project-picker-sep" />
                            <button
                              type="button"
                              className="chat-project-picker-item"
                              onClick={() => {
                                setActivePopover(null);
                                setProjectPickerQuery("");
                                setAddProjectModalOpen(true);
                              }}
                            >
                              <Plus size={14} className="chat-project-picker-icon" />
                              <span className="chat-project-picker-name">
                                {isVi ? "Dự án mới" : "New project"}
                              </span>
                            </button>
                            <button
                              type="button"
                              className={`chat-project-picker-item${!activeProject ? " is-selected" : ""}`}
                              onClick={() => void handleSelectComposerProject(null)}
                            >
                              <X size={14} className="chat-project-picker-icon" />
                              <span className="chat-project-picker-name">
                                {isVi ? "Không thuộc dự án nào" : "Don't work in a project"}
                              </span>
                              {!activeProject && <Check size={14} />}
                            </button>
                          </div>
                        )}
                      </div>
                    </div>
                  )}
                  <div
                    className={`chat-composer-card${activeQueueItems.length > 0 ? " has-queue" : ""}${showProjectContextBar ? " has-top-bar" : ""}${isThreadDropOver || isFileDropOver ? " is-thread-drop-over" : ""}`}
                  >
            {isThreadDropOver && (
              <div className="chat-thread-drop-banner">
                <MessageSquare size={13} />
                <span>
                  {isVi
                    ? "Thả để đính kèm ngữ cảnh cuộc trò chuyện này"
                    : "Drop to attach this conversation as context"}
                </span>
              </div>
            )}
            {isFileDropOver && pointerDraggedFile && (
              <div className="chat-thread-drop-banner">
                <FileTypeIcon name={pointerDraggedFile.name} size={13} />
                <span className="mono">@{pointerDraggedFile.path}</span>
              </div>
            )}
            {(pendingQuotes.length > 0 ||
              selectedSkills.length > 0 ||
              pendingImages.length > 0 ||
              referencedFiles.length > 0 ||
              referencedThreads.length > 0) && (
              <div className="chat-chips-row">
                {pendingQuotes.map((q, idx) => (
                  <CompactQuotePill
                    key={`qd-${idx}-${q.messageId ?? "x"}`}
                    text={q.text}
                    messageId={q.messageId}
                    onJump={jumpToMessage}
                    onRemove={() =>
                      setPendingQuotes((prev) => prev.filter((_, i) => i !== idx))
                    }
                    removeLabel={t("assistant.chat.removeQuote")}
                    jumpLabel={t("assistant.chat.jumpToQuoted")}
                  />
                ))}
                {referencedFiles.map((rel) => {
                  const parsed = parseFileRefSpec(rel);
                  return (
                    <span key={`ref-f:${rel}`} className="chat-chip file-ref" title={rel}>
                      <button
                        type="button"
                        className="chat-chip-file-btn"
                        onClick={() =>
                          handleOpenFileLink({
                            path: parsed.path,
                            startLine: parsed.startLine,
                            endLine: parsed.endLine,
                          })
                        }
                      >
                        <FileTypeIcon name={parsed.path} size={13} />
                        <span className="chat-chip-label mono">{parsed.path}</span>
                        {parsed.lineLabel && (
                          <span className="chat-chip-line-range mono">:{parsed.lineLabel}</span>
                        )}
                      </button>
                      <button
                        type="button"
                        className="chat-icon-btn"
                        aria-label={isVi ? "Gỡ tệp" : "Remove file"}
                        onClick={() => setReferencedFiles((prev) => prev.filter((p) => p !== rel))}
                      >
                        <X size={11} />
                      </button>
                    </span>
                  );
                })}
                {referencedThreads.map((th) => (
                  <span
                    key={`ref-t:${th.threadId}`}
                    className="chat-chip thread-ref"
                    title={`${th.title} (${th.messageCount} ${isVi ? "tin" : "msg"})`}
                  >
                    <MessageSquare size={11} />
                    <span className="chat-chip-label">{th.title}</span>
                    <button
                      type="button"
                      className="chat-icon-btn"
                      aria-label={isVi ? "Gỡ hội thoại" : "Remove conversation"}
                      onClick={() =>
                        setReferencedThreads((prev) =>
                          prev.filter((item) => item.threadId !== th.threadId),
                        )
                      }
                    >
                      <X size={11} />
                    </button>
                  </span>
                ))}
                {selectedSkills.map((sk) => (
                  <span key={sk} className="chat-chip skill">
                    <Sparkles size={11} /> ${sk}
                    <button
                      type="button"
                      className="chat-icon-btn"
                      onClick={() => setSelectedSkills((prev) => prev.filter((n) => n !== sk))}
                    >
                      <X size={11} />
                    </button>
                  </span>
                ))}
                {pendingImages.map((img, idx) => (
                  <div key={`${img.name}-${idx}`} className="chat-pending-img">
                    <img src={img.dataUrl} alt={img.name} />
                    <button
                      type="button"
                      className="chat-pending-img-rm"
                      onClick={() =>
                        setPendingImages((prev) => prev.filter((_, i) => i !== idx))
                      }
                    >
                      <X size={10} />
                    </button>
                  </div>
                ))}
              </div>
            )}

            {ttsPlayState !== "idle" && (
              <div className="chat-tts-dock-strip" onContextMenu={(e) => e.preventDefault()}>
                {ttsPlayState === "loading" ? (
                  <Loader2 size={13} className="spin" />
                ) : (
                  <span
                    className={`chat-tts-eq ${ttsPlayState === "paused" ? "is-paused" : ""}`}
                    aria-hidden="true"
                  >
                    <span />
                    <span />
                    <span />
                    <span />
                  </span>
                )}
                <span className="chat-tts-label">
                  {ttsPlayState === "loading"
                    ? t("assistant.chat.ttsLoading")
                    : ttsPlayState === "paused"
                      ? t("assistant.chat.ttsPaused")
                      : t("assistant.chat.ttsPlaying")}
                </span>
                <div className="chat-tts-dock-actions">
                  {ttsPlayState !== "loading" && (
                    <button
                      type="button"
                      className="chat-tts-dock-btn"
                      onClick={handlePauseResumeTts}
                    >
                      {ttsPlayState === "paused" ? <Play size={11} /> : <Pause size={11} />}
                      <span>
                        {ttsPlayState === "paused"
                          ? t("assistant.chat.ttsResume")
                          : t("assistant.chat.ttsPause")}
                      </span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="chat-tts-speed-btn"
                    onClick={() => {
                      const active = ttsActiveRef.current;
                      if (active) handleCycleTtsSpeed(active.msgId, active.text);
                    }}
                  >
                    {ttsSpeed}×
                  </button>
                  <button
                    type="button"
                    className="chat-tts-dock-btn danger"
                    onClick={stopTtsPlayback}
                  >
                    <Square size={10} />
                    <span>{t("assistant.chat.ttsStop")}</span>
                  </button>
                </div>
              </div>
            )}

            {(micState === "connecting" || micState === "listening" || micState === "finishing") && (
              <div className="chat-rec-strip" onContextMenu={(e) => e.preventDefault()}>
                <span className="chat-rec-dot" />
                <span className="chat-rec-timer mono">
                  {String(Math.floor(micSecs / 60)).padStart(2, "0")}:
                  {String(micSecs % 60).padStart(2, "0")}
                </span>
                <div className="chat-rec-eq" aria-hidden="true">
                  {[0.6, 1, 0.8, 0.95, 0.55].map((scale, i) => (
                    <span
                      key={i}
                      style={{
                        height: `${Math.max(4, Math.round(4 + micLevel * 12 * scale))}px`,
                      }}
                    />
                  ))}
                </div>
                <button
                  type="button"
                  className="chat-rec-lang"
                  onClick={() => {
                    const nextLang: "vi" | "en" = micLang === "vi" ? "en" : "vi";
                    setMicLang(nextLang);
                    void stopVoiceDictation(true).then(() => startVoiceDictation(nextLang));
                  }}
                >
                  {micLang.toUpperCase()}
                </button>
                <span style={{ flex: 1 }} />
                <button
                  type="button"
                  className="chat-rec-action"
                  onClick={() => void stopVoiceDictation(false)}
                >
                  {t("assistant.chat.micCancel")}
                </button>
                <button
                  type="button"
                  className="chat-rec-action primary"
                  onClick={() => void stopVoiceDictation(true)}
                >
                  {t("assistant.chat.micDone")}
                </button>
              </div>
            )}

            <div className="chat-textarea-wrap">
              {hasComposerMention && composerMentionSegments && (
                <div
                  ref={textareaBackdropRef}
                  className="chat-textarea-backdrop"
                  aria-hidden="true"
                >
                  {composerMentionSegments.map((seg, i) =>
                    seg.kind === "text" ? (
                      seg.value
                    ) : (
                      <mark key={i} className={`chat-inline-mention is-${seg.kind}`}>
                        {seg.value}
                      </mark>
                    ),
                  )}
                  {composerText.endsWith("\n") ? "\u200b" : null}
                </div>
              )}
              <textarea
                ref={textareaRef}
                className={`chat-textarea${hasComposerMention ? " has-mention-backdrop" : ""}`}
                rows={1}
                value={composerText}
                placeholder={t("assistant.chat.inputPlaceholder")}
                onChange={(e) => {
                  setComposerText(e.target.value);
                  setComposerCaret(e.target.selectionStart ?? e.target.value.length);
                  if (activePopover !== null) setActivePopover(null);
                  setSlashDismissed(false);
                  setSkillMentionDismissed(false);
                  setContextMentionDismissed(false);
                }}
                onClick={(e) => {
                  setComposerCaret(e.currentTarget.selectionStart ?? composerText.length);
                }}
                onKeyUp={(e) => {
                  setComposerCaret(e.currentTarget.selectionStart ?? composerText.length);
                }}
                onSelect={(e) => {
                  setComposerCaret(e.currentTarget.selectionStart ?? composerText.length);
                }}
                onScroll={(e) => {
                  if (textareaBackdropRef.current) {
                    textareaBackdropRef.current.scrollTop = e.currentTarget.scrollTop;
                  }
                }}
                onKeyDown={handleKeyDown}
                onPaste={handlePaste}
              />
            </div>

            <div className="chat-composer-toolbar">
              <div className="chat-toolbar-left">
                <input
                  ref={fileInputRef}
                  type="file"
                  accept="image/*"
                  multiple
                  style={{ display: "none" }}
                  onChange={(e) => {
                    if (e.target.files) void addImageFiles(e.target.files);
                    e.target.value = "";
                  }}
                />
                <div ref={plusPopoverRef} className="picker-anchor plus-anchor">
                  <button
                    type="button"
                    className={`composer-ghost-btn plus-btn ${activePopover === "plus" ? "active" : ""}`}
                    title={t("assistant.chat.addContext")}
                    aria-label={t("assistant.chat.addContext")}
                    aria-expanded={activePopover === "plus"}
                    onClick={() =>
                      setActivePopover((prev) => (prev === "plus" ? null : "plus"))
                    }
                  >
                    <Plus size={16} />
                  </button>

                  {activePopover === "plus" && (
                    <div
                      className="picker-popover plus-menu"
                      role="menu"
                      aria-label={t("assistant.chat.addContext")}
                    >
                      <div className="plus-menu-title">{t("assistant.chat.addContext")}</div>
                      <button
                        type="button"
                        role="menuitem"
                        className="plus-menu-row"
                        onClick={() => {
                          setActivePopover(null);
                          fileInputRef.current?.click();
                        }}
                      >
                        <Paperclip size={15} />
                        <span>{t("assistant.chat.plusImages")}</span>
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        className="plus-menu-row"
                        onClick={() => {
                          setActivePopover(null);
                          if (activeProject) {
                            setSidePaneOpen(true);
                            setPendingTabSwitch({ kind: "files", seq: wsSeqRef.current++ });
                          } else {
                            setAddProjectModalOpen(true);
                          }
                        }}
                      >
                        <Folder size={15} />
                        <span>{t("assistant.chat.plusFolder")}</span>
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        className="plus-menu-row"
                        onClick={() => insertTriggerIntoComposer("@")}
                      >
                        <FileText size={15} />
                        <span>{t("assistant.chat.plusRefs")}</span>
                        <span className="plus-menu-kbd mono">@</span>
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        className="plus-menu-row"
                        onClick={() => insertTriggerIntoComposer("$")}
                      >
                        <Box size={15} />
                        <span>{t("assistant.chat.plusSkills")}</span>
                        <span className="plus-menu-kbd mono">$</span>
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        className="plus-menu-row"
                        onClick={() => insertTriggerIntoComposer("/")}
                      >
                        <Terminal size={15} />
                        <span>{t("assistant.chat.plusActions")}</span>
                        <span className="plus-menu-kbd mono">/</span>
                      </button>
                    </div>
                  )}
                </div>

                {agents.length > 0 && (
                  <div ref={agentPopoverRef} className="picker-anchor agent-anchor">
                    <button
                      type="button"
                      className={`composer-ghost-btn agent-picker-btn ${
                        activePopover === "agent" ? "active" : ""
                      }`}
                      title={
                        activeSpecialist
                          ? `${activeSpecialist.name} (${activeSpecialist.handle})`
                          : isVi
                            ? "Chọn Chuyên gia"
                            : "Select Specialist"
                      }
                      aria-expanded={activePopover === "agent"}
                      onClick={() =>
                        setActivePopover((prev) => (prev === "agent" ? null : "agent"))
                      }
                    >
                      <AgentIcon icon={activeSpecialist?.icon ?? "bot"} size={13} />
                      <span>{activeSpecialist?.name ?? (isVi ? "Chuyên gia" : "Specialist")}</span>
                      <ChevronDown size={11} className="composer-chevron" />
                    </button>

                    {activePopover === "agent" && (
                      <div
                        className="picker-popover agent-picker-menu"
                        role="dialog"
                        aria-label={isVi ? "Chọn Chuyên gia" : "Select Specialist"}
                        onContextMenu={(e) => e.preventDefault()}
                      >
                        <div className="picker-group-label" style={{ padding: "2px 8px 4px" }}>
                          {isVi
                            ? "Chuyên gia phụ trách luồng này"
                            : "Specialist for this conversation"}
                        </div>
                        {agents.map((ag) => {
                          const isCurrent = (activeSpecialist?.id ?? defaultAgentId) === ag.id;
                          return (
                            <button
                              key={ag.id}
                              type="button"
                              className={`picker-item ${isCurrent ? "active" : ""}`}
                              onClick={() => void handleSelectAgent(ag.id)}
                            >
                              <span
                                style={{
                                  display: "inline-flex",
                                  alignItems: "center",
                                  justifyContent: "center",
                                  width: 22,
                                  height: 22,
                                  borderRadius: 6,
                                  background: "var(--bg-muted)",
                                  color: "var(--text-primary)",
                                  flexShrink: 0,
                                }}
                              >
                                <AgentIcon icon={ag.icon} size={13} />
                              </span>
                              <div className="picker-item-main" style={{ flex: 1, minWidth: 0 }}>
                                <div className="picker-item-title row" style={{ gap: 6 }}>
                                  <span>{ag.name}</span>
                                  <span
                                    className="mono"
                                    style={{ fontSize: 11, color: "var(--text-tertiary)" }}
                                  >
                                    {ag.handle}
                                  </span>
                                </div>
                                {ag.description && (
                                  <div className="picker-safety-desc truncate">
                                    {ag.description}
                                  </div>
                                )}
                              </div>
                              {isCurrent && <Check size={14} className="picker-check" />}
                            </button>
                          );
                        })}

                        <div className="picker-divider" />

                        <button
                          type="button"
                          className="picker-action-row subtle"
                          onClick={() => {
                            setActivePopover(null);
                            onNavigateAssistantTab?.("agents");
                          }}
                        >
                          <span>
                            {isVi ? "Quản lý Đội ngũ Chuyên gia" : "Manage Specialists"}
                          </span>
                          <ChevronRight size={13} />
                        </button>
                      </div>
                    )}
                  </div>
                )}

                <ModelThinkingPicker
                  models={models}
                  selectedModel={selectedModel}
                  selectedEffort={selectedEffort}
                  openPopover={
                    activePopover === "model" || activePopover === "thinking"
                      ? activePopover
                      : null
                  }
                  onOpenChange={(next) => setActivePopover(next)}
                  onSelectModel={(m) => void handleSelectModel(m)}
                  onSelectEffort={(eff) => void handleSelectEffort(eff)}
                />
              </div>

              <div className="chat-toolbar-right">
                <div ref={safetyPopoverRef} className="picker-anchor">
                  <button
                    type="button"
                    className={`composer-ghost-btn safety-btn ${
                      securityFullAccess ? "full-access" : ""
                    } ${activePopover === "safety" ? "active" : ""}`}
                    title={
                      securityFullAccess
                        ? t("assistant.fullAccessWarn")
                        : t("assistant.chat.safeMode")
                    }
                    aria-expanded={activePopover === "safety"}
                    aria-haspopup="dialog"
                    onClick={() =>
                      setActivePopover((prev) => (prev === "safety" ? null : "safety"))
                    }
                  >
                    {securityFullAccess ? <ShieldAlert size={13} /> : <ShieldCheck size={13} />}
                    <span>{securityFullAccess ? "Full access" : "Safe"}</span>
                    <ChevronDown size={11} className="composer-chevron" />
                  </button>

                  {activePopover === "safety" && (
                    <div
                      className="picker-popover safety-menu"
                      role="dialog"
                      aria-label={t("assistant.chat.safetyTitle")}
                    >
                      <div className="picker-group-label" style={{ padding: "2px 8px 2px" }}>
                        {t("assistant.chat.safetyTitle")}
                      </div>
                      <button
                        type="button"
                        className={`picker-item picker-safety-item ${
                          !securityFullAccess ? "active" : ""
                        }`}
                        disabled={savingSafety}
                        onClick={() => {
                          setActivePopover(null);
                          if (securityFullAccess) void handleChangeSafetyMode(false);
                        }}
                      >
                        <ShieldCheck size={15} className="picker-safety-icon" />
                        <div className="picker-item-main" style={{ flex: 1 }}>
                          <div className="picker-item-title">Safe mode</div>
                          <div className="picker-safety-desc">{t("assistant.chat.safeDesc")}</div>
                        </div>
                        {!securityFullAccess && <Check size={14} className="picker-check" />}
                      </button>

                      <button
                        type="button"
                        className={`picker-item picker-safety-item warning-item ${
                          securityFullAccess ? "active" : ""
                        }`}
                        disabled={savingSafety}
                        onClick={() => {
                          setActivePopover(null);
                          if (!securityFullAccess) void handleChangeSafetyMode(true);
                        }}
                      >
                        <ShieldAlert size={15} className="picker-safety-icon warning" />
                        <div className="picker-item-main" style={{ flex: 1 }}>
                          <div className="picker-item-title">Full access</div>
                          <div className="picker-safety-desc">
                            {t("assistant.chat.fullAccessDesc")}
                          </div>
                        </div>
                        {securityFullAccess && (
                          <Check size={14} className="picker-check warning" />
                        )}
                      </button>

                      <div className="picker-divider" />

                      <button
                        type="button"
                        className="picker-action-row subtle"
                        onClick={() => {
                          setActivePopover(null);
                          onNavigateAssistantTab?.("settings");
                        }}
                      >
                        <span>{t("assistant.chat.openAssistantSettings")}</span>
                        <ChevronRight size={13} />
                      </button>
                    </div>
                  )}
                </div>

                <div ref={micAnchorRef} className="picker-anchor mic-anchor">
                  <button
                    type="button"
                    className={`composer-ghost-btn mic-btn ${
                      micState === "listening" || micState === "connecting" ? "is-recording" : ""
                    }`}
                    title={t("assistant.chat.mic")}
                    aria-label={t("assistant.chat.mic")}
                    onClick={handleToggleMic}
                  >
                    <Mic size={15} />
                  </button>
                  {micHintOpen && (
                    <div
                      className="picker-popover mic-missing-popover"
                      role="dialog"
                      aria-label={t("assistant.chat.micMissingTitle")}
                      onContextMenu={(e) => e.preventDefault()}
                    >
                      <div className="mic-missing-title">
                        {t("assistant.chat.micMissingTitle")}
                      </div>
                      <div className="mic-missing-desc">
                        {t("assistant.chat.micMissingDesc")}
                      </div>
                      <div className="mic-missing-actions">
                        <button
                          type="button"
                          className="btn"
                          onClick={() => setMicHintOpen(false)}
                        >
                          {t("assistant.chat.micLater")}
                        </button>
                        <button
                          type="button"
                          className="btn primary"
                          onClick={() => {
                            setMicHintOpen(false);
                            onOpenSettings?.("voice");
                          }}
                        >
                          {t("assistant.chat.micOpenSettings")}
                        </button>
                      </div>
                    </div>
                  )}
                </div>

                {isActiveThreadRunning ? (
                  <div className="row" style={{ gap: 6 }}>
                    {(composerText.trim() ||
                      pendingImages.length > 0 ||
                      referencedFiles.length > 0 ||
                      referencedThreads.length > 0 ||
                      pendingQuotes.length > 0) && (
                      <button
                        type="button"
                        className="chat-send-circle queue"
                        title={isVi ? "Thêm vào hàng đợi (Queue)" : "Add to queue"}
                        aria-label={isVi ? "Thêm vào hàng đợi" : "Add to queue"}
                        onClick={() => void handleSend()}
                      >
                        <ArrowUp size={15} />
                      </button>
                    )}
                    <button
                      type="button"
                      className="chat-send-circle stop"
                      title={t("assistant.chat.stop")}
                      aria-label={t("assistant.chat.stop")}
                      onClick={() => void handleStop(activeThreadId ?? undefined)}
                    >
                      <Square size={11} />
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="chat-send-circle"
                    title={t("assistant.chat.send")}
                    aria-label={t("assistant.chat.send")}
                    disabled={
                      !composerText.trim() &&
                      pendingImages.length === 0 &&
                      referencedFiles.length === 0 &&
                      referencedThreads.length === 0 &&
                      pendingQuotes.length === 0
                    }
                    onClick={() => void handleSend()}
                  >
                    <ArrowUp size={15} />
                  </button>
                )}
              </div>
            </div>
          </div>
                </>
              );
            })()}
          </div>
        </footer>
          );
        })()}
        <ChatSelectionToolbar
          containerRef={messagesContainerRef}
          isVi={isVi}
          quoteLabel={t("assistant.chat.quote")}
          sideQuestionLabel={t("assistant.chat.sideQuestion")}
          onQuote={handleChatQuoteSelection}
          onSideQuestion={handleChatSideQuestionSelection}
        />
        {activeSideSession && (
          <SideQuestionPanel
            session={activeSideSession}
            models={models}
            selectedModel={sideQuestionModel}
            defaultModel={selectedModel || models[0]?.id || "gemini/auto"}
            isVi={isVi}
            promoting={promotingSide}
            onChangeModel={handleChangeSideQuestionModel}
            onChangeDraft={(val) =>
              setSideSessionsByThread((prev) => {
                const cur = prev[sideSessionKey];
                if (!cur) return prev;
                return { ...prev, [sideSessionKey]: { ...cur, draft: val } };
              })
            }
            onSend={(text) => void handleSendSideQuestion(sideSessionKey, text)}
            onStop={() => handleStopSideQuestion(sideSessionKey)}
            onToggleCollapse={() =>
              setSideSessionsByThread((prev) => {
                const cur = prev[sideSessionKey];
                if (!cur) return prev;
                return {
                  ...prev,
                  [sideSessionKey]: { ...cur, collapsed: !cur.collapsed },
                };
              })
            }
            onClose={() => handleCloseSideQuestion(sideSessionKey)}
            onJumpToAnchor={jumpToMessage}
            onInsertToMain={handleInsertSideAnswerToMain}
            onPromoteToThread={() => void handlePromoteSideSession(sideSessionKey)}
            onOpenFileLink={handleOpenFileLink}
          />
        )}
      </section>

      {/* Resizer + Side Pane đa tab bên phải */}
      {sidePaneOpen && (
        <>
          {!sidePaneFullView && (
            <div
              className={`ws-resizer ${resizingPane ? "dragging" : ""}`}
              onMouseDown={(e) => {
                e.preventDefault();
                startPaneResize(e.clientX, threadListOpen);
              }}
            />
          )}
          <div
            style={
              sidePaneFullView
                ? { flex: "1 1 auto", minWidth: 0, minHeight: 0, display: "flex" }
                : {
                    width: effectiveSidePaneWidth,
                    flex: `0 0 ${effectiveSidePaneWidth}px`,
                    minHeight: 0,
                    display: "flex",
                  }
            }
          >
            <WorkspaceSidePane
              project={activeProject}
              projects={projects}
              onSelectProject={(pid) => void handleSelectProjectFromPane(pid)}
              onAddProjectClick={() => setAddProjectModalOpen(true)}
              pendingOpenFile={pendingOpenFile}
              pendingTabSwitch={pendingTabSwitch}
              sessionChangedFiles={latestSessionChangedFiles}
              onConsumePendingTab={() => setPendingTabSwitch(null)}
              fullView={sidePaneFullView}
              onToggleFullView={() => setSidePaneFullView((prev) => !prev)}
              threadListOpen={threadListOpen}
              onToggleThreadList={toggleThreadList}
              onClosePane={() => {
                setSidePaneFullView(false);
                setSidePaneOpen(false);
              }}
              onMentionFileRef={(refSpec) => {
                setSidePaneFullView(false);
                setReferencedFiles((prev) =>
                  prev.includes(refSpec) ? prev : [...prev, refSpec],
                );
                window.setTimeout(() => {
                  const el = textareaRef.current;
                  if (!el) return;
                  el.focus();
                }, 0);
              }}
              onStartFileDrag={handleStartRightPaneFileDrag}
              suppressClickAfterDragRef={suppressNextFileDragClickRef}
              onAskAi={(promptText) => {
                setSidePaneFullView(false);
                setComposerText((prev) => {
                  const merged = prev.trim() ? `${prev.trimEnd()}\n\n${promptText}` : promptText;
                  window.setTimeout(() => {
                    const el = textareaRef.current;
                    if (!el) return;
                    el.focus();
                    const len = merged.length;
                    el.setSelectionRange(len, len);
                  }, 0);
                  return merged;
                });
              }}
              onGitStatsChange={handleSidePaneGitStatsChange}
              notify={notify}
            />
          </div>
        </>
      )}

      {/* Menu chuột phải hội thoại (phong cách ChatGPT) */}
      {contextMenu && (() => {
        const ctxThread = threads.find((item) => item.threadId === contextMenu.threadId);
        if (!ctxThread) return null;
        return (
          <ThreadContextMenu
            thread={ctxThread}
            x={contextMenu.x}
            y={contextMenu.y}
            isVi={isVi}
            projects={projects}
            onClose={() => setContextMenu(null)}
            onTogglePin={(target) => {
              void (async () => {
                await hubApi
                  .updateAssistantThread(target.threadId, { pinned: !target.pinned })
                  .catch(() => undefined);
                await loadThreads();
              })();
            }}
            onRename={(target) => {
              setEditingThreadId(target.threadId);
              setEditingTitle(target.title);
            }}
            onFork={(target) => {
              void handleForkThread(target.threadId);
            }}
            onCopy={(text, label) => {
              void navigator.clipboard
                ?.writeText(text)
                .then(() =>
                  notify(
                    isVi ? `Đã sao chép ${label}.` : `Copied ${label}.`,
                  ),
                )
                .catch(() =>
                  notify(
                    isVi ? "Không sao chép được vào clipboard." : "Could not copy to clipboard.",
                  ),
                );
            }}
            onMoveToProject={(target, projectId) => {
              void (async () => {
                try {
                  await hubApi.updateAssistantThread(target.threadId, { projectId });
                  if (target.threadId === activeThreadId) {
                    setSelectedProjectId(projectId ?? "");
                  }
                  const destName = projectId
                    ? projects.find((p) => p.id === projectId)?.name ?? projectId
                    : isVi
                      ? "danh sách chung"
                      : "general list";
                  notify(
                    isVi
                      ? `Đã chuyển hội thoại vào ${destName}.`
                      : `Moved conversation to ${destName}.`,
                  );
                  await loadThreads();
                } catch (e) {
                  notify(
                    isVi
                      ? `Lỗi chuyển dự án: ${(e as Error).message}`
                      : `Move project failed: ${(e as Error).message}`,
                  );
                }
              })();
            }}
            onDelete={(target) => {
              void (async () => {
                try {
                  await hubApi.deleteAssistantThread(target.threadId);
                  if (activeThreadId === target.threadId) {
                    setActiveThreadId(null);
                    setMessages([]);
                  }
                  notify(t("assistant.threadDeleted"));
                  await loadThreads();
                } catch (e) {
                  notify(t("assistant.threadDeleteErr").replace("{e}", (e as Error).message));
                }
              })();
            }}
          />
        );
      })()}

      {/* Menu chuột phải Project */}
      {projectContextMenu && (() => {
        const ctxProj = projects.find((item) => item.id === projectContextMenu.projectId);
        if (!ctxProj) return null;
        return (
          <ProjectContextMenu
            project={ctxProj}
            agents={agents}
            x={projectContextMenu.x}
            y={projectContextMenu.y}
            isVi={isVi}
            onClose={() => setProjectContextMenu(null)}
            onNewChat={(target) => startDraftChat(target.id)}
            onOpenFiles={(target) => {
              setSelectedProjectId(target.id);
              setSidePaneOpen(true);
              setPendingTabSwitch({ kind: "files", seq: wsSeqRef.current++ });
            }}
            onRename={(target) => {
              setEditingProjectId(target.id);
              setEditingProjectName(target.name);
            }}
            onChangeDefaultAgent={(target, nextAgentId) => {
              void (async () => {
                try {
                  await hubApi.updateProject(target.id, {
                    defaultAgentId: nextAgentId ?? "default",
                  });
                  await loadProjects();
                  const picked = agents.find((a) => a.id === nextAgentId);
                  notify(
                    picked
                      ? isVi
                        ? `Đã gắn chuyên gia mặc định ${picked.icon} ${picked.name} cho ${target.name}.`
                        : `Set default specialist ${picked.icon} ${picked.name} for ${target.name}.`
                      : isVi
                        ? `Đã đưa ${target.name} về chuyên gia mặc định chung.`
                        : `Reset default specialist for ${target.name}.`,
                  );
                } catch (e) {
                  notify((e as Error).message);
                }
              })();
            }}
            onOpenIde={(target, ide) => {
              void hubApi
                .openProjectInIde(target.id, ide)
                .then((res) => notify(res.message))
                .catch((e) => notify((e as Error).message));
            }}
            onCopyPath={(target) => {
              void navigator.clipboard
                ?.writeText(target.rootPath)
                .then(() =>
                  notify(
                    isVi
                      ? `Đã sao chép: ${target.rootPath}`
                      : `Copied: ${target.rootPath}`,
                  ),
                )
                .catch(() =>
                  notify(
                    isVi ? "Không thể sao chép đường dẫn." : "Failed to copy path.",
                  ),
                );
            }}
            onRemove={(target) => {
              void (async () => {
                try {
                  await hubApi.deleteProject(target.id);
                  if (selectedProjectId === target.id) setSelectedProjectId(null);
                  notify(t("ws.projectRemoved"));
                  await loadProjects();
                  await loadThreads();
                } catch (e) {
                  notify((e as Error).message);
                }
              })();
            }}
          />
        );
      })()}

      {/* Modal Tạo Project (chọn thư mục Finder native giống ChatGPT) */}
      {addProjectModalOpen && (
        <div
          className="ws-modal-backdrop"
          onClick={() => {
            if (!addingProject) {
              setAddProjectModalOpen(false);
              setShowManualPath(false);
            }
          }}
        >
          <div className="ws-modal ws-modal-chatgpt" onClick={(e) => e.stopPropagation()}>
            <div className="ws-modal-head">
              <strong className="ws-modal-title">{t("ws.addProjectTitle")}</strong>
              <button
                type="button"
                className="chat-icon-btn"
                aria-label={t("common.cancel")}
                onClick={() => {
                  setAddProjectModalOpen(false);
                  setShowManualPath(false);
                }}
              >
                <X size={15} />
              </button>
            </div>

            <div className="ws-proj-name-field">
              <Folder size={15} className="ws-proj-name-icon" />
              <input
                className="ws-proj-name-input"
                placeholder={t("ws.projectNamePlaceholder")}
                value={newProjectName}
                autoFocus
                onChange={(e) => setNewProjectName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && newProjectPath.trim()) void handleAddProject();
                }}
              />
            </div>

            <div className="ws-source-folders-label">{t("ws.sourceFolders")}</div>
            <div className="ws-folder-dropzone">
              {newProjectPath.trim() ? (
                <div className="ws-folder-selected-card">
                  <div className="ws-folder-selected-left">
                    <FolderOpen size={15} className="chat-project-folder-icon" />
                    <span className="ws-folder-selected-path mono" title={newProjectPath}>
                      {newProjectPath}
                    </span>
                  </div>
                  <div className="ws-folder-selected-actions">
                    <button
                      type="button"
                      className="btn ws-mini-btn"
                      disabled={pickingFolder}
                      onClick={() => void handlePickProjectFolder()}
                    >
                      {t("ws.changeFolderBtn")}
                    </button>
                    <button
                      type="button"
                      className="chat-icon-btn"
                      aria-label="Clear"
                      onClick={() => setNewProjectPath("")}
                    >
                      <X size={13} />
                    </button>
                  </div>
                </div>
              ) : (
                <>
                  <div className="ws-folder-dropzone-hint">{t("ws.pickFolderHint")}</div>
                  <button
                    type="button"
                    className="ws-folder-pick-btn"
                    disabled={pickingFolder}
                    onClick={() => void handlePickProjectFolder()}
                  >
                    {pickingFolder ? (
                      <Loader2 size={14} className="chat-spin" />
                    ) : (
                      <FolderPlus size={14} />
                    )}
                    <span>{t("ws.pickFolderBtn")}</span>
                  </button>
                </>
              )}
            </div>

            <button
              type="button"
              className="ws-manual-path-toggle"
              onClick={() => setShowManualPath((prev) => !prev)}
            >
              {showManualPath ? t("ws.hideManualPath") : t("ws.manualPathToggle")}
            </button>

            {showManualPath && (
              <label className="ws-modal-field">
                <span>{t("ws.projectPathLabel")}</span>
                <input
                  className="input mono"
                  placeholder="/Users/you/IdeaProjects/my-app"
                  value={newProjectPath}
                  onChange={(e) => setNewProjectPath(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && newProjectPath.trim()) void handleAddProject();
                  }}
                />
              </label>
            )}

            {agents.length > 0 && (
              <label className="ws-modal-field" style={{ marginTop: 8 }}>
                <span>
                  {isVi ? "Chuyên gia mặc định cho dự án" : "Default Specialist for Project"}
                </span>
                <select
                  className="select"
                  value={newProjectAgentId}
                  onChange={(e) => setNewProjectAgentId(e.target.value)}
                >
                  <option value="">
                    {isVi ? "Theo mặc định chung" : "System default"}
                  </option>
                  {agents.map((ag) => (
                    <option key={ag.id} value={ag.id}>
                      {ag.name} ({ag.handle})
                    </option>
                  ))}
                </select>
              </label>
            )}

            <div className="ws-modal-actions">
              <button
                type="button"
                className="btn"
                onClick={() => {
                  setAddProjectModalOpen(false);
                  setShowManualPath(false);
                }}
              >
                {t("common.cancel")}
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={addingProject || !newProjectPath.trim()}
                onClick={() => void handleAddProject()}
              >
                {addingProject ? <Loader2 size={13} className="chat-spin" /> : null}
                <span>{t("ws.createProjectBtn")}</span>
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Ghost badge nổi khi đang kéo hội thoại từ sidebar thả vào khung chat */}
      {pointerDraggedThread && (
        <div
          className="chat-thread-drag-ghost"
          style={{
            left: pointerDraggedThread.x + 12,
            top: pointerDraggedThread.y + 12,
          }}
        >
          <MessageSquare size={13} />
          <span>{pointerDraggedThread.title}</span>
        </div>
      )}

      {/* Ghost badge nổi khi đang kéo tệp từ Right Tab thả vào khung chat */}
      {pointerDraggedFile && (
        <div
          className="chat-thread-drag-ghost"
          style={{
            left: pointerDraggedFile.x + 12,
            top: pointerDraggedFile.y + 12,
          }}
        >
          <FileTypeIcon name={pointerDraggedFile.name} size={13} />
          <span className="mono">@{pointerDraggedFile.name}</span>
        </div>
      )}

      {/* Context menu chuột phải cho ảnh thu nhỏ */}
      {imgCtxMenu && (
        <ImageContextMenu
          x={imgCtxMenu.x}
          y={imgCtxMenu.y}
          url={imgCtxMenu.url}
          name={imgCtxMenu.name}
          isVi={isVi}
          onClose={() => setImgCtxMenu(null)}
          onOpenPreview={() => handlePreview(imgCtxMenu.url, imgCtxMenu.name)}
          notify={notify}
        />
      )}

      {/* Lightbox phóng to ảnh tối giản (native <dialog>, chủ yếu icon buttons) */}
      {lightbox && (
        <ImageLightbox
          url={lightbox.url}
          name={lightbox.name}
          isVi={isVi}
          onClose={() => setLightbox(null)}
          notify={notify}
        />
      )}

      {/* Popover khi bấm nút Đọc nhưng chưa cài/bật VieNeu */}
      {ttsMissingPopover &&
        createPortal(
          <div
            ref={ttsPopoverRef}
            className="thread-ctx-menu chat-tts-popover"
            role="dialog"
            aria-label={t("assistant.chat.ttsMissingTitle")}
            style={{
              position: "fixed",
              left: `${ttsMissingPopover.left}px`,
              top: `${ttsMissingPopover.top}px`,
              transform: "translateY(-100%)",
              zIndex: 1200,
            }}
            onContextMenu={(e) => e.preventDefault()}
          >
            <div className="mic-missing-title">{t("assistant.chat.ttsMissingTitle")}</div>
            <div className="mic-missing-desc">{t("assistant.chat.ttsMissingDesc")}</div>
            <div className="mic-missing-actions">
              <button
                type="button"
                className="btn"
                onClick={() =>
                  playMessageWithOs(ttsMissingPopover.msgId, ttsMissingPopover.text)
                }
              >
                {t("assistant.chat.ttsUseOs")}
              </button>
              <button
                type="button"
                className="btn primary"
                onClick={() => {
                  setTtsMissingPopover(null);
                  try {
                    window.sessionStorage.setItem("codex-hub:voice-tab", "tts");
                  } catch {
                    // Bỏ qua.
                  }
                  onOpenSettings?.("voice");
                }}
              >
                {t("assistant.chat.ttsOpenSettings")}
              </button>
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}
