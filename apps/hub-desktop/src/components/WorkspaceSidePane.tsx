import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  AlertCircle,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  Code2,
  Copy,
  ExternalLink,
  Eye,
  FileCode2,
  FileDiff,
  Folder,
  FolderOpen,
  FolderPlus,
  GitBranch,
  Loader2,
  Maximize2,
  MessageSquare,
  Minimize2,
  PanelLeftOpen,
  PanelRightClose,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Sparkles,
  Terminal as TerminalIcon,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import {
  AssistantProjectItem,
  fetchProjectFileBlobUrl,
  GitDiffFileItem,
  GitDiffResponse,
  hubApi,
  ProjectFileResponse,
  ProjectTreeEntry,
} from "../lib/api";
import { useI18n } from "../lib/i18n";
import { renderHighlightedLine, tokenizeCodeLines } from "../lib/codeHighlight";
import { formatFileRefSpec } from "../lib/fileRef";
import { FileContextMenu, FileContextTarget } from "./FileContextMenu";
import { FileTypeIcon } from "./FileTypeIcon";
import { FileLinkTarget, MarkdownView } from "./MarkdownView";
import { PtyTerminalView } from "./PtyTerminalView";

function isMarkdownFilePath(filePath?: string): boolean {
  if (!filePath) return false;
  return /\.(md|mdx|markdown)$/i.test(filePath.trim());
}

/**
 * Chuẩn hóa đường dẫn tương đối (`./`, `../`, cùng thư mục) so với thư mục cha
 * của file Markdown đang mở trong Right Tab; chặn leo vượt quá gốc dự án.
 */
function resolveRelativePathFromFile(currentFilePath: string, rawLinkPath: string): string {
  const cleaned = rawLinkPath.replace(/\\/g, "/").trim();
  if (!cleaned) return "";
  // Đường dẫn tuyệt đối POSIX hoặc Windows (giữ nguyên để normalizeRelativeFilePath xử lý).
  if (cleaned.startsWith("/") || /^[A-Za-z]:\//.test(cleaned)) {
    return cleaned;
  }
  const baseDirParts = currentFilePath
    .replace(/\\/g, "/")
    .split("/")
    .filter(Boolean);
  baseDirParts.pop();

  const relParts = cleaned.split("/");
  const stack = [...baseDirParts];
  for (const part of relParts) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (stack.length > 0) stack.pop();
    } else {
      stack.push(part);
    }
  }
  return stack.join("/");
}

export type WorkspaceTabKind = "new" | "files" | "changes" | "terminal" | "file";

export interface WorkspaceTabItem {
  id: string;
  kind: WorkspaceTabKind;
  title: string;
  filePath?: string;
  startLine?: number;
  endLine?: number;
}

interface SelectionAskState {
  source: "file" | "diff";
  text: string;
  top: number;
  left: number;
  filePath?: string;
  startLine?: number;
  endLine?: number;
}

function codeFenceLangForPath(filePath?: string): string {
  if (!filePath) return "text";
  const lower = filePath.toLowerCase();
  const dot = lower.lastIndexOf(".");
  if (dot < 0) return "text";
  const ext = lower.slice(dot + 1);
  const map: Record<string, string> = {
    ts: "ts",
    tsx: "tsx",
    js: "js",
    jsx: "jsx",
    mjs: "js",
    cjs: "js",
    rs: "rust",
    css: "css",
    scss: "scss",
    html: "html",
    htm: "html",
    json: "json",
    toml: "toml",
    md: "markdown",
    sh: "bash",
    zsh: "bash",
    bash: "bash",
    sql: "sql",
    yaml: "yaml",
    yml: "yaml",
    xml: "xml",
    py: "python",
    java: "java",
    go: "go",
  };
  return map[ext] ?? "text";
}

function findLineNoFromNode(node: Node | null): number | undefined {
  let cur: Node | null = node;
  while (cur) {
    if (cur instanceof HTMLElement) {
      const attr = cur.getAttribute("data-line-no");
      if (attr) {
        const parsed = Number.parseInt(attr, 10);
        if (Number.isFinite(parsed) && parsed > 0) return parsed;
      }
    }
    cur = cur.parentNode;
  }
  return undefined;
}

type MediaPreviewKind = "image" | "svg" | "audio" | "video" | "pdf";

function detectMediaPreviewKind(filePath?: string, mimeType?: string): MediaPreviewKind | null {
  const mime = (mimeType || "").toLowerCase();
  if (mime === "image/svg+xml") return "svg";
  if (mime.startsWith("image/")) return "image";
  if (mime.startsWith("audio/")) return "audio";
  if (mime.startsWith("video/")) return "video";
  if (mime === "application/pdf") return "pdf";
  const lower = (filePath || "").toLowerCase();
  const dot = lower.lastIndexOf(".");
  if (dot < 0) return null;
  const ext = lower.slice(dot + 1);
  if (ext === "svg") return "svg";
  if (["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif"].includes(ext)) return "image";
  if (["mp3", "wav", "ogg", "m4a", "flac"].includes(ext)) return "audio";
  if (["mp4", "webm", "mov"].includes(ext)) return "video";
  if (ext === "pdf") return "pdf";
  return null;
}

function fileExtBadge(filePath?: string): string {
  const lower = filePath || "";
  const dot = lower.lastIndexOf(".");
  if (dot < 0) return "FILE";
  return lower.slice(dot + 1).toUpperCase();
}

function fileBasename(p: string): string {
  const clean = p.replace(/\\/g, "/");
  const idx = clean.lastIndexOf("/");
  return idx === -1 ? clean : clean.slice(idx + 1);
}

function shortenPath(p: string): string {
  const parts = p.replace(/\\/g, "/").split("/").filter(Boolean);
  if (parts.length <= 3) return parts.join(" / ");
  return `… / ${parts.slice(-3).join(" / ")}`;
}

