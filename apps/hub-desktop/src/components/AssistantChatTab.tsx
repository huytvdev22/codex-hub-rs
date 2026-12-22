import {
  ClipboardEvent,
  DragEvent,
  KeyboardEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Clock,
  FileText,
  ImagePlus,
  MessageSquarePlus,
  Pencil,
  Pin,
  PinOff,
  Search,
  Send,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Square,
  Trash2,
  Wrench,
  X,
} from "lucide-react";
import {
  AssistantMessageItem,
  AssistantThread,
  ChatAttachmentItem,
  DesktopImageInput,
  fetchAssistantMediaBlobUrl,
  hubApi,
  ModelItem,
  SkillsSnapshot,
  streamAssistantChat,
  ToolExecutionEventItem,
} from "../lib/api";
import { useI18n } from "../lib/i18n";
import { MarkdownView } from "./MarkdownView";

type SourceFilter = "all" | "desktop" | "telegram" | "cron";

const SLASH_COMMANDS = [
  { cmd: "/new", hintVi: "Tạo hội thoại Desktop mới", hintEn: "Start a new Desktop conversation" },
  { cmd: "/remember ", hintVi: "Lưu nhanh ghi chú vào notes.md", hintEn: "Quickly save a note to notes.md" },
  { cmd: "/skills", hintVi: "Mở danh sách chọn Skill", hintEn: "Open Skills picker" },
  { cmd: "/memory", hintVi: "Chuyển sang tab Bộ nhớ", hintEn: "Switch to Memory tab" },
  { cmd: "/cron", hintVi: "Chuyển sang tab Lịch chạy", hintEn: "Switch to Schedules tab" },
];

const MAX_IMAGES = 4;
const MAX_IMAGE_BYTES = 8 * 1024 * 1024;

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

function parseToolSummary(raw?: string | null): ToolExecutionEventItem[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      return parsed.filter(
        (x): x is ToolExecutionEventItem =>
          typeof x === "object" && x !== null && typeof x.toolName === "string",
      );
    }
  } catch {
    // Có thể là tóm tắt chuỗi cũ không phải JSON.
  }
  return [];
}

function MediaAttachment({
  att,
  onPreview,
}: {
  att: ChatAttachmentItem;
  onPreview: (url: string, name: string) => void;
}) {
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const isImage = att.kind === "image" || att.mimeType?.startsWith("image/");

  useEffect(() => {
    if (!isImage) return;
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
  }, [att.relativePath, isImage]);

  if (!isImage) {
    return (
      <div className="chat-file-chip">
        <FileText size={14} />
        <span className="mono">{att.fileName}</span>
        {att.sizeBytes > 0 && <span className="chat-muted">{formatBytes(att.sizeBytes)}</span>}
      </div>
    );
  }

  if (failed) {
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
      className="chat-img-thumb-btn"
      onClick={() => blobUrl && onPreview(blobUrl, att.fileName)}
      title={att.caption ?? att.fileName}
    >
      {blobUrl ? (
        <img src={blobUrl} alt={att.caption ?? att.fileName} className="chat-img-thumb" />
      ) : (
        <div className="chat-img-skeleton" />
      )}
    </button>
  );
}