function formatSize(bytes: number): string {
  if (!bytes) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function normalizeRelativeFilePath(raw: string, rootPath?: string): string {
  let clean = raw.trim().replace(/\\/g, "/");
  if (clean.startsWith("file://")) {
    clean = clean.slice(7);
    if (clean.startsWith("localhost/")) clean = clean.slice(9);
  }
  if (rootPath) {
    const normRoot = rootPath.replace(/\\/g, "/").replace(/\/+$/, "");
    if (clean.startsWith(normRoot + "/")) {
      return clean.slice(normRoot.length + 1);
    }
  }
  return clean.replace(/^\.\//, "");
}

const DIFF_PREVIEW_LINE_LIMIT = 400;

function DiffBlock({
  file,
  onOpenFile,
  onSelectionEvent,
}: {
  file: GitDiffFileItem;
  onOpenFile: () => void;
  onSelectionEvent?: (containerEl: HTMLElement | null) => void;
}) {
  const { t } = useI18n();
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const [showAll, setShowAll] = useState(false);
  useEffect(() => {
    setShowAll(false);
  }, [file.path, file.diff]);

  const parsedLines = useMemo(() => {
    const rawLines = file.diff.replace(/\r\n/g, "\n").split("\n");
    let newLineNo: number | undefined;
    return rawLines.map((line) => {
      if (line.startsWith("@@")) {
        const m = line.match(/\+(\d+)/);
        if (m) newLineNo = Number.parseInt(m[1], 10);
        return { line, cls: "ws-diff-line hunk", lineNo: undefined as number | undefined };
      }
      if (line.startsWith("+") && !line.startsWith("+++")) {
        const ln = newLineNo;
        if (newLineNo !== undefined) newLineNo += 1;
        return { line, cls: "ws-diff-line add", lineNo: ln };
      }
      if (line.startsWith("-") && !line.startsWith("---")) {
        return { line, cls: "ws-diff-line del", lineNo: undefined as number | undefined };
      }
      if (line.startsWith("+++") || line.startsWith("---")) {
        return { line, cls: "ws-diff-line ctx", lineNo: undefined as number | undefined };
      }
      const ln = newLineNo;
      if (newLineNo !== undefined && !line.startsWith("\\")) newLineNo += 1;
      return { line, cls: "ws-diff-line ctx", lineNo: ln };
    });
  }, [file.diff]);
  const truncated = !showAll && parsedLines.length > DIFF_PREVIEW_LINE_LIMIT;
  const visibleLines = truncated ? parsedLines.slice(0, DIFF_PREVIEW_LINE_LIMIT) : parsedLines;

  return (
    <>
      <div
        ref={bodyRef}
        className="ws-diff-body mono"
        onMouseUp={() => onSelectionEvent?.(bodyRef.current)}
        onKeyUp={() => onSelectionEvent?.(bodyRef.current)}
      >
        <div className="ws-diff-lines">
          {visibleLines.map((item, idx) => (
            <div key={idx} className={item.cls} data-line-no={item.lineNo}>
              <span className="ws-diff-text">{item.line || " "}</span>
            </div>
          ))}
        </div>
      </div>
      {truncated && (
        <div className="ws-diff-more-bar">
          <span>
            {t("ws.diffShowingLines")
              .replace("{shown}", String(DIFF_PREVIEW_LINE_LIMIT))
              .replace("{total}", String(parsedLines.length))}
          </span>
          <div className="ws-diff-card-actions">
            <button
              type="button"
              className="btn ws-mini-btn"
              onClick={() => setShowAll(true)}
            >
              {t("ws.diffShowAll")}
            </button>
            <button
              type="button"
              className="btn ws-mini-btn"
              onClick={onOpenFile}
            >
              <FileCode2 size={12} />
              <span>{t("ws.openFile")}</span>
            </button>
          </div>
        </div>
      )}
    </>
  );
}

export function WorkspaceSidePane({
  project,
  projects,
  onSelectProject,
  onAddProjectClick,
  pendingOpenFile,
  pendingTabSwitch,
  sessionChangedFiles,
  onConsumePendingTab,
  fullView = false,
  onToggleFullView,
  threadListOpen = true,
  onToggleThreadList,
  onClosePane,
  onAskAi,
  onMentionFileRef,
  onStartFileDrag,
  suppressClickAfterDragRef,
  onGitStatsChange,
  notify,
}: {
  project: AssistantProjectItem | null;
  projects: AssistantProjectItem[];
  onSelectProject: (projectId: string) => void;
  onAddProjectClick: () => void;
  pendingOpenFile: { path: string; startLine?: number; endLine?: number; seq: number } | null;
  pendingTabSwitch: {
    kind: "new" | "files" | "changes" | "terminal";
    changesScope?: "session" | "git";
    sessionFiles?: string[];
    seq: number;
  } | null;
  sessionChangedFiles?: string[];
  onConsumePendingTab?: () => void;
  fullView?: boolean;
  onToggleFullView?: () => void;
  threadListOpen?: boolean;
  onToggleThreadList?: () => void;
  onClosePane: () => void;
  onAskAi: (promptText: string) => void;
  onMentionFileRef?: (refSpec: string) => void;
  onStartFileDrag?: (
    e: React.PointerEvent,
    payload: { path: string; name: string; isDir?: boolean },
  ) => void;
  suppressClickAfterDragRef?: React.MutableRefObject<boolean>;
  onGitStatsChange?: (stats: {
    isGitRepo: boolean;
    dirtyCount: number;
    totalAdded: number;
    totalDeleted: number;
    files: GitDiffFileItem[];
  }) => void;
  notify: (msg: string) => void;
}) {
  const { t, lang } = useI18n();
  const isVi = lang === "vi";

  const [tabs, setTabs] = useState<WorkspaceTabItem[]>(() => {
    const base: WorkspaceTabItem[] = [{ id: "new", kind: "new", title: t("ws.newTab") }];
    const initialKind = pendingTabSwitch?.kind;
    if (initialKind && initialKind !== "new") {
      const titleMap: Record<"files" | "changes" | "terminal", string> = {
        files: t("ws.files"),
        changes: t("ws.changes"),
        terminal: t("ws.terminal"),
      };
      return [...base, { id: initialKind, kind: initialKind, title: titleMap[initialKind] }];
    }
    return base;
  });
  const [activeTabId, setActiveTabId] = useState<string>(() => pendingTabSwitch?.kind ?? "new");

  // File tree & quick search (lazy-load đúng 1 cấp thực tế trên ổ đĩa khi mở từng thư mục).
  const [dirChildren, setDirChildren] = useState<Record<string, ProjectTreeEntry[]>>({});
  const [loadingDirs, setLoadingDirs] = useState<Record<string, boolean>>({});
  const [dirTruncated, setDirTruncated] = useState<Record<string, boolean>>({});
  const [treeFilter, setTreeFilter] = useState("");
  const [treeSearchResults, setTreeSearchResults] = useState<ProjectTreeEntry[]>([]);
  const [treeSearchLoading, setTreeSearchLoading] = useState(false);
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(() => new Set());
  const dirChildrenRef = useRef<Record<string, ProjectTreeEntry[]>>({});
  dirChildrenRef.current = dirChildren;
  const expandedDirsRef = useRef<Set<string>>(expandedDirs);
  expandedDirsRef.current = expandedDirs;
  const [homeQuery, setHomeQuery] = useState("");
  const [homeSearchResults, setHomeSearchResults] = useState<ProjectTreeEntry[]>([]);
  const [fileCtxMenu, setFileCtxMenu] = useState<{
    target: FileContextTarget;
    x: number;
    y: number;
  } | null>(null);
  const [treePrompt, setTreePrompt] = useState<{
    mode: "new-file" | "new-folder" | "rename";
    parentDir: string;
    targetPath?: string;
    value: string;
  } | null>(null);
  const [treePromptBusy, setTreePromptBusy] = useState(false);
  const treePromptInputRef = useRef<HTMLInputElement | null>(null);

  const treePromptSessionKey = treePrompt
    ? `${treePrompt.mode}:${treePrompt.parentDir}:${treePrompt.targetPath ?? ""}`
    : null;

  useEffect(() => {
    if (!treePromptSessionKey) return undefined;
    const mode = treePrompt?.mode;
    const id = window.requestAnimationFrame(() => {
      const el = treePromptInputRef.current;
      if (!el) return;
      el.focus();
      if (mode === "rename") {
        const val = el.value;
        const dotIdx = val.lastIndexOf(".");
        if (dotIdx > 0) {
          el.setSelectionRange(0, dotIdx);
        } else {
          el.select();
        }
      }
    });
    return () => window.cancelAnimationFrame(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [treePromptSessionKey]);

  // File viewer cache by relative path
  const [fileCache, setFileCache] = useState<Record<string, ProjectFileResponse>>({});
  const [fileLoadingPath, setFileLoadingPath] = useState<string | null>(null);
  const [fileErrors, setFileErrors] = useState<Record<string, string>>({});
  const [fileBlobUrls, setFileBlobUrls] = useState<Record<string, string>>({});
  const [fileBlobLoadingKey, setFileBlobLoadingKey] = useState<string | null>(null);
  const [fileBlobErrors, setFileBlobErrors] = useState<Record<string, string>>({});
  const [imageMeta, setImageMeta] = useState<Record<string, { w: number; h: number }>>({});
  const [imageZoom100, setImageZoom100] = useState(false);
  const [svgShowCode, setSvgShowCode] = useState(false);
  const [mdViewModes, setMdViewModes] = useState<Record<string, "preview" | "source">>({});
  const [mdAutoSourceHint, setMdAutoSourceHint] = useState<{
    filePath: string;
    startLine: number;
    endLine?: number;
  } | null>(null);
  const fileBlobUrlsRef = useRef<Record<string, string>>({});
  fileBlobUrlsRef.current = fileBlobUrls;
  const [openMenuOpen, setOpenMenuOpen] = useState(false);
  const [copiedPath, setCopiedPath] = useState(false);
  const codeScrollRef = useRef<HTMLDivElement | null>(null);
  const mdPreviewScrollRef = useRef<HTMLDivElement | null>(null);
  const openMenuRef = useRef<HTMLDivElement | null>(null);
  const tabbarScrollRef = useRef<HTMLDivElement | null>(null);

  // Git Review Changes
  const [gitDiff, setGitDiff] = useState<GitDiffResponse | null>(null);
  const [gitLoading, setGitLoading] = useState(false);
  const [changesScope, setChangesScope] = useState<"session" | "git">(
    () => pendingTabSwitch?.changesScope ?? "git",
  );
  const [pinnedSessionFiles, setPinnedSessionFiles] = useState<string[] | null>(
    () => pendingTabSwitch?.sessionFiles ?? null,
  );
  const [commitMsg, setCommitMsg] = useState("");
  const [committing, setCommitting] = useState(false);
  const [expandedDiffs, setExpandedDiffs] = useState<Record<string, boolean>>({});
  const [confirmDiscardPath, setConfirmDiscardPath] = useState<string | null>(null);

  const [selectionAsk, setSelectionAsk] = useState<SelectionAskState | null>(null);

  useEffect(() => {
    return () => {
      for (const url of Object.values(fileBlobUrlsRef.current)) {
        URL.revokeObjectURL(url);
      }
    };
  }, []);

  const activeTab = useMemo(
    () => tabs.find((x) => x.id === activeTabId) ?? tabs[0],
    [tabs, activeTabId],
  );

  // Tự cuộn tab đang active vào tầm nhìn trên thanh tab bar ngang.
  useEffect(() => {
    const container = tabbarScrollRef.current;
    const targetId = activeTab?.id;
    if (!container || !targetId) return;
    for (let i = 0; i < container.children.length; i += 1) {
      const child = container.children[i] as HTMLElement;
      if (child.getAttribute("data-ws-tab-id") === targetId) {
        child.scrollIntoView({ inline: "nearest", block: "nearest", behavior: "smooth" });
        break;
      }
    }
  }, [activeTab?.id, tabs.length]);

  // Đóng dropdown Open in IDE khi click ngoài.
  useEffect(() => {
    if (!openMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (openMenuRef.current && !openMenuRef.current.contains(e.target as Node)) {
        setOpenMenuOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [openMenuOpen]);

  // Reset cache khi đổi project thật (bỏ qua lần mount đầu để không ghi đè tab vừa mở từ "View changes").
  const prevProjectIdRef = useRef<string | undefined>(project?.id);
  useEffect(() => {
    if (prevProjectIdRef.current === project?.id) return;
    prevProjectIdRef.current = project?.id;
    setDirChildren({});
    setLoadingDirs({});
    setDirTruncated({});
    setTreeSearchResults([]);
    setHomeSearchResults([]);
    setFileCache({});
    setFileErrors({});
    for (const url of Object.values(fileBlobUrlsRef.current)) {
      URL.revokeObjectURL(url);
    }
    setFileBlobUrls({});
    setFileBlobErrors({});
    setFileBlobLoadingKey(null);
    setImageMeta({});
    setImageZoom100(false);
    setSvgShowCode(false);
    setMdViewModes({});
    setMdAutoSourceHint(null);
    setGitDiff(null);
    setPinnedSessionFiles(null);
    setChangesScope("git");
    setExpandedDiffs({});
    setConfirmDiscardPath(null);
    setTabs((prev) => {
      const kept = prev.filter((x) => x.kind !== "file");
      return kept.length > 0 ? kept : [{ id: "new", kind: "new", title: t("ws.newTab") }];
    });
    setActiveTabId((prev) => (prev.startsWith("file:") ? "new" : prev));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [project?.id]);

  const loadDir = useCallback(
    async (projectId: string, dirPath = "") => {
      const key = dirPath;
      setLoadingDirs((prev) => ({ ...prev, [key]: true }));
      try {
        const res = await hubApi.getProjectTree(projectId, {
          dir: key || ".",
          maxEntries: 2000,
        });
        setDirChildren((prev) => ({ ...prev, [key]: res.entries }));
        setDirTruncated((prev) => ({ ...prev, [key]: res.truncated }));
      } catch (e) {
        notify((e as Error).message);
      } finally {
        setLoadingDirs((prev) => {
          const next = { ...prev };
          delete next[key];
          return next;
        });
      }
    },
    [notify],
  );

  const loadTree = useCallback(
    async (projectId: string) => {
      await loadDir(projectId, "");
      const openDirs = Array.from(expandedDirsRef.current);
      if (openDirs.length > 0) {
        await Promise.all(openDirs.map((d) => loadDir(projectId, d)));
      }
    },
    [loadDir],
  );

  const toggleDirExpanded = useCallback(
    (dirPath: string) => {
      const willExpand = !expandedDirsRef.current.has(dirPath);
      setExpandedDirs((prev) => {
        const next = new Set(prev);
        if (next.has(dirPath)) next.delete(dirPath);
        else next.add(dirPath);
        return next;
      });
      if (willExpand && project && dirChildrenRef.current[dirPath] === undefined) {
        void loadDir(project.id, dirPath);
      }
    },
    [project, loadDir],
  );

  const treeLoading = Boolean(loadingDirs[""]);

  // Debounce tìm kiếm BFS đệ quy cho ô filter tab Files.
  useEffect(() => {
    const q = treeFilter.trim();
    if (!project || !q) {
      setTreeSearchResults([]);
      setTreeSearchLoading(false);
      return;
    }
    let cancelled = false;
    setTreeSearchLoading(true);
    const timer = window.setTimeout(() => {
      hubApi
        .getProjectTree(project.id, { q, maxEntries: 300 })
        .then((res) => {
          if (!cancelled) setTreeSearchResults(res.entries);
        })
        .catch(() => {
          if (!cancelled) setTreeSearchResults([]);
        })
        .finally(() => {
          if (!cancelled) setTreeSearchLoading(false);
        });
    }, 220);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [project, treeFilter]);

  // Debounce tìm kiếm BFS đệ quy cho ô search tab Home (New Tab).
  useEffect(() => {
    const q = homeQuery.trim();
    if (!project || !q) {
      setHomeSearchResults([]);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      hubApi
        .getProjectTree(project.id, { q, maxEntries: 120 })
        .then((res) => {
          if (!cancelled) setHomeSearchResults(res.entries.slice(0, 12));
        })
        .catch(() => {
          if (!cancelled) setHomeSearchResults([]);
        });
    }, 220);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [project, homeQuery]);

  const loadGitDiff = useCallback(
    async (projectId: string) => {
      setGitLoading(true);
      try {
        const res = await hubApi.getProjectGitDiff(projectId);
        setGitDiff(res);
        onGitStatsChange?.({
          isGitRepo: res.isGitRepo,
          dirtyCount: res.files.length,
          totalAdded: res.totalAdded,
          totalDeleted: res.totalDeleted,
          files: res.files,
        });
        setExpandedDiffs((prev) => {
          const defaultOpen =
            res.files.length <= 2 && res.totalAdded + res.totalDeleted <= 250;
          const next: Record<string, boolean> = {};
          for (const f of res.files) {
            next[f.path] = prev[f.path] !== undefined ? prev[f.path] : defaultOpen;
          }
          return next;
        });
      } catch (e) {
        notify((e as Error).message);
      } finally {
        setGitLoading(false);
      }
    },
    [notify, onGitStatsChange],
  );

  const loadFile = useCallback(
    async (projectId: string, rawPath: string) => {
      const norm = normalizeRelativeFilePath(rawPath, project?.rootPath);
      setFileLoadingPath(norm);
      setFileErrors((prev) => {
        const copy = { ...prev };
        delete copy[norm];
        return copy;
      });
      try {
        const res = await hubApi.readProjectFile(projectId, norm);
        setFileCache((prev) => ({ ...prev, [norm]: res }));
      } catch (e) {
        setFileErrors((prev) => ({ ...prev, [norm]: (e as Error).message }));
      } finally {
        setFileLoadingPath((cur) => (cur === norm ? null : cur));
      }
    },
    [project?.rootPath],
  );

  // Tự động tải git stats và cấp root của tree khi chọn project.
  useEffect(() => {
    setExpandedDirs(new Set());
    if (!project) {
      onGitStatsChange?.({
        isGitRepo: false,
        dirtyCount: 0,
        totalAdded: 0,
        totalDeleted: 0,
        files: [],
      });
      return;
    }
    void loadDir(project.id, "");
    void loadGitDiff(project.id);
  }, [project, loadDir, loadGitDiff, onGitStatsChange]);

  // Tự cập nhật git diff khi quay lại cửa sổ sau khi sửa code ở IDE ngoài (throttle 3s).
  useEffect(() => {
    if (!project) return;
    let lastFocusMs = 0;
    const onFocus = () => {
      const now = Date.now();
      if (now - lastFocusMs < 3000) return;
      lastFocusMs = now;
      void loadGitDiff(project.id);
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [project, loadGitDiff]);

  const terminalSeqRef = useRef(1);
  const openKindTab = useCallback(
    (kind: "new" | "files" | "changes" | "terminal", forceNewTerminal = false) => {
      const titleMap: Record<typeof kind, string> = {
        new: t("ws.newTab"),
        files: t("ws.files"),
        changes: t("ws.changes"),
        terminal: project?.name ?? t("ws.terminal"),
      };
      if (kind === "terminal" && forceNewTerminal) {
        terminalSeqRef.current += 1;
        const newId = `terminal:${terminalSeqRef.current}`;
        setTabs((prev) => [...prev, { id: newId, kind: "terminal", title: titleMap.terminal }]);
        setActiveTabId(newId);
        return;
      }
      setTabs((prev) => {
        if (kind === "terminal") {
          const existing = prev.find((x) => x.kind === "terminal");
          if (existing) {
            setActiveTabId(existing.id);
            return prev;
          }
        }
        if (prev.some((x) => x.id === kind)) return prev;
        return [...prev, { id: kind, kind, title: titleMap[kind] }];
      });
      if (kind !== "terminal") {
        setActiveTabId(kind);
      } else {
        setActiveTabId((cur) => {
          const curIsTerm = cur === "terminal" || cur.startsWith("terminal:");
          return curIsTerm ? cur : "terminal";
        });
      }
      if (project) {
        if (kind === "files") void loadTree(project.id);
        if (kind === "changes") void loadGitDiff(project.id);
      }
    },
    [project, loadTree, loadGitDiff, t],
  );

  const openFileTab = useCallback(
    (rawPath: string, startLine?: number, endLine?: number) => {
      if (!project) {
        notify(t("ws.noProjectHint"));
        return;
      }
      const norm = normalizeRelativeFilePath(rawPath, project.rootPath);
      const tabId = `file:${norm}`;
      if (isMarkdownFilePath(norm)) {
        if (startLine && startLine > 0) {
          setMdViewModes((prev) => ({ ...prev, [norm]: "source" }));
          setMdAutoSourceHint({ filePath: norm, startLine, endLine });
        } else {
          setMdAutoSourceHint((prev) => (prev?.filePath === norm ? null : prev));
        }
      }
      setTabs((prev) => {
        const exists = prev.find((x) => x.id === tabId);
        if (exists) {
          return prev.map((x) => (x.id === tabId ? { ...x, startLine, endLine } : x));
        }
        return [
          ...prev,
          {
            id: tabId,
            kind: "file",
            title: fileBasename(norm),
            filePath: norm,
            startLine,
            endLine,
          },
        ];
      });
      setActiveTabId(tabId);
      void loadFile(project.id, norm);
    },
    [project, loadFile, notify, t],
  );

  const closeTab = useCallback(
    (tabId: string) => {
      setTabs((prev) => {
        const next = prev.filter((x) => x.id !== tabId);
        if (next.length === 0) {
          const fallback: WorkspaceTabItem = { id: "new", kind: "new", title: t("ws.newTab") };
          setActiveTabId(fallback.id);
          return [fallback];
        }
        if (activeTabId === tabId) {
          setActiveTabId(next[next.length - 1].id);
        }
        return next;
      });
    },
    [activeTabId, t],
  );

  // Nhận yêu cầu mở file từ clickable link trong khung Chat.
  const lastFileSeqRef = useRef<number>(0);
  useEffect(() => {
    if (!pendingOpenFile || pendingOpenFile.seq === lastFileSeqRef.current) return;
    lastFileSeqRef.current = pendingOpenFile.seq;
    openFileTab(pendingOpenFile.path, pendingOpenFile.startLine, pendingOpenFile.endLine);
  }, [pendingOpenFile, openFileTab]);

  // Nhận yêu cầu chuyển tab nhanh (vd bấm "View changes" hoặc "Xem thay đổi phiên" trong Chat).
  const lastTabSeqRef = useRef<number>(pendingTabSwitch?.seq ?? 0);
  useEffect(() => {
    if (!pendingTabSwitch) return;
    if (pendingTabSwitch.seq !== lastTabSeqRef.current) {
      lastTabSeqRef.current = pendingTabSwitch.seq;
      if (pendingTabSwitch.kind === "changes") {
        if (pendingTabSwitch.sessionFiles) {
          setPinnedSessionFiles(pendingTabSwitch.sessionFiles);
        } else {
          setPinnedSessionFiles(null);
        }
        if (pendingTabSwitch.changesScope) {
          setChangesScope(pendingTabSwitch.changesScope);
        }
      }
      openKindTab(pendingTabSwitch.kind);
    }
    onConsumePendingTab?.();
  }, [pendingTabSwitch, openKindTab, onConsumePendingTab]);

  // Cuộn tới dòng được highlight sau khi nạp xong nội dung file.
  const activeFileData =
    activeTab?.kind === "file" && activeTab.filePath ? fileCache[activeTab.filePath] : undefined;
  const activeMediaKind = useMemo(
    () =>
      activeTab?.kind === "file" && activeTab.filePath
        ? detectMediaPreviewKind(activeTab.filePath, activeFileData?.mimeType)
        : null,
    [activeTab?.kind, activeTab?.filePath, activeFileData?.mimeType],
  );
  const activeBlobKey =
    project && activeTab?.kind === "file" && activeTab.filePath
      ? `${project.id}:${activeTab.filePath}`
      : null;
  const activeBlobUrl = activeBlobKey ? fileBlobUrls[activeBlobKey] : undefined;
  const activeBlobError = activeBlobKey ? fileBlobErrors[activeBlobKey] : undefined;
  const isActiveMarkdown =
    activeTab?.kind === "file" &&
    Boolean(activeTab.filePath) &&
    isMarkdownFilePath(activeTab.filePath);
  const activeMdMode: "preview" | "source" =
    isActiveMarkdown && activeTab?.filePath
      ? (mdViewModes[activeTab.filePath] ?? "preview")
      : "source";
  const wantsMarkdownPreview =
    isActiveMarkdown &&
    activeMdMode === "preview" &&
    Boolean(activeFileData) &&
    !activeFileData?.isBinary;
  const wantsMediaPreview =
    Boolean(activeMediaKind) && !(activeMediaKind === "svg" && svgShowCode);

  const handleMdOpenFileLink = useCallback(
    (target: FileLinkTarget) => {
      if (!activeTab?.filePath) return;
      const resolved = resolveRelativePathFromFile(activeTab.filePath, target.path);
      if (resolved) {
        openFileTab(resolved, target.startLine, target.endLine);
      }
    },
    [activeTab?.filePath, openFileTab],
  );

  const handleMdResolveImageSrc = useCallback(
    async (rawSrc: string): Promise<string | null> => {
      if (!project || !activeTab?.filePath) return null;
      const withoutQuery = rawSrc.split(/[?#]/)[0] || "";
      let decoded = withoutQuery;
      try {
        decoded = decodeURIComponent(withoutQuery);
      } catch {
        // Giữ nguyên nếu decode lỗi.
      }
      const rel = resolveRelativePathFromFile(activeTab.filePath, decoded);
      if (!rel) return null;
      const norm = normalizeRelativeFilePath(rel, project.rootPath);
      const key = `${project.id}:${norm}`;
      const existing = fileBlobUrlsRef.current[key];
      if (existing) return existing;
      try {
        const url = await fetchProjectFileBlobUrl(project.id, norm);
        if (fileBlobUrlsRef.current[key]) {
          URL.revokeObjectURL(url);
          return fileBlobUrlsRef.current[key];
        }
        setFileBlobUrls((prev) => {
          if (prev[key]) {
            URL.revokeObjectURL(url);
            return prev;
          }
          return { ...prev, [key]: url };
        });
        return url;
      } catch {
        return null;
      }
    },
    [project, activeTab?.filePath],
  );

  useEffect(() => {
    setImageZoom100(false);
    setSvgShowCode(false);
  }, [activeTab?.filePath]);

  useEffect(() => {
    if (!project || activeTab?.kind !== "file" || !activeTab.filePath || !activeBlobKey) return;
    if (!wantsMediaPreview || !activeFileData) return;
    if (fileBlobUrlsRef.current[activeBlobKey]) return;

    let cancelled = false;
    setFileBlobLoadingKey(activeBlobKey);
    setFileBlobErrors((prev) => {
      if (!prev[activeBlobKey]) return prev;
      const next = { ...prev };
      delete next[activeBlobKey];
      return next;
    });
    fetchProjectFileBlobUrl(project.id, activeTab.filePath)
      .then((url) => {
        if (cancelled) {
          URL.revokeObjectURL(url);
          return;
        }
        setFileBlobUrls((prev) => {
          if (prev[activeBlobKey]) {
            URL.revokeObjectURL(url);
            return prev;
          }
          return { ...prev, [activeBlobKey]: url };
        });
      })
      .catch((e) => {
        if (cancelled) return;
        setFileBlobErrors((prev) => ({
          ...prev,
          [activeBlobKey]: (e as Error).message,
        }));
      })
      .finally(() => {
        if (!cancelled) {
          setFileBlobLoadingKey((cur) => (cur === activeBlobKey ? null : cur));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [project, activeTab?.kind, activeTab?.filePath, activeBlobKey, activeFileData, wantsMediaPreview]);

  const highlightedLines = useMemo(
    () =>
      activeFileData && !activeFileData.isBinary && !wantsMediaPreview && !wantsMarkdownPreview
        ? tokenizeCodeLines(activeFileData.content, activeTab?.filePath)
        : null,
    [activeFileData, activeTab?.filePath, wantsMediaPreview, wantsMarkdownPreview],
  );
  useEffect(() => {
    if (
      activeTab?.kind !== "file" ||
      !activeTab.startLine ||
      !activeFileData ||
      wantsMarkdownPreview
    ) {
      return;
    }
    const timer = window.setTimeout(() => {
      const targetEl = codeScrollRef.current?.querySelector(
        `[data-line-no="${activeTab.startLine}"]`,
      );
      if (targetEl instanceof HTMLElement) {
        targetEl.scrollIntoView({ block: "center", behavior: "smooth" });
      }
    }, 60);
    return () => window.clearTimeout(timer);
  }, [activeTab?.kind, activeTab?.filePath, activeTab?.startLine, activeFileData, wantsMarkdownPreview]);

  const handleAskAiSelection = useCallback(
    (sel: SelectionAskState) => {
      if (sel.filePath && onMentionFileRef) {
        const refSpec = formatFileRefSpec(sel.filePath, sel.startLine, sel.endLine);
        onMentionFileRef(refSpec);
        setSelectionAsk(null);
        window.getSelection()?.removeAllRanges();
        return;
      }
      const raw = sel.text.trim();
      if (!raw) return;
      const clipped = raw.length > 4000 ? `${raw.slice(0, 4000)}\n... [truncated]` : raw;
      const lang = codeFenceLangForPath(sel.filePath);
      const lineRange =
        sel.startLine !== undefined
          ? sel.endLine !== undefined && sel.endLine !== sel.startLine
            ? ` (L${sel.startLine}–L${sel.endLine})`
            : ` (L${sel.startLine})`
          : "";
      const pathLabel = sel.filePath ?? "file";
      const prompt = isVi
        ? `Giúp mình xem và giải thích đoạn code sau trong \`${pathLabel}\`${lineRange}:\n\`\`\`${lang}\n${clipped}\n\`\`\``
        : `Please review and explain this code snippet from \`${pathLabel}\`${lineRange}:\n\`\`\`${lang}\n${clipped}\n\`\`\``;
      onAskAi(prompt);
      setSelectionAsk(null);
      window.getSelection()?.removeAllRanges();
    },
    [isVi, onAskAi, onMentionFileRef],
  );

  // Xóa nút nổi Hỏi AI khi đổi tab/project, nhấn Escape hoặc bỏ chọn văn bản; Cmd/Ctrl+L gắn chip ngay.
  useEffect(() => {
    setSelectionAsk(null);
  }, [activeTabId, project?.id]);

  useEffect(() => {
    if (!selectionAsk) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        setSelectionAsk(null);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "l") {
        e.preventDefault();
        handleAskAiSelection(selectionAsk);
      }
    };
    const onSelectionChange = () => {
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || !sel.toString().trim()) {
        setSelectionAsk(null);
      }
    };
    window.addEventListener("keydown", onKey);
    document.addEventListener("selectionchange", onSelectionChange);
    return () => {
      window.removeEventListener("keydown", onKey);
      document.removeEventListener("selectionchange", onSelectionChange);
    };
  }, [selectionAsk, handleAskAiSelection]);

  const syncSelectionAsk = useCallback(
    (source: "file" | "diff", explicitFilePath?: string, explicitContainer?: HTMLElement | null) => {
      window.requestAnimationFrame(() => {
        const containerEl = explicitContainer ?? codeScrollRef.current;
        if (!containerEl) {
          setSelectionAsk(null);
          return;
        }
        const sel = window.getSelection();
        if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
          setSelectionAsk(null);
          return;
        }
        const text = sel.toString();
        if (text.trim().length < 2) {
          setSelectionAsk(null);
          return;
        }
        if (
          !sel.anchorNode ||
          !sel.focusNode ||
          !containerEl.contains(sel.anchorNode) ||
          !containerEl.contains(sel.focusNode)
        ) {
          setSelectionAsk(null);
          return;
        }
        const range = sel.getRangeAt(0);
        const rect = range.getBoundingClientRect();
        if (rect.width === 0 && rect.height === 0) {
          setSelectionAsk(null);
          return;
        }
        const cRect = containerEl.getBoundingClientRect();
        const preferTop = rect.top - 36;
        const top =
          preferTop >= cRect.top + 4
            ? preferTop
            : Math.min(cRect.bottom - 34, rect.bottom + 8);
        const padX = cRect.width > 130 ? 58 : 16;
        const left = Math.min(
          Math.max(cRect.left + padX, rect.left + rect.width / 2),
          cRect.right - padX,
        );

        const filePath =
          explicitFilePath ?? (activeTab?.kind === "file" ? activeTab.filePath : undefined);
        const aLine = findLineNoFromNode(range.startContainer);
        const bLine = findLineNoFromNode(range.endContainer);
        let startLine: number | undefined;
        let endLine: number | undefined;
        if (aLine !== undefined && bLine !== undefined) {
          startLine = Math.min(aLine, bLine);
          endLine = Math.max(aLine, bLine);
        } else {
          startLine = aLine ?? bLine;
          endLine = startLine;
        }

        setSelectionAsk({
          source,
          text,
          top,
          left,
          filePath,
          startLine,
          endLine,
        });
      });
    },
    [activeTab?.kind, activeTab?.filePath],
  );

  type VisibleTreeRow =
    | { kind: "entry"; entry: ProjectTreeEntry }
    | { kind: "empty"; key: string; depth: number }
    | { kind: "truncated"; key: string; depth: number };

  const visibleTreeRows = useMemo((): VisibleTreeRow[] => {
    const q = treeFilter.trim();
    if (q) {
      return treeSearchResults.map((entry) => ({ kind: "entry", entry }));
    }
    const rows: VisibleTreeRow[] = [];
    const appendDir = (dirKey: string, depth: number) => {
      const children = dirChildren[dirKey];
      if (!children) return;
      if (children.length === 0 && dirKey !== "") {
        rows.push({ kind: "empty", key: `empty:${dirKey}`, depth });
        return;
      }
      for (const entry of children) {
        rows.push({ kind: "entry", entry });
        if (entry.isDir && expandedDirs.has(entry.path)) {
          appendDir(entry.path, entry.depth + 1);
        }
      }
      if (dirTruncated[dirKey]) {
        rows.push({ kind: "truncated", key: `trunc:${dirKey}`, depth });
      }
    };
    appendDir("", 0);
    return rows;
  }, [treeFilter, treeSearchResults, dirChildren, expandedDirs, dirTruncated]);

  const homeMatches = homeSearchResults;

  const handleOpenInIde = async (
    target: "vscode" | "cursor" | "finder",
    filePath?: string,
    line?: number,
  ) => {
    if (!project) return;
    setOpenMenuOpen(false);
    try {
      const res = await hubApi.openProjectInIde(project.id, target, filePath, line);
      notify(res.message);
    } catch (e) {
      notify((e as Error).message);
    }
  };

  const activeSessionFiles = useMemo(() => {
    const raw = pinnedSessionFiles ?? sessionChangedFiles ?? [];
    return raw.map((p) => p.replace(/\\/g, "/"));
  }, [pinnedSessionFiles, sessionChangedFiles]);

  const activeSessionSet = useMemo(() => new Set(activeSessionFiles), [activeSessionFiles]);

  const sessionDiffFiles = useMemo(
    () => (gitDiff?.files ?? []).filter((f) => activeSessionSet.has(f.path.replace(/\\/g, "/"))),
    [gitDiff, activeSessionSet],
  );

  const effectiveChangesScope: "session" | "git" =
    changesScope === "session" && activeSessionFiles.length > 0 ? "session" : "git";

  const visibleDiffFiles = useMemo(
    () => (effectiveChangesScope === "session" ? sessionDiffFiles : gitDiff?.files ?? []),
    [effectiveChangesScope, sessionDiffFiles, gitDiff],
  );

  const visibleTotalAdded = useMemo(
    () => visibleDiffFiles.reduce((acc, f) => acc + f.added, 0),
    [visibleDiffFiles],
  );
  const visibleTotalDeleted = useMemo(
    () => visibleDiffFiles.reduce((acc, f) => acc + f.deleted, 0),
    [visibleDiffFiles],
  );

  const handleCommit = async () => {
    if (!project || committing) return;
    const msg = commitMsg.trim();
    if (!msg) {
      notify(t("ws.commitMsgRequired"));
      return;
    }
    setCommitting(true);
    try {
      const targetPaths =
        effectiveChangesScope === "session" && visibleDiffFiles.length > 0
          ? visibleDiffFiles.map((f) => f.path)
          : undefined;
      const res = await hubApi.commitProjectChanges(project.id, msg, targetPaths);
      notify(res.message);
      setCommitMsg("");
      await loadGitDiff(project.id);
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setCommitting(false);
    }
  };

  const handleDiscard = async (filePath: string) => {
    if (!project) return;
    try {
      const res = await hubApi.discardProjectChange(project.id, filePath);
      notify(res.message);
      setConfirmDiscardPath(null);
      await loadGitDiff(project.id);
      if (fileCache[filePath]) {
        void loadFile(project.id, filePath);
      }
    } catch (e) {
      notify((e as Error).message);
    }
  };

  const handleTreePromptSubmit = async () => {
    if (!project || !treePrompt || treePromptBusy) return;
    const rawName = treePrompt.value.trim();
    if (!rawName) return;
    setTreePromptBusy(true);
    try {
      if (treePrompt.mode === "rename" && treePrompt.targetPath) {
        const oldPath = treePrompt.targetPath;
        const res = await hubApi.renameProjectFile(project.id, oldPath, rawName);
        const newPath = res.path;
        setTabs((prev) =>
          prev.map((tab) => {
            if (tab.kind !== "file" || !tab.filePath) return tab;
            if (tab.filePath === oldPath) {
              return { ...tab, id: `file:${newPath}`, filePath: newPath, title: fileBasename(newPath) };
            }
            if (tab.filePath.startsWith(`${oldPath}/`)) {
              const updated = `${newPath}${tab.filePath.slice(oldPath.length)}`;
              return { ...tab, id: `file:${updated}`, filePath: updated, title: fileBasename(updated) };
            }
            return tab;
          }),
        );
        setActiveTabId((cur) => {
          if (cur === `file:${oldPath}`) return `file:${newPath}`;
          if (cur.startsWith(`file:${oldPath}/`)) {
            return `file:${newPath}${cur.slice(`file:${oldPath}`.length)}`;
          }
          return cur;
        });
        notify(res.message);
        await loadTree(project.id);
        await loadGitDiff(project.id);
      } else {
        const isDir = treePrompt.mode === "new-folder";
        const parentDir = treePrompt.parentDir;
        const res = await hubApi.createProjectFile(project.id, parentDir || null, rawName, isDir);
        if (parentDir) {
          setExpandedDirs((prev) => {
            const next = new Set(prev);
            next.add(parentDir);
            return next;
          });
        }
        await loadDir(project.id, parentDir);
        await loadGitDiff(project.id);
        notify(res.message);
        if (!isDir) {
          openFileTab(res.path);
        }
      }
      setTreePrompt(null);
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setTreePromptBusy(false);
    }
  };

  const handleDeleteTreeEntry = async (target: FileContextTarget) => {
    if (!project || target.isRoot) return;
    try {
      const res = await hubApi.deleteProjectFile(project.id, target.path);
      const removed = target.path;
      setTabs((prev) => {
        const next = prev.filter((tab) => {
          if (tab.kind !== "file" || !tab.filePath) return true;
          return tab.filePath !== removed && !tab.filePath.startsWith(`${removed}/`);
        });
        if (next.length === 0) {
          const fallback: WorkspaceTabItem = { id: "new", kind: "new", title: t("ws.newTab") };
          setActiveTabId(fallback.id);
          return [fallback];
        }
        setActiveTabId((cur) => {
          if (cur === `file:${removed}` || cur.startsWith(`file:${removed}/`)) {
            return next[next.length - 1].id;
          }
          return cur;
        });
        return next;
      });
      setFileCache((prev) => {
        const next = { ...prev };
        for (const k of Object.keys(next)) {
          if (k === removed || k.startsWith(`${removed}/`)) delete next[k];
        }
        return next;
      });
      setExpandedDirs((prev) => {
        const next = new Set(prev);
        for (const k of Array.from(next)) {
          if (k === removed || k.startsWith(`${removed}/`)) next.delete(k);
        }
        return next;
      });
      setDirChildren((prev) => {
        const next = { ...prev };
        for (const k of Object.keys(next)) {
          if (k === removed || k.startsWith(`${removed}/`)) delete next[k];
        }
        return next;
      });
      notify(res.message);
      await loadTree(project.id);
      await loadGitDiff(project.id);
    } catch (e) {
      notify((e as Error).message);
    }
  };

  const handleCopyEntryPath = (targetPath: string, absolute: boolean) => {
    if (!project) return;
    let text = targetPath;
    if (absolute) {
      const root = project.rootPath.replace(/\\/g, "/").replace(/\/+$/, "");
      text = targetPath && targetPath !== "." ? `${root}/${targetPath}` : root;
    }
    void navigator.clipboard.writeText(text).then(
      () => notify(isVi ? `Đã sao chép: ${text}` : `Copied: ${text}`),
      () => notify(isVi ? "Không thể sao chép đường dẫn." : "Failed to copy path."),
    );
  };

  const renderTabIcon = (tab: WorkspaceTabItem) => {
    if (tab.kind === "files") return <FolderOpen size={12} />;
    if (tab.kind === "changes") return <FileDiff size={12} />;
    if (tab.kind === "terminal") return <TerminalIcon size={12} />;
    if (tab.kind === "file") {
      return <FileTypeIcon name={tab.filePath || tab.title} size={13} />;
    }
    return <Plus size={12} />;
  };

  const displayTabTitle = (tab: WorkspaceTabItem): string => {
    if (tab.kind === "new") return t("ws.newTab");
    if (tab.kind === "files") return t("ws.files");
    if (tab.kind === "changes") return t("ws.changes");
    if (tab.kind === "terminal") return project?.name ?? tab.title ?? t("ws.terminal");
    return tab.title;
  };

  const hasNewTab = tabs.some((x) => x.kind === "new");
  const terminalTabs = tabs.filter((x) => x.kind === "terminal");
  const dirtyCount = gitDiff?.files.length ?? project?.dirtyCount ?? 0;
  const allDiffsExpanded = Boolean(
    visibleDiffFiles.length > 0 &&
      visibleDiffFiles.every((f) => expandedDiffs[f.path] === true),
  );

  return (
    <aside
      className={`ws-side-pane ${fullView ? "full-view" : ""}`}
      aria-label={t("ws.sidePaneAria")}
    >
      {/* Thanh tab trên cùng */}
      <div className="ws-tabbar">
        {fullView && (
          <div className="ws-full-crumb">
            {!threadListOpen && onToggleThreadList && (
              <button
                type="button"
                className="chat-icon-btn"
                title={t("assistant.chat.toggleThreads")}
                aria-label={t("assistant.chat.toggleThreads")}
                onClick={onToggleThreadList}
              >
                <PanelLeftOpen size={14} />
              </button>
            )}
            <button
              type="button"
              className="ws-full-back-btn"
              title={t("ws.exitFullView")}
              onClick={onToggleFullView}
            >
              <MessageSquare size={13} />
              <span>Chat</span>
            </button>
            <ChevronRight size={12} className="ws-full-sep" />
          </div>
        )}

        <div
          ref={tabbarScrollRef}
          className="ws-tabbar-scroll"
          onWheel={(e) => {
            const el = tabbarScrollRef.current;
            if (!el || el.scrollWidth <= el.clientWidth) return;
            if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
              el.scrollLeft += e.deltaY;
            }
          }}
        >
          {tabs.map((tab) => {
            const isActive = tab.id === activeTab?.id;
            return (
              <div
                key={tab.id}
                data-ws-tab-id={tab.id}
                className={`ws-tab ${isActive ? "active" : ""}`}
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={isActive}
                  className="ws-tab-btn"
                  onPointerDown={(e) => {
                    if (tab.kind === "file" && tab.filePath) {
                      onStartFileDrag?.(e, {
                        path: tab.filePath,
                        name: tab.title,
                        isDir: false,
                      });
                    }
                  }}
                  onClick={() => {
                    if (suppressClickAfterDragRef?.current) {
                      suppressClickAfterDragRef.current = false;
                      return;
                    }
                    setActiveTabId(tab.id);
                    if (project) {
                      if (tab.kind === "changes") void loadGitDiff(project.id);
                      if (tab.kind === "files") void loadTree(project.id);
                    }
                  }}
                >
                  <span className="ws-tab-icon">{renderTabIcon(tab)}</span>
                  <span className="ws-tab-title">{displayTabTitle(tab)}</span>
                  {tab.kind === "changes" && dirtyCount > 0 && (
                    <span className="ws-tab-badge">{dirtyCount}</span>
                  )}
                </button>
                {tabs.length > 1 && (
                  <button
                    type="button"
                    className="ws-tab-close"
                    aria-label={t("ws.closeTab")}
                    onClick={() => closeTab(tab.id)}
                  >
                    <X size={11} />
                  </button>
                )}
              </div>
            );
          })}
          {(!hasNewTab || activeTab?.kind === "terminal") && (
            <button
              type="button"
              className="ws-tab-add"
              title={activeTab?.kind === "terminal" ? (isVi ? "Mở thêm Terminal" : "New Terminal tab") : t("ws.newTab")}
              aria-label={activeTab?.kind === "terminal" ? (isVi ? "Mở thêm Terminal" : "New Terminal tab") : t("ws.newTab")}
              onClick={() => {
                if (activeTab?.kind === "terminal") openKindTab("terminal", true);
                else openKindTab("new");
              }}
            >
              <Plus size={13} />
            </button>
          )}
        </div>

        {fullView ? (
          <button
            type="button"
            className="ws-exit-full-btn"
            title={t("ws.exitFullView")}
            onClick={onToggleFullView}
          >
            <Minimize2 size={12} />
            <span>{t("ws.exitFullView")}</span>
          </button>
        ) : (
          <div className="ws-tabbar-actions">
            {onToggleFullView && (
              <button
                type="button"
                className="chat-icon-btn"
                title={t("ws.fullView")}
                aria-label={t("ws.fullView")}
                onClick={onToggleFullView}
              >
                <Maximize2 size={13} />
              </button>
            )}
            <button
              type="button"
              className="chat-icon-btn ws-pane-toggle-active"
              title={`${t("ws.hideTab")} (⌘\\)`}
              aria-label={t("ws.hideTab")}
              onClick={onClosePane}
            >
              <PanelRightClose size={14} />
            </button>
          </div>
        )}
      </div>

      {/* Nội dung chính */}
      <div className="ws-pane-body">
        {!project && activeTab?.kind === "new" ? (
          <div className="ws-home">
            <div className="ws-home-section-label">{t("ws.openQuick")}</div>
            <div className="ws-home-cards">
              <button
                type="button"
                className="ws-home-card"
                onClick={() => openKindTab("terminal")}
              >
                <TerminalIcon size={18} />
                <span>{t("ws.terminal")}</span>
              </button>
              <button
                type="button"
                className="ws-home-card"
                onClick={onAddProjectClick}
              >
                <FolderPlus size={18} />
                <span>{t("ws.addProject")}</span>
              </button>
            </div>
            {projects.length > 0 && (
              <div
                className="ws-empty-projects"
                style={{ justifyContent: "flex-start", marginTop: 4 }}
              >
                {projects.slice(0, 6).map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    className="ws-empty-proj-btn"
                    onClick={() => onSelectProject(p.id)}
                  >
                    <Folder size={13} />
                    <span>{p.name}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        ) : !project && activeTab?.kind !== "terminal" ? (
          <div className="ws-empty-state">
            <Folder size={24} className="ws-empty-icon" />
            <div className="ws-empty-title">{t("ws.noProjectTitle")}</div>
            <p className="ws-empty-desc">{t("ws.noProjectHint")}</p>
            {projects.length > 0 && (
              <div className="ws-empty-projects">
                {projects.slice(0, 6).map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    className="ws-empty-proj-btn"
                    onClick={() => onSelectProject(p.id)}
                  >
                    <Folder size={13} />
                    <span>{p.name}</span>
                  </button>
                ))}
              </div>
            )}
            <button type="button" className="btn primary" onClick={onAddProjectClick}>
              <FolderPlus size={14} />
              <span>{t("ws.addProject")}</span>
            </button>
          </div>
        ) : project && activeTab?.kind === "new" ? (
          <div className="ws-home">
            <div className="ws-home-proj-meta">
              <Folder size={13} />
              <strong>{project.name}</strong>
              {gitDiff?.branch && (
                <span className="ws-branch-chip">
                  <GitBranch size={11} />
                  {gitDiff.branch}
                </span>
              )}
            </div>

            <div className="ws-home-search">
              <Search size={14} className="ws-search-icon" />
              <input
                className="input ws-home-search-input"
                placeholder={t("ws.searchFilesPlaceholder")}
                value={homeQuery}
                onChange={(e) => setHomeQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && homeMatches.length > 0) {
                    openFileTab(homeMatches[0].path);
                    setHomeQuery("");
                  }
                }}
              />
            </div>

            {homeMatches.length > 0 && (
              <div className="ws-home-results">
                {homeMatches.map((entry) => (
                  <button
                    key={entry.path}
                    type="button"
                    className="ws-home-result-row"
                    onPointerDown={(e) => {
                      if (!entry.isDir) {
                        onStartFileDrag?.(e, {
                          path: entry.path,
                          name: entry.name,
                          isDir: false,
                        });
                      }
                    }}
                    onClick={() => {
                      if (suppressClickAfterDragRef?.current) {
                        suppressClickAfterDragRef.current = false;
                        return;
                      }
                      openFileTab(entry.path);
                      setHomeQuery("");
                    }}
                  >
                    <FileTypeIcon name={entry.name} size={13} />
                    <span className="ws-home-result-name">{entry.name}</span>
                    <span className="mono ws-home-result-path">{entry.path}</span>
                  </button>
                ))}
              </div>
            )}

            <div className="ws-home-section-label">{t("ws.openQuick")}</div>
            <div className="ws-home-cards">
              <button
                type="button"
                className="ws-home-card"
                onClick={() => openKindTab("terminal")}
              >
                <TerminalIcon size={18} />
                <span>{t("ws.terminal")}</span>
              </button>
              <button
                type="button"
                className="ws-home-card"
                onClick={() => openKindTab("files")}
              >
                <FolderOpen size={18} />
                <span>{t("ws.files")}</span>
              </button>
              <button
                type="button"
                className="ws-home-card"
                onClick={() => openKindTab("changes")}
              >
                <FileDiff size={18} />
                <span>
                  {t("ws.changes")}
                  {dirtyCount > 0 ? ` (${dirtyCount})` : ""}
                </span>
              </button>
            </div>
          </div>
        ) : project && activeTab?.kind === "files" ? (
          <div className="ws-files-view">
            <div className="ws-files-toolbar">
              <div className="ws-files-search-wrap">
                <Search size={13} className="ws-search-icon" />
                <input
                  className="input ws-files-filter"
                  placeholder={t("ws.filterFiles")}
                  value={treeFilter}
                  onChange={(e) => setTreeFilter(e.target.value)}
                />
              </div>
              <button
                type="button"
                className="chat-icon-btn"
                title={t("ws.refresh")}
                onClick={() => void loadTree(project.id)}
              >
                <RefreshCw size={13} className={treeLoading ? "chat-spin" : ""} />
              </button>
            </div>

            <div
              className="ws-files-root-label"
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                setFileCtxMenu({
                  target: { path: "", name: project.name, isDir: true, isRoot: true, expanded: true },
                  x: e.clientX,
                  y: e.clientY,
                });
              }}
            >
              <Folder size={12} />
              <span>{project.name}</span>
            </div>

            {treePrompt && (
              <form
                className="ws-tree-inline-prompt"
                onSubmit={(e) => {
                  e.preventDefault();
                  void handleTreePromptSubmit();
                }}
              >
                <span className="ws-tree-inline-prompt-label">
                  {treePrompt.mode === "rename"
                    ? isVi
                      ? "Đổi tên:"
                      : "Rename:"
                    : treePrompt.mode === "new-folder"
                      ? isVi
                        ? "Thư mục mới:"
                        : "New folder:"
                      : isVi
                        ? "Tệp mới:"
                        : "New file:"}
                </span>
                <input
                  ref={treePromptInputRef}
                  className="input mono ws-tree-inline-prompt-input"
                  value={treePrompt.value}
                  disabled={treePromptBusy}
                  placeholder={treePrompt.mode === "new-folder" ? "folder-name" : "file.ts"}
                  onChange={(e) =>
                    setTreePrompt((prev) => (prev ? { ...prev, value: e.target.value } : prev))
                  }
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      e.preventDefault();
                      setTreePrompt(null);
                    }
                  }}
                />
                <button
                  type="submit"
                  className="btn primary ws-tree-inline-prompt-btn"
                  disabled={treePromptBusy || !treePrompt.value.trim()}
                >
                  {isVi ? "Lưu" : "Save"}
                </button>
                <button
                  type="button"
                  className="btn ws-tree-inline-prompt-btn"
                  disabled={treePromptBusy}
                  onClick={() => setTreePrompt(null)}
                >
                  {t("common.cancel")}
                </button>
              </form>
            )}

            <div className="ws-tree-list">
              {(treeFilter.trim() ? treeSearchLoading : treeLoading && !dirChildren[""]) ? (
                <div className="chat-empty-hint">{t("common.loading")}</div>
              ) : visibleTreeRows.length === 0 ? (
                <div className="chat-empty-hint">{t("ws.noFilesMatch")}</div>
              ) : (
                visibleTreeRows.map((row) => {
                  if (row.kind === "empty") {
                    return (
                      <div
                        key={row.key}
                        className="ws-tree-empty-row"
                        style={{ paddingLeft: 16 + row.depth * 14 }}
                      >
                        {t("ws.emptyDir")}
                      </div>
                    );
                  }
                  if (row.kind === "truncated") {
                    return (
                      <div
                        key={row.key}
                        className="ws-tree-truncated"
                        style={{ paddingLeft: 16 + row.depth * 14 }}
                      >
                        {t("ws.treeTruncated")}
                      </div>
                    );
                  }
                  const entry = row.entry;
                  const isExpanded = entry.isDir && expandedDirs.has(entry.path);
                  const isDirLoading = entry.isDir && Boolean(loadingDirs[entry.path]);
                  const isSearchMode = treeFilter.trim().length > 0;
                  return (
                    <button
                      key={entry.path}
                      type="button"
                      className={`ws-tree-row ${entry.isDir ? "dir" : "file"}${entry.muted ? " muted" : ""}`}
                      style={{ paddingLeft: 10 + (isSearchMode ? 0 : entry.depth) * 14 }}
                      aria-expanded={entry.isDir ? isExpanded : undefined}
                      title={entry.path}
                      onPointerDown={(e) => {
                        onStartFileDrag?.(e, {
                          path: entry.path,
                          name: entry.name,
                          isDir: entry.isDir,
                        });
                      }}
                      onClick={() => {
                        if (suppressClickAfterDragRef?.current) {
                          suppressClickAfterDragRef.current = false;
                          return;
                        }
                        if (entry.isDir) toggleDirExpanded(entry.path);
                        else openFileTab(entry.path);
                      }}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                        setFileCtxMenu({
                          target: {
                            path: entry.path,
                            name: entry.name,
                            isDir: entry.isDir,
                            expanded: isExpanded,
                          },
                          x: e.clientX,
                          y: e.clientY,
                        });
                      }}
                    >
                      {entry.isDir ? (
                        <>
                          {isDirLoading ? (
                            <Loader2 size={12} className="ws-tree-chevron chat-spin" />
                          ) : isExpanded ? (
                            <ChevronDown size={12} className="ws-tree-chevron" />
                          ) : (
                            <ChevronRight size={12} className="ws-tree-chevron" />
                          )}
                          {isExpanded ? (
                            <FolderOpen size={13} className="ws-tree-icon dir" />
                          ) : (
                            <Folder size={13} className="ws-tree-icon dir" />
                          )}
                        </>
                      ) : (
                        <FileTypeIcon name={entry.name} size={14} className="ws-tree-icon" />
                      )}
                      <span className="ws-tree-name">{entry.name}</span>
                      {isSearchMode && entry.path !== entry.name && (
                        <span className="ws-tree-search-path mono">{entry.path}</span>
                      )}
                      {!entry.isDir && entry.sizeBytes > 0 && (
                        <span className="ws-tree-size mono">{formatSize(entry.sizeBytes)}</span>
                      )}
                    </button>
                  );
                })
              )}
            </div>
          </div>
        ) : project && activeTab?.kind === "file" && activeTab.filePath ? (
          <div className="ws-file-viewer">
            <div className="ws-file-head">
              <div className="ws-file-crumb mono" title={activeTab.filePath}>
                {shortenPath(activeTab.filePath)}
              </div>
              <div className="ws-file-actions">
                {isActiveMarkdown && activeFileData && !activeFileData.isBinary && activeTab.filePath && (
                  <div
                    className="ws-md-seg"
                    role="tablist"
                    aria-label={isVi ? "Chế độ xem tệp Markdown" : "Markdown view mode"}
                  >
                    <button
                      type="button"
                      role="tab"
                      aria-selected={activeMdMode === "preview"}
                      className={`ws-md-seg-btn${activeMdMode === "preview" ? " active" : ""}`}
                      title={isVi ? "Xem trước" : "Preview"}
                      onClick={() => {
                        const fp = activeTab.filePath!;
                        setMdViewModes((prev) => ({ ...prev, [fp]: "preview" }));
                        setMdAutoSourceHint((prev) => (prev?.filePath === fp ? null : prev));
                      }}
                    >
                      <Eye size={11} />
                      <span>{isVi ? "Xem trước" : "Preview"}</span>
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={activeMdMode === "source"}
                      className={`ws-md-seg-btn${activeMdMode === "source" ? " active" : ""}`}
                      title={isVi ? "Mã nguồn" : "Source"}
                      onClick={() => {
                        const fp = activeTab.filePath!;
                        setMdViewModes((prev) => ({ ...prev, [fp]: "source" }));
                      }}
                    >
                      <Code2 size={11} />
                      <span>{isVi ? "Mã nguồn" : "Source"}</span>
                    </button>
                  </div>
                )}
                <button
                  type="button"
                  className="btn ws-mini-btn"
                  title={t("ws.showChanges")}
                  onClick={() => openKindTab("changes")}
                >
                  <FileDiff size={12} />
                  <span className="ws-hide-narrow">{t("ws.showChanges")}</span>
                </button>
                <button
                  type="button"
                  className="chat-icon-btn"
                  title={t("ws.copyPath")}
                  onClick={() => {
                    const full = activeFileData?.absolutePath ?? activeTab.filePath ?? "";
                    void navigator.clipboard.writeText(full).catch(() => undefined);
                    setCopiedPath(true);
                    window.setTimeout(() => setCopiedPath(false), 1200);
                  }}
                >
                  {copiedPath ? <Check size={13} /> : <Copy size={13} />}
                </button>
                <div ref={openMenuRef} className="ws-open-anchor">
                  <button
                    type="button"
                    className="btn ws-mini-btn"
                    title={t("ws.openIde")}
                    onClick={() => setOpenMenuOpen((p) => !p)}
                  >
                    <ExternalLink size={12} />
                    <span className="ws-hide-narrow">{t("ws.openIde")}</span>
                    <ChevronDown size={11} />
                  </button>
                  {openMenuOpen && (
                    <div className="ws-open-menu">
                      <button
                        type="button"
                        onClick={() =>
                          void handleOpenInIde("vscode", activeTab.filePath, activeTab.startLine)
                        }
                      >
                        VS Code
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          void handleOpenInIde("cursor", activeTab.filePath, activeTab.startLine)
                        }
                      >
                        Cursor
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleOpenInIde("finder", activeTab.filePath)}
                      >
                        {typeof navigator !== "undefined" && /Win/i.test(navigator.platform || navigator.userAgent)
                          ? "Explorer"
                          : typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent)
                            ? "Finder"
                            : "Files"}
                      </button>
                    </div>
                  )}
                </div>
              </div>
            </div>

            {fileLoadingPath === activeTab.filePath && !activeFileData ? (
              <div className="chat-empty-hint">
                <Loader2 size={14} className="chat-spin" /> {t("common.loading")}
              </div>
            ) : fileErrors[activeTab.filePath] ? (
              <div className="ws-error-box">
                <AlertCircle size={15} />
                <span>{fileErrors[activeTab.filePath]}</span>
              </div>
            ) : activeFileData && wantsMediaPreview && activeMediaKind ? (
              <div className="ws-media-preview-wrap">
                {fileBlobLoadingKey === activeBlobKey && !activeBlobUrl ? (
                  <div className="ws-binary-fallback">
                    <Loader2 size={16} className="chat-spin" />
                    <span>{t("common.loading")}</span>
                  </div>
                ) : activeBlobError ? (
                  <div className="ws-error-box">
                    <AlertCircle size={15} />
                    <span>{activeBlobError}</span>
                  </div>
                ) : !activeBlobUrl ? (
                  <div className="ws-binary-fallback">
                    <Loader2 size={16} className="chat-spin" />
                  </div>
                ) : activeMediaKind === "image" || activeMediaKind === "svg" ? (
                  <>
                    <div className="ws-media-preview-stage">
                      <div className={`ws-image-canvas ${imageZoom100 ? "zoom-100" : ""}`}>
                        <img
                          src={activeBlobUrl}
                          alt={activeFileData.fileName}
                          className={`ws-image-preview ${imageZoom100 ? "zoom-100" : "fit"}`}
                          onLoad={(e) => {
                            const img = e.currentTarget;
                            if (activeBlobKey && img.naturalWidth > 0) {
                              setImageMeta((prev) => ({
                                ...prev,
                                [activeBlobKey]: { w: img.naturalWidth, h: img.naturalHeight },
                              }));
                            }
                          }}
                          onClick={() => setImageZoom100((p) => !p)}
                        />
                      </div>
                    </div>
                    <div className="ws-media-meta-bar">
                      <div className="ws-media-meta-left mono">
                        {activeBlobKey && imageMeta[activeBlobKey] && (
                          <span>
                            {imageMeta[activeBlobKey].w} × {imageMeta[activeBlobKey].h}
                          </span>
                        )}
                        <span>{formatSize(activeFileData.sizeBytes)}</span>
                        <span>{fileExtBadge(activeTab.filePath)}</span>
                      </div>
                      <div className="ws-media-meta-actions">
                        {activeMediaKind === "svg" && (
                          <button
                            type="button"
                            className="btn ws-mini-btn"
                            onClick={() => setSvgShowCode(true)}
                          >
                            <Code2 size={12} />
                            <span>{t("ws.viewCode")}</span>
                          </button>
                        )}
                        <button
                          type="button"
                          className="btn ws-mini-btn"
                          onClick={() => setImageZoom100((p) => !p)}
                        >
                          {imageZoom100 ? <ZoomOut size={12} /> : <ZoomIn size={12} />}
                          <span>{imageZoom100 ? t("ws.fitView") : t("ws.actualSize")}</span>
                        </button>
                      </div>
                    </div>
                  </>
                ) : activeMediaKind === "audio" ? (
                  <div className="ws-media-preview-stage">
                    <div className="ws-audio-card">
                      <div className="ws-audio-title mono">{activeFileData.fileName}</div>
                      <audio controls src={activeBlobUrl} />
                      <div className="mono" style={{ fontSize: 11, color: "var(--text-tertiary)" }}>
                        {formatSize(activeFileData.sizeBytes)} · {fileExtBadge(activeTab.filePath)}
                      </div>
                    </div>
                  </div>
                ) : activeMediaKind === "video" ? (
                  <>
                    <div className="ws-media-preview-stage">
                      <video controls src={activeBlobUrl} className="ws-video-player" />
                    </div>
                    <div className="ws-media-meta-bar">
                      <div className="ws-media-meta-left mono">
                        <span>{formatSize(activeFileData.sizeBytes)}</span>
                        <span>{fileExtBadge(activeTab.filePath)}</span>
                      </div>
                    </div>
                  </>
                ) : (
                  <iframe
                    src={activeBlobUrl}
                    title={activeFileData.fileName}
                    className="ws-pdf-frame"
                  />
                )}
              </div>
            ) : activeFileData?.isBinary ? (
              <div className="ws-binary-fallback">
                <div>
                  {t("ws.binaryFile")} ({formatSize(activeFileData.sizeBytes)})
                </div>
                <button
                  type="button"
                  className="btn ws-mini-btn"
                  onClick={() => void handleOpenInIde("finder", activeTab.filePath)}
                >
                  <ExternalLink size={12} />
                  <span>
                    {typeof navigator !== "undefined" && /Win/i.test(navigator.platform || navigator.userAgent)
                      ? t("ws.openInFinder").replace(/Finder/g, "Explorer")
                      : t("ws.openInFinder")}
                  </span>
                </button>
              </div>
            ) : activeFileData && wantsMarkdownPreview ? (
              <div
                ref={mdPreviewScrollRef}
                className="ws-md-preview-scroll"
                onMouseUp={() =>
                  syncSelectionAsk("file", activeTab.filePath, mdPreviewScrollRef.current)
                }
                onKeyUp={() =>
                  syncSelectionAsk("file", activeTab.filePath, mdPreviewScrollRef.current)
                }
                onScroll={() => setSelectionAsk(null)}
              >
                {activeFileData.truncated && (
                  <div className="ws-truncated-banner" style={{ margin: "0 0 12px" }}>
                    {t("ws.fileTruncated")}
                  </div>
                )}
                <MarkdownView
                  content={activeFileData.content}
                  showFrontmatter
                  onOpenFileLink={handleMdOpenFileLink}
                  resolveImageSrc={handleMdResolveImageSrc}
                />
              </div>
            ) : activeFileData ? (
              <>
                {isActiveMarkdown &&
                  activeMdMode === "source" &&
                  mdAutoSourceHint?.filePath === activeTab.filePath && (
                    <div className="ws-auto-source-banner">
                      <span>
                        {isVi
                          ? `Đã tự chuyển sang Mã nguồn để cuộn & đánh dấu dòng L${mdAutoSourceHint.startLine}${
                              mdAutoSourceHint.endLine &&
                              mdAutoSourceHint.endLine !== mdAutoSourceHint.startLine
                                ? `–L${mdAutoSourceHint.endLine}`
                                : ""
                            } từ liên kết Chat.`
                          : `Switched to Source view to jump to L${mdAutoSourceHint.startLine}${
                              mdAutoSourceHint.endLine &&
                              mdAutoSourceHint.endLine !== mdAutoSourceHint.startLine
                                ? `–L${mdAutoSourceHint.endLine}`
                                : ""
                            } from Chat link.`}
                      </span>
                      <button
                        type="button"
                        className="ws-auto-source-close"
                        aria-label={isVi ? "Đóng" : "Dismiss"}
                        onClick={() => setMdAutoSourceHint(null)}
                      >
                        <X size={12} />
                      </button>
                    </div>
                  )}
                <div
                  ref={codeScrollRef}
                  className="ws-code-scroll mono"
                  onMouseUp={() => syncSelectionAsk("file")}
                  onKeyUp={() => syncSelectionAsk("file")}
                  onScroll={() => setSelectionAsk(null)}
                >
                  {activeMediaKind === "svg" && svgShowCode && (
                    <div className="ws-media-meta-bar" style={{ borderTop: "none", borderBottom: "1px solid var(--border)" }}>
                      <span className="mono">SVG</span>
                      <button
                        type="button"
                        className="btn ws-mini-btn"
                        onClick={() => setSvgShowCode(false)}
                      >
                        <Eye size={12} />
                        <span>{t("ws.viewPreview")}</span>
                      </button>
                    </div>
                  )}
                  {activeFileData.truncated && (
                    <div className="ws-truncated-banner">{t("ws.fileTruncated")}</div>
                  )}
                  {activeFileData.content.split(/\r?\n/).map((line, idx) => {
                    const lineNo = idx + 1;
                    const hlStart = activeTab.startLine ?? 0;
                    const hlEnd = activeTab.endLine ?? hlStart;
                    const isHighlighted = hlStart > 0 && lineNo >= hlStart && lineNo <= hlEnd;
                    return (
                      <div
                        key={lineNo}
                        data-line-no={lineNo}
                        className={`ws-code-line ${isHighlighted ? "highlight" : ""}`}
                      >
                        <span className="ws-line-no">{lineNo}</span>
                        <span className="ws-line-text">
                          {highlightedLines && highlightedLines[idx]
                            ? renderHighlightedLine(highlightedLines[idx], lineNo)
                            : line || " "}
                        </span>
                      </div>
                    );
                  })}
                </div>
              </>
            ) : null}
          </div>
        ) : project && activeTab?.kind === "changes" ? (
          <div className="ws-changes-view">
            <div className="ws-changes-head">
              <div className="row" style={{ gap: 8, flexWrap: "nowrap" }}>
                <span className="ws-changes-label">
                  {effectiveChangesScope === "session"
                    ? `${t("ws.scopeSession")}${visibleDiffFiles.length > 0 ? ` (${visibleDiffFiles.length})` : ""}`
                    : `${t("ws.uncommitted")}${gitDiff?.isGitRepo && gitDiff.files.length > 0 ? ` (${gitDiff.files.length})` : ""}`}
                </span>
                {gitDiff?.isGitRepo && (
                  <span className="ws-diff-stats mono">
                    <span className="add">+{visibleTotalAdded}</span>
                    <span className="del">-{visibleTotalDeleted}</span>
                  </span>
                )}
              </div>
              <div className="ws-changes-head-actions">
                {gitDiff?.isGitRepo && visibleDiffFiles.length > 0 && (
                  <button
                    type="button"
                    className="chat-icon-btn"
                    title={allDiffsExpanded ? t("ws.collapseAll") : t("ws.expandAll")}
                    aria-label={allDiffsExpanded ? t("ws.collapseAll") : t("ws.expandAll")}
                    onClick={() => {
                      const target = !allDiffsExpanded;
                      setExpandedDiffs((prev) => {
                        const next = { ...prev };
                        for (const f of visibleDiffFiles) {
                          next[f.path] = target;
                        }
                        return next;
                      });
                    }}
                  >
                    {allDiffsExpanded ? (
                      <ChevronsDownUp size={13} />
                    ) : (
                      <ChevronsUpDown size={13} />
                    )}
                  </button>
                )}
                <button
                  type="button"
                  className="chat-icon-btn"
                  title={t("ws.refresh")}
                  onClick={() => void loadGitDiff(project.id)}
                >
                  <RefreshCw size={13} className={gitLoading ? "chat-spin" : ""} />
                </button>
              </div>
            </div>

            {gitDiff?.isGitRepo && activeSessionFiles.length > 0 && (
              <div className="ws-changes-scope-tabs" role="tablist">
                <button
                  type="button"
                  role="tab"
                  aria-selected={effectiveChangesScope === "session"}
                  className={`ws-scope-pill${effectiveChangesScope === "session" ? " active" : ""}`}
                  onClick={() => setChangesScope("session")}
                >
                  <span>{t("ws.scopeSession")}</span>
                  <span className="mono">{sessionDiffFiles.length}</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={effectiveChangesScope === "git"}
                  className={`ws-scope-pill${effectiveChangesScope === "git" ? " active" : ""}`}
                  onClick={() => setChangesScope("git")}
                >
                  <span>{t("ws.scopeGit")}</span>
                  <span className="mono">{gitDiff.files.length}</span>
                </button>
              </div>
            )}

            {gitDiff?.isGitRepo && visibleDiffFiles.length > 0 && (
              <div className="ws-commit-bar">
                <input
                  className="input ws-commit-input"
                  placeholder={t("ws.commitPlaceholder")}
                  value={commitMsg}
                  onChange={(e) => setCommitMsg(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.shiftKey) {
                      e.preventDefault();
                      void handleCommit();
                    }
                  }}
                />
                <button
                  type="button"
                  className="btn primary ws-commit-btn"
                  disabled={committing || !commitMsg.trim()}
                  onClick={() => void handleCommit()}
                >
                  {committing ? <Loader2 size={13} className="chat-spin" /> : null}
                  <span>
                    {effectiveChangesScope === "session"
                      ? t("ws.commitSessionBtn").replace("{n}", String(visibleDiffFiles.length))
                      : t("ws.commitBtn")}
                  </span>
                </button>
              </div>
            )}

            <div className="ws-changes-list" onScroll={() => setSelectionAsk(null)}>
              {gitLoading && !gitDiff ? (
                <div className="chat-empty-hint">{t("common.loading")}</div>
              ) : gitDiff && !gitDiff.isGitRepo ? (
                <div className="chat-empty-hint">{t("ws.notGitRepo")}</div>
              ) : !gitDiff || visibleDiffFiles.length === 0 ? (
                <div className="chat-empty-hint">
                  {effectiveChangesScope === "session"
                    ? t("ws.noSessionChanges")
                    : t("ws.noChanges")}
                </div>
              ) : (
                visibleDiffFiles.map((f) => {
                  const isOpen = expandedDiffs[f.path] === true;
                  const confirming = confirmDiscardPath === f.path;
                  const isFromSession =
                    effectiveChangesScope === "git" &&
                    activeSessionSet.has(f.path.replace(/\\/g, "/"));
                  return (
                    <div
                      key={f.path}
                      className={`ws-diff-card ${isOpen ? "" : "collapsed"}`}
                    >
                      <div
                        className="ws-diff-card-head"
                        onClick={() =>
                          setExpandedDiffs((prev) => ({ ...prev, [f.path]: !isOpen }))
                        }
                      >
                        <div className="ws-diff-file-info">
                          {isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                          <span className={`ws-git-badge st-${f.status === "?" ? "u" : f.status.toLowerCase()}`}>
                            {f.status}
                          </span>
                          <FileTypeIcon name={f.path} size={13} />
                          <span className="ws-diff-file-path mono" title={f.path}>
                            {f.path}
                          </span>
                          {isFromSession && (
                            <span className="ws-session-badge">{t("ws.sessionBadge")}</span>
                          )}
                        </div>
                        <div className="ws-diff-card-actions" onClick={(e) => e.stopPropagation()}>
                          <span className="ws-diff-stats mono">
                            <span className="add">+{f.added}</span>
                            <span className="del">-{f.deleted}</span>
                          </span>
                          <button
                            type="button"
                            className="chat-icon-btn"
                            title={t("ws.openFile")}
                            onClick={() => openFileTab(f.path)}
                          >
                            <FileCode2 size={12} />
                          </button>
                          {confirming ? (
                            <button
                              type="button"
                              className="btn danger ws-mini-btn"
                              onClick={() => void handleDiscard(f.path)}
                            >
                              {t("ws.confirmDiscard")}
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="chat-icon-btn"
                              title={t("ws.discard")}
                              onClick={() => setConfirmDiscardPath(f.path)}
                            >
                              <RotateCcw size={12} />
                            </button>
                          )}
                        </div>
                      </div>
                      {isOpen && (
                        <DiffBlock
                          file={f}
                          onOpenFile={() => openFileTab(f.path)}
                          onSelectionEvent={(el) => syncSelectionAsk("diff", f.path, el)}
                        />
                      )}
                    </div>
                  );
                })
              )}
            </div>
          </div>
        ) : null}

        {terminalTabs.map((tTab) => {
          const isTermActive = activeTab?.id === tTab.id;
          return (
            <div
              key={tTab.id}
              className="ws-terminal-host"
              style={{ display: isTermActive ? "flex" : "none" }}
            >
              <PtyTerminalView
                projectId={project?.id ?? "default"}
                projectName={project?.name}
                rootPath={project?.rootPath}
                active={isTermActive}
                onAskAi={onAskAi}
              />
            </div>
          );
        })}
      </div>

      {selectionAsk && (
        <button
          type="button"
          className="ws-selection-ask-pill"
          style={{ top: selectionAsk.top, left: selectionAsk.left }}
          title={
            typeof navigator !== "undefined" &&
            /Mac/i.test(navigator.platform || navigator.userAgent)
              ? `${t("ws.askAiSelection")} (⌘L)`
              : `${t("ws.askAiSelection")} (Ctrl+L)`
          }
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => handleAskAiSelection(selectionAsk)}
        >
          <Sparkles size={12} />
          <span>{t("ws.askAiSelection")}</span>
          {selectionAsk.startLine !== undefined && (
            <span className="ws-selection-ask-lines mono">
              {selectionAsk.endLine !== undefined &&
              selectionAsk.endLine !== selectionAsk.startLine
                ? `L${selectionAsk.startLine}–L${selectionAsk.endLine}`
                : `L${selectionAsk.startLine}`}
            </span>
          )}
        </button>
      )}

      {fileCtxMenu && project && (
        <FileContextMenu
          target={fileCtxMenu.target}
          x={fileCtxMenu.x}
          y={fileCtxMenu.y}
          isVi={isVi}
          onClose={() => setFileCtxMenu(null)}
          onOpen={(tgt) => {
            if (tgt.isDir) toggleDirExpanded(tgt.path);
            else openFileTab(tgt.path);
          }}
          onNewFile={(parentDir) =>
            setTreePrompt({ mode: "new-file", parentDir, value: "" })
          }
          onNewFolder={(parentDir) =>
            setTreePrompt({ mode: "new-folder", parentDir, value: "" })
          }
          onOpenIde={(ide, targetPath) => {
            void hubApi
              .openProjectInIde(project.id, ide, targetPath || undefined)
              .then((res) => notify(res.message))
              .catch((e) => notify((e as Error).message));
          }}
          onCopyPath={handleCopyEntryPath}
          onAskAi={(tgt) => {
            if (!tgt.isDir && !tgt.isRoot && onMentionFileRef) {
              onMentionFileRef(tgt.path);
              return;
            }
            const label = tgt.isRoot ? project.name : tgt.path;
            const prompt = isVi
              ? `Giúp mình xem và giải thích ${tgt.isDir ? "thư mục" : "tệp"} \`${label}\` nhé.`
              : `Please inspect and explain the ${tgt.isDir ? "folder" : "file"} \`${label}\`.`;
            onAskAi(prompt);
          }}
          onRename={(tgt) =>
            setTreePrompt({
              mode: "rename",
              parentDir: "",
              targetPath: tgt.path,
              value: tgt.name,
            })
          }
          onDelete={(tgt) => void handleDeleteTreeEntry(tgt)}
        />
      )}
    </aside>
  );
}