function ToolCallsCard({
  tools,
  defaultOpen = false,
}: {
  tools: ToolExecutionEventItem[];
  defaultOpen?: boolean;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(defaultOpen);
  if (tools.length === 0) return null;

  return (
    <div className="chat-tools-card">
      <button
        type="button"
        className="chat-tools-toggle"
        onClick={() => setOpen((prev) => !prev)}
      >
        {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
        <Wrench size={12} />
        <span>{t("assistant.chat.toolsUsed").replace("{n}", String(tools.length))}</span>
      </button>
      {open && (
        <div className="chat-tools-list">
          {tools.map((ev, idx) => (
            <div key={`${ev.step}-${ev.toolName}-${idx}`} className="chat-tool-row">
              <span className={`badge ${ev.ok ? "ready" : "error"}`}>
                {ev.ok ? "OK" : "ERR"}
              </span>
              <span className="mono chat-tool-name">{ev.toolName}</span>
              <span className="chat-tool-summary">{ev.summary}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export function AssistantChatTab({
  models,
  defaultModel,
  defaultReasoningEffort,
  securityFullAccess,
  initialThreadId,
  onConsumeInitialThread,
  onJumpTab,
  notify,
}: {
  models: ModelItem[];
  defaultModel: string;
  defaultReasoningEffort: string | null;
  securityFullAccess: boolean;
  initialThreadId?: string | null;
  onConsumeInitialThread?: () => void;
  onJumpTab?: (tab: "chat" | "memory" | "schedules" | "settings") => void;
  notify: (msg: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";

  const [threads, setThreads] = useState<AssistantThread[]>([]);
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>("all");
  const [searchInput, setSearchInput] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [activeThreadId, setActiveThreadId] = useState<string | null>(null);
  const [messages, setMessages] = useState<AssistantMessageItem[]>([]);
  const [loadingMessages, setLoadingMessages] = useState(false);

  const [editingThreadId, setEditingThreadId] = useState<string | null>(null);
  const [editingTitle, setEditingTitle] = useState("");
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const [selectedModel, setSelectedModel] = useState(defaultModel || "gemini/auto");
  const [selectedEffort, setSelectedEffort] = useState(defaultReasoningEffort || "");
  const [skillsSnap, setSkillsSnap] = useState<SkillsSnapshot | null>(null);
  const [skillsPopoverOpen, setSkillsPopoverOpen] = useState(false);
  const [selectedSkills, setSelectedSkills] = useState<string[]>([]);

  const [composerText, setComposerText] = useState("");
  const [pendingImages, setPendingImages] = useState<DesktopImageInput[]>([]);
  const [isDragging, setIsDragging] = useState(false);

  const [sending, setSending] = useState(false);
  const [activeTurnId, setActiveTurnId] = useState<string | null>(null);
  const [livePhase, setLivePhase] = useState("");
  const [liveTool, setLiveTool] = useState("");
  const [liveTools, setLiveTools] = useState<ToolExecutionEventItem[]>([]);
  const [liveAttachments, setLiveAttachments] = useState<ChatAttachmentItem[]>([]);
  const [elapsedSec, setElapsedSec] = useState(0);
  const abortRef = useRef<AbortController | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const scrollEndRef = useRef<HTMLDivElement | null>(null);
  const skillsRef = useRef<HTMLDivElement | null>(null);

  const [lightbox, setLightbox] = useState<{ url: string; name: string } | null>(null);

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

  // Đóng popover Skills khi click ra ngoài.
  useEffect(() => {
    if (!skillsPopoverOpen) return;
    const onClick = (e: MouseEvent) => {
      if (skillsRef.current && !skillsRef.current.contains(e.target as Node)) {
        setSkillsPopoverOpen(false);
      }
    };
    document.addEventListener("mousedown", onClick);
    return () => document.removeEventListener("mousedown", onClick);
  }, [skillsPopoverOpen]);

  const loadThreads = useCallback(async () => {
    try {
      const res = await hubApi.listAssistantThreads({
        source: sourceFilter,
        q: debouncedQuery || undefined,
        limit: 100,
      });
      setThreads(res.data);
      return res.data;
    } catch {
      return [];
    }
  }, [sourceFilter, debouncedQuery]);

  const loadMessages = useCallback(async (threadId: string) => {
    setLoadingMessages(true);
    try {
      const res = await hubApi.listAssistantMessages(threadId, undefined, 100);
      setMessages(res.data);
    } catch (e) {
      notify(t("assistant.chat.loadMsgErr").replace("{e}", (e as Error).message));
    } finally {
      setLoadingMessages(false);
    }
  }, [notify, t]);

  useEffect(() => {
    void loadThreads();
  }, [loadThreads]);

  useEffect(() => {
    void hubApi
      .listSkills()
      .then((snap) => setSkillsSnap(snap))
      .catch(() => undefined);
  }, []);

  // Deep-link từ tab Lịch chạy (mở `assistant:cron:<id>`).
  useEffect(() => {
    if (!initialThreadId) return;
    setSourceFilter("all");
    setActiveThreadId(initialThreadId);
    onConsumeInitialThread?.();
  }, [initialThreadId, onConsumeInitialThread]);

  // Tải tin nhắn khi đổi thread.
  useEffect(() => {
    if (!activeThreadId) {
      setMessages([]);
      return;
    }
    void loadMessages(activeThreadId);
    const found = threads.find((th) => th.threadId === activeThreadId);
    if (found) {
      if (found.lastModel) setSelectedModel(found.lastModel);
      setSelectedEffort(found.reasoningEffort ?? "");
    }
  }, [activeThreadId, loadMessages]);

  // Đếm giây live khi đang gửi.
  useEffect(() => {
    if (!sending) {
      setElapsedSec(0);
      return;
    }
    const startedAt = Date.now();
    const id = window.setInterval(() => {
      setElapsedSec(Math.floor((Date.now() - startedAt) / 1000));
    }, 500);
    return () => window.clearInterval(id);
  }, [sending]);

  // Tự cuộn xuống cuối khi có tin mới.
  useEffect(() => {
    scrollEndRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [messages.length, sending, liveTools.length]);

  const activeThread = useMemo(
    () => threads.find((th) => th.threadId === activeThreadId) ?? null,
    [threads, activeThreadId],
  );

  const modelOptions = useMemo(() => {
    const map = new Map<string, string>();
    for (const m of models) {
      if (!m.enabled) continue;
      map.set(m.id, `${m.display_name} (${m.id})`);
    }
    if (selectedModel && !map.has(selectedModel)) {
      map.set(selectedModel, selectedModel);
    }
    return Array.from(map.entries()).map(([id, label]) => ({ id, label }));
  }, [models, selectedModel]);

  const enabledSkills = useMemo(
    () => (skillsSnap?.skills ?? []).filter((s) => s.enabled),
    [skillsSnap],
  );

  const createNewThread = async (): Promise<string | null> => {
    try {
      const created = await hubApi.createAssistantThread({
        model: selectedModel || defaultModel || "gemini/auto",
        reasoningEffort: selectedEffort || null,
      });
      await loadThreads();
      setActiveThreadId(created.threadId);
      setMessages([]);
      return created.threadId;
    } catch (e) {
      notify(t("assistant.chat.sendErr").replace("{e}", (e as Error).message));
      return null;
    }
  };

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

  const handleDrop = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setIsDragging(false);
    if (e.dataTransfer?.files?.length) {
      void addImageFiles(e.dataTransfer.files);
    }
  };

  const handleStop = async () => {
    abortRef.current?.abort();
    if (activeTurnId) {
      await hubApi.stopAssistantChat(activeTurnId).catch(() => undefined);
    }
    setSending(false);
    setLivePhase("");
    setLiveTool("");
    setActiveTurnId(null);
  };

  const handleSend = async (overrideText?: string) => {
    if (sending) return;
    const raw = (overrideText ?? composerText).trim();
    if (!raw && pendingImages.length === 0) return;

    // Xử lý slash command nội bộ không tốn lượt Web AI.
    if (raw === "/new") {
      setComposerText("");
      await createNewThread();
      return;
    }
    if (raw === "/memory") {
      setComposerText("");
      onJumpTab?.("memory");
      return;
    }
    if (raw === "/cron") {
      setComposerText("");
      onJumpTab?.("schedules");
      return;
    }
    if (raw === "/skills") {
      setComposerText("");
      setSkillsPopoverOpen(true);
      return;
    }
    if (raw.startsWith("/remember ")) {
      const note = raw.slice("/remember ".length).trim();
      if (!note) return;
      setComposerText("");
      try {
        const res = await hubApi.rememberAssistantNote(note);
        notify(res.message || t("assistant.chat.rememberOk"));
      } catch (e) {
        notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
      }
      return;
    }

    let targetThreadId = activeThreadId;
    if (!targetThreadId) {
      targetThreadId = await createNewThread();
      if (!targetThreadId) return;
    }

    const imagesToSend = [...pendingImages];
    const skillsToSend = [...selectedSkills];
    const optimisticId = -Date.now();
    const optimisticUser: AssistantMessageItem = {
      id: optimisticId,
      threadId: targetThreadId,
      role: "user",
      source: "desktop",
      content: raw || (isVi ? "Hãy xem ảnh đính kèm." : "Please inspect the attached image(s)."),
      attachments: [],
      model: selectedModel,
      reasoningEffort: selectedEffort || null,
      createdAtMs: Date.now(),
    };

    setMessages((prev) => [...prev, optimisticUser]);
    setComposerText("");
    setPendingImages([]);
    setSending(true);
    setLivePhase(isVi ? "Đang gửi yêu cầu..." : "Submitting...");
    setLiveTool("");
    setLiveTools([]);
    setLiveAttachments([]);

    const controller = new AbortController();
    abortRef.current = controller;

    try {
      await streamAssistantChat(
        {
          threadId: targetThreadId,
          message: raw,
          model: selectedModel || null,
          reasoningEffort: selectedEffort || null,
          skillNames: skillsToSend,
          images: imagesToSend,
        },
        {
          onMeta: (m) => {
            setActiveTurnId(m.turnId);
            if (m.threadId && m.threadId !== activeThreadId) {
              setActiveThreadId(m.threadId);
            }
          },
          onPhase: (p) => setLivePhase(p.label || p.phase),
          onToolStart: (ev) => {
            setLiveTool(ev.toolName);
          },
          onToolDone: (ev) => {
            setLiveTool("");
            setLiveTools((prev) => [...prev, ev]);
          },
          onAttachment: (att) => {
            setLiveAttachments((prev) => [...prev, att]);
          },
          onFinal: () => {
            // Tải lại từ SQLite để có ID thật, ảnh đính kèm user/assistant và toolSummary chuẩn.
            if (targetThreadId) void loadMessages(targetThreadId);
            void loadThreads();
          },
          onError: (msg) => {
            notify(t("assistant.chat.sendErr").replace("{e}", msg));
          },
        },
        controller.signal,
      );
    } catch (e) {
      if ((e as Error).name !== "AbortError") {
        notify(t("assistant.chat.sendErr").replace("{e}", (e as Error).message));
      }
    } finally {
      abortRef.current = null;
      setSending(false);
      setActiveTurnId(null);
      setLivePhase("");
      setLiveTool("");
    }
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleSend();
    }
  };

  const slashSuggestions = useMemo(() => {
    if (!composerText.startsWith("/") || composerText.includes("\n")) return [];
    const prefix = composerText.toLowerCase();
    return SLASH_COMMANDS.filter((c) => c.cmd.toLowerCase().startsWith(prefix));
  }, [composerText]);

  const activeSource = (activeThread?.source || "").toLowerCase();
  const isTelegramThread =
    activeSource === "telegram" || (activeThreadId?.includes("tg:") ?? false);
  const isCronThread =
    activeSource === "cron" || (activeThreadId?.includes("cron:") ?? false);

  return (
    <div
      className={`chat-layout ${isDragging ? "dragging" : ""}`}
      onDragOver={(e) => {
        e.preventDefault();
        setIsDragging(true);
      }}
      onDragLeave={() => setIsDragging(false)}
      onDrop={handleDrop}
    >
      {/* Cột trái: Danh sách luồng hội thoại hợp nhất */}
      <aside className="chat-sidebar">
        <button className="btn primary" style={{ width: "100%" }} onClick={() => void createNewThread()}>
          <MessageSquarePlus size={14} /> {t("assistant.chat.newThread")}
        </button>

        <div className="chat-search-wrap">
          <Search size={13} className="chat-search-icon" />
          <input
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

        <div className="chat-filter-pills">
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
              className={`chat-pill ${sourceFilter === id ? "active" : ""}`}
              onClick={() => setSourceFilter(id)}
            >
              {label}
            </button>
          ))}
        </div>

        <div className="chat-thread-list">
          {threads.length === 0 ? (
            <div className="chat-empty-hint">{t("assistant.chat.noThreads")}</div>
          ) : (
            threads.map((th) => {
              const isSelected = th.threadId === activeThreadId;
              const isEditing = editingThreadId === th.threadId;
              return (
                <div
                  key={th.threadId}
                  className={`chat-thread-item ${isSelected ? "active" : ""}`}
                  onClick={() => !isEditing && setActiveThreadId(th.threadId)}
                >
                  <div className="chat-thread-top">
                    <span className={sourceBadgeClass(th.source)}>{sourceLabel(th.source)}</span>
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
                      <span className="chat-thread-title">{th.title}</span>
                    )}
                  </div>

                  <div className="chat-thread-meta">
                    <span className="mono chat-thread-model">{th.lastModel}</span>
                    <span>
                      {th.messageCount} · {formatRelativeTime(th.updatedAtMs, isVi)}
                    </span>
                  </div>

                  {!isEditing && (
                    <div className="chat-thread-actions" onClick={(e) => e.stopPropagation()}>
                      <button
                        type="button"
                        className="chat-icon-btn"
                        title={th.pinned ? t("assistant.chat.unpin") : t("assistant.chat.pin")}
                        onClick={async () => {
                          await hubApi
                            .updateAssistantThread(th.threadId, { pinned: !th.pinned })
                            .catch(() => undefined);
                          await loadThreads();
                        }}
                      >
                        {th.pinned ? <PinOff size={12} /> : <Pin size={12} />}
                      </button>
                      <button
                        type="button"
                        className="chat-icon-btn"
                        title={t("assistant.chat.rename")}
                        onClick={() => {
                          setEditingThreadId(th.threadId);
                          setEditingTitle(th.title);
                        }}
                      >
                        <Pencil size={12} />
                      </button>
                      {confirmDeleteId === th.threadId ? (
                        <button
                          type="button"
                          className="chat-icon-btn danger"
                          title={t("assistant.confirmDelete")}
                          onClick={async () => {
                            try {
                              await hubApi.deleteAssistantThread(th.threadId);
                              setConfirmDeleteId(null);
                              if (activeThreadId === th.threadId) {
                                setActiveThreadId(null);
                                setMessages([]);
                              }
                              notify(t("assistant.threadDeleted"));
                              await loadThreads();
                            } catch (e) {
                              notify(
                                t("assistant.threadDeleteErr").replace(
                                  "{e}",
                                  (e as Error).message,
                                ),
                              );
                            }
                          }}
                        >
                          <Check size={12} />
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="chat-icon-btn"
                          title={t("assistant.deleteThread")}
                          onClick={() => setConfirmDeleteId(th.threadId)}
                        >
                          <Trash2 size={12} />
                        </button>
                      )}
                    </div>
                  )}
                </div>
              );
            })
          )}
        </div>
      </aside>

      {/* Cột phải: Khung hội thoại */}
      <section className="chat-main">
        {/* Header điều khiển */}
        <header className="chat-header">
          <div className="chat-header-title">
            {activeThread && (
              <span className={sourceBadgeClass(activeThread.source)}>
                {sourceLabel(activeThread.source)}
              </span>
            )}
            <strong>{activeThread?.title || t("assistant.chat.newThread")}</strong>
          </div>

          <div className="row" style={{ gap: 6, flexWrap: "nowrap" }}>
            <select
              className="select"
              style={{ height: 28, maxWidth: 250, fontSize: 12 }}
              value={selectedModel}
              onChange={(e) => setSelectedModel(e.target.value)}
            >
              {modelOptions.map((opt) => (
                <option key={opt.id} value={opt.id}>
                  {opt.label}
                </option>
              ))}
            </select>

            <select
              className="select"
              style={{ height: 28, width: 92, fontSize: 12 }}
              value={selectedEffort}
              onChange={(e) => setSelectedEffort(e.target.value)}
            >
              <option value="">{t("assistant.effortDefault")}</option>
              <option value="low">low</option>
              <option value="medium">medium</option>
              <option value="high">high</option>
              <option value="xhigh">xhigh</option>
            </select>

            <div ref={skillsRef} style={{ position: "relative" }}>
              <button
                type="button"
                className="btn"
                style={{ height: 28, fontSize: 12, padding: "0 9px" }}
                onClick={() => setSkillsPopoverOpen((o) => !o)}
              >
                <Sparkles size={13} />
                <span>
                  Skills{selectedSkills.length > 0 ? ` (${selectedSkills.length})` : ""}
                </span>
              </button>
              {skillsPopoverOpen && (
                <div className="chat-skills-popover">
                  <div className="chat-skills-pop-title">{t("assistant.chat.pickSkills")}</div>
                  {enabledSkills.length === 0 ? (
                    <div className="chat-empty-hint">{t("assistant.chat.noSkills")}</div>
                  ) : (
                    enabledSkills.map((sk) => {
                      const checked = selectedSkills.includes(sk.name);
                      return (
                        <label key={sk.id} className="chat-skill-option">
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={(e) => {
                              if (e.target.checked) {
                                setSelectedSkills((prev) => [...prev, sk.name]);
                              } else {
                                setSelectedSkills((prev) => prev.filter((n) => n !== sk.name));
                              }
                            }}
                          />
                          <div>
                            <div className="mono" style={{ fontSize: 12 }}>{sk.name}</div>
                            <div className="chat-skill-desc">{sk.description}</div>
                          </div>
                        </label>
                      );
                    })
                  )}
                </div>
              )}
            </div>

            <span
              className={`badge ${securityFullAccess ? "warning" : "ready"}`}
              title={
                securityFullAccess ? t("assistant.fullAccessWarn") : t("assistant.chat.safeMode")
              }
            >
              {securityFullAccess ? <ShieldAlert size={11} /> : <ShieldCheck size={11} />}
              {securityFullAccess ? "Full" : "Safe"}
            </span>
          </div>
        </header>

        {/* Banner ngữ cảnh Telegram / Cron */}
        {activeThreadId && isTelegramThread && (
          <div className="chat-context-banner tg">{t("assistant.chat.telegramBanner")}</div>
        )}
        {activeThreadId && isCronThread && (
          <div className="chat-context-banner cron">{t("assistant.chat.cronBanner")}</div>
        )}

        {/* Vùng tin nhắn */}
        <div className="chat-messages">
          {loadingMessages ? (
            <div className="chat-empty-hint">{t("common.loading")}</div>
          ) : messages.length === 0 ? (
            <div className="chat-welcome">
              <div className="chat-welcome-title">{t("assistant.chat.welcomeTitle")}</div>
              <p className="chat-welcome-desc">{t("assistant.chat.welcomeDesc")}</p>
              <div className="chat-starters">
                {(isVi
                  ? [
                      "Tóm tắt các điểm chính trong bộ nhớ hiện tại của mình",
                      "Tìm lại các cuộc trao đổi gần đây về lịch họp",
                      "Gợi ý cách tối ưu lịch chạy tự động buổi sáng",
                    ]
                  : [
                      "Summarize the key facts currently stored in my memory",
                      "Search recent conversations for meeting notes",
                      "Suggest useful morning cron routines for me",
                    ]
                ).map((prompt) => (
                  <button
                    key={prompt}
                    type="button"
                    className="chat-starter-btn"
                    onClick={() => void handleSend(prompt)}
                  >
                    {prompt}
                  </button>
                ))}
              </div>
            </div>
          ) : (
            messages.map((m) => {
              const isUser = m.role === "user";
              const tools = parseToolSummary(m.toolSummary);
              const workedLabel =
                typeof m.workedMs === "number" && m.workedMs > 0
                  ? `Worked ${(m.workedMs / 1000).toFixed(1)}s`
                  : null;
              return (
                <div key={m.id} className={`chat-msg-row ${isUser ? "user" : "assistant"}`}>
                  <div className={`chat-bubble ${isUser ? "user" : "assistant"}`}>
                    {!isUser && tools.length > 0 && <ToolCallsCard tools={tools} />}

                    {isUser ? (
                      <div className="chat-user-text">{m.content}</div>
                    ) : (
                      <MarkdownView content={m.content} />
                    )}

                    {m.attachments && m.attachments.length > 0 && (
                      <div className="chat-att-grid">
                        {m.attachments.map((att, idx) => (
                          <MediaAttachment
                            key={`${att.relativePath}-${idx}`}
                            att={att}
                            onPreview={(url, name) => setLightbox({ url, name })}
                          />
                        ))}
                      </div>
                    )}

                    <div className="chat-msg-footer mono">
                      {!isUser && m.model && <span>{m.model}</span>}
                      {!isUser && m.reasoningEffort && <span>· {m.reasoningEffort}</span>}
                      {!isUser && workedLabel && <span>· {workedLabel}</span>}
                      {isUser && m.source && m.source !== "desktop" && (
                        <span>{m.source}</span>
                      )}
                    </div>
                  </div>
                </div>
              );
            })
          )}

          {/* Khối tiến độ live */}
          {sending && (
            <div className="chat-msg-row assistant">
              <div className="chat-bubble assistant chat-live-card">
                <div className="between" style={{ gap: 10 }}>
                  <div className="row" style={{ gap: 8 }}>
                    <span className="chat-pulse-dot" />
                    <span style={{ fontSize: 13 }}>
                      {liveTool
                        ? t("assistant.chat.runningTool").replace("{tool}", liveTool)
                        : livePhase || (isVi ? "Đang xử lý..." : "Working...")}
                    </span>
                  </div>
                  <div className="row" style={{ gap: 8, flexWrap: "nowrap" }}>
                    <span className="mono chat-muted" style={{ fontSize: 11 }}>
                      <Clock size={11} style={{ verticalAlign: "-1px" }} /> {elapsedSec}s
                    </span>
                    <button
                      type="button"
                      className="btn danger"
                      style={{ height: 26, fontSize: 12, padding: "0 10px" }}
                      onClick={() => void handleStop()}
                    >
                      <Square size={11} /> {t("assistant.chat.stop")}
                    </button>
                  </div>
                </div>
                {liveTools.length > 0 && <ToolCallsCard tools={liveTools} defaultOpen />}
                {liveAttachments.length > 0 && (
                  <div className="chat-att-grid">
                    {liveAttachments.map((att, idx) => (
                      <MediaAttachment
                        key={`live-${att.relativePath}-${idx}`}
                        att={att}
                        onPreview={(url, name) => setLightbox({ url, name })}
                      />
                    ))}
                  </div>
                )}
              </div>
            </div>
          )}

          <div ref={scrollEndRef} />
        </div>

        {/* Khung nhập liệu */}
        <footer className="chat-composer-wrap">
          {slashSuggestions.length > 0 && (
            <div className="chat-slash-popup">
              {slashSuggestions.map((s) => (
                <button
                  key={s.cmd}
                  type="button"
                  className="chat-slash-item"
                  onClick={() => setComposerText(s.cmd)}
                >
                  <span className="mono" style={{ color: "var(--color-text-accent)" }}>
                    {s.cmd.trim()}
                  </span>
                  <span className="chat-muted">{isVi ? s.hintVi : s.hintEn}</span>
                </button>
              ))}
            </div>
          )}

          {(selectedSkills.length > 0 || pendingImages.length > 0) && (
            <div className="chat-chips-row">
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

          <div className="chat-composer-box">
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
            <button
              type="button"
              className="btn"
              style={{ height: 34, width: 34, padding: 0, flexShrink: 0 }}
              title={t("assistant.chat.attachImage")}
              onClick={() => fileInputRef.current?.click()}
            >
              <ImagePlus size={15} />
            </button>

            <textarea
              className="chat-textarea"
              rows={1}
              value={composerText}
              placeholder={t("assistant.chat.inputPlaceholder")}
              onChange={(e) => setComposerText(e.target.value)}
              onKeyDown={handleKeyDown}
              onPaste={handlePaste}
            />

            <button
              type="button"
              className="btn primary"
              style={{ height: 34, padding: "0 14px", flexShrink: 0 }}
              disabled={sending || (!composerText.trim() && pendingImages.length === 0)}
              onClick={() => void handleSend()}
            >
              <Send size={14} /> {t("assistant.chat.send")}
            </button>
          </div>
          <div className="chat-composer-hint">
            {t("assistant.chat.composerHint")}
          </div>
        </footer>
      </section>

      {/* Lightbox phóng to ảnh */}
      {lightbox && (
        <div className="chat-lightbox" onClick={() => setLightbox(null)}>
          <div className="chat-lightbox-inner" onClick={(e) => e.stopPropagation()}>
            <button
              type="button"
              className="btn chat-lightbox-close"
              onClick={() => setLightbox(null)}
            >
              <X size={16} />
            </button>
            <img src={lightbox.url} alt={lightbox.name} className="chat-lightbox-img" />
            <div className="mono chat-muted" style={{ fontSize: 12, textAlign: "center" }}>
              {lightbox.name}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
