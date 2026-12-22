import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  CalendarClock,
  Eye,
  FolderOpen,
  KeyRound,
  Pencil,
  Plus,
  RefreshCw,
  Save,
  Search,
  ShieldAlert,
  SlidersHorizontal,
  StickyNote,
  Trash2,
  UserRound,
  X,
} from "lucide-react";
import { AssistantSchedulesTab } from "../components/AssistantSchedulesTab";
import { MarkdownView } from "../components/MarkdownView";
import { PaginationBar } from "../components/PaginationBar";
import {
  AssistantAuditEntry,
  AssistantConfig,
  AssistantMemoryFiles,
  AssistantThread,
  hubApi,
  MemorySearchHitItem,
  ModelItem,
  TelegramPairingState,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

type PageTab = "memory" | "schedules" | "settings";
type MemoryTab = "profile" | "preferences" | "notes";
type MemoryViewTab = MemoryTab | "archive";

const MEMORY_TABS: Array<{
  id: MemoryViewTab;
  file: string;
  labelVi: string;
  labelEn: string;
}> = [
  { id: "profile", file: "profile.md", labelVi: "Hồ sơ cá nhân", labelEn: "Profile" },
  {
    id: "preferences",
    file: "preferences.md",
    labelVi: "Thói quen & Quy tắc",
    labelEn: "Preferences",
  },
  { id: "notes", file: "notes.md", labelVi: "Ghi chú & Dự án", labelEn: "Notes & Projects" },
  { id: "archive", file: "archive.md", labelVi: "Lưu trữ", labelEn: "Archive" },
];

function countLines(text: string): number {
  const trimmed = text.trim();
  if (!trimmed) return 0;
  return text.split(/\r?\n/).length;
}

function countWords(text: string): number {
  const trimmed = text.trim();
  if (!trimmed) return 0;
  return trimmed.split(/\s+/).length;
}

function shortenHomePath(p: string): string {
  return p.replace(/^\/Users\/[^/]+/, "~");
}

export function AssistantPage({
  mode = "workspace",
  initialTab,
  onConsumeInitialTab,
  onOpenChatThread,
  notify,
}: {
  mode?: "workspace" | "settings";
  initialTab?: PageTab | null;
  onConsumeInitialTab?: () => void;
  onOpenChatThread?: (threadId: string) => void;
  notify: (msg: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const isSettingsMode = mode === "settings";
  const [activeTab, setActiveTab] = useState<PageTab>(isSettingsMode ? "settings" : "memory");

  const [cfg, setCfg] = useState<AssistantConfig>({
    enabled: true,
    defaultModel: "gemini/auto",
    defaultReasoningEffort: null,
    personaPrompt: null,
    maxHistoryTurns: 20,
    codexMcpEnabled: false,
    memoryEnabled: true,
    skillsEnabled: true,
    learningToolsEnabled: true,
    securityFullAccess: false,
  });
  const [models, setModels] = useState<ModelItem[]>([]);
  const [memory, setMemory] = useState<AssistantMemoryFiles | null>(null);
  const [activeMemTab, setActiveMemTab] = useState<MemoryViewTab>("profile");
  const [memDraft, setMemDraft] = useState<Record<MemoryTab, string>>({
    profile: "",
    preferences: "",
    notes: "",
  });
  const [memArchive, setMemArchive] = useState("");
  const [memViewMode, setMemViewMode] = useState<"preview" | "edit">("preview");
  const [memSearchQuery, setMemSearchQuery] = useState("");
  const [memSearchHits, setMemSearchHits] = useState<MemorySearchHitItem[] | null>(null);
  const [quickOpen, setQuickOpen] = useState(false);
  const [quickNote, setQuickNote] = useState("");
  const [savingMem, setSavingMem] = useState(false);
  const [schedulesCount, setSchedulesCount] = useState<{ enabled: number; total: number }>({
    enabled: 0,
    total: 0,
  });
  const quickInputRef = useRef<HTMLInputElement | null>(null);

  const [tgEnabled, setTgEnabled] = useState(false);
  const [tgRunning, setTgRunning] = useState(false);
  const [tgHasToken, setTgHasToken] = useState(false);
  const [tgTokenInput, setTgTokenInput] = useState("");
  const [tgChats, setTgChats] = useState("");
  const [tgModel, setTgModel] = useState("gemini/auto");
  const [tgProcessed, setTgProcessed] = useState(0);
  const [tgError, setTgError] = useState<string | null>(null);
  const [pairing, setPairing] = useState<TelegramPairingState | null>(null);
  const [threads, setThreads] = useState<AssistantThread[]>([]);
  const [threadsPage, setThreadsPage] = useState(1);
  const [confirmDeleteThreadId, setConfirmDeleteThreadId] = useState<string | null>(null);
  const [audit, setAudit] = useState<AssistantAuditEntry[]>([]);
  const [auditPage, setAuditPage] = useState(1);
  const pagedThreads = useMemo(() => {
    const start = (threadsPage - 1) * 8;
    return threads.slice(start, start + 8);
  }, [threads, threadsPage]);
  const pagedAudit = useMemo(() => {
    const start = (auditPage - 1) * 8;
    return audit.slice(start, start + 8);
  }, [audit, auditPage]);

  const load = async () => {
    try {
      const [a, tg, p, th, au, mdl, mem, memMeta, schedRes] = await Promise.all([
        hubApi.getAssistant(),
        hubApi.getTelegram(),
        hubApi.getTelegramPairingStatus().catch(() => null),
        hubApi.listAssistantThreads().catch(() => ({ data: [] })),
        hubApi.listAssistantAudit().catch(() => ({ data: [] })),
        hubApi.listModels().catch(() => ({ data: [] })),
        hubApi.getAssistantMemory().catch(() => null),
        hubApi.searchAssistantMemory("", undefined, undefined, 10).catch(() => null),
        hubApi.listSchedules().catch(() => ({ data: [] })),
      ]);
      setCfg({
        enabled: a.enabled,
        defaultModel: a.defaultModel,
        defaultReasoningEffort: a.defaultReasoningEffort ?? null,
        personaPrompt: a.personaPrompt,
        maxHistoryTurns: a.maxHistoryTurns,
        codexMcpEnabled: Boolean(a.codexMcpEnabled),
        memoryEnabled: a.memoryEnabled ?? true,
        skillsEnabled: a.skillsEnabled ?? true,
        learningToolsEnabled: a.learningToolsEnabled ?? true,
        securityFullAccess: Boolean(a.securityFullAccess),
      });
      setModels(mdl.data);
      if (mem) {
        setMemory(mem);
        setMemDraft({
          profile: mem.profile,
          preferences: mem.preferences,
          notes: mem.notes,
        });
      }
      if (memMeta) {
        setMemArchive(memMeta.archive || "");
      }
      setTgEnabled(tg.enabled);
      setTgRunning(tg.running);
      setTgHasToken(tg.hasBotToken);
      setTgChats(tg.allowedChatIds.join(", "));
      setTgModel(tg.defaultModel ?? "gemini/auto");
      setTgProcessed(tg.processedMessages);
      setTgError(tg.lastError);
      if (p) setPairing(p);
      setThreads(th.data);
      setAudit(au.data);
      setSchedulesCount({
        enabled: schedRes.data.filter((x) => x.enabled).length,
        total: schedRes.data.length,
      });
    } catch (e) {
      notify(t("assistant.loadErr").replace("{e}", (e as Error).message));
    }
  };

  useEffect(() => {
    void load();
  }, []);

  useEffect(() => {
    if (isSettingsMode) {
      setActiveTab("settings");
      return;
    }
    if (!initialTab) return;
    if (initialTab === "memory" || initialTab === "schedules") {
      setActiveTab(initialTab);
    }
    onConsumeInitialTab?.();
  }, [initialTab, onConsumeInitialTab, isSettingsMode]);

  useEffect(() => {
    if (!pairing?.active) return;
    const id = window.setInterval(() => void load(), 2500);
    return () => window.clearInterval(id);
  }, [pairing?.active]);

  const modelOptions = useMemo(() => {
    const ids = new Map<string, string>();
    for (const m of models) {
      ids.set(m.id, `${m.display_name} (${m.id})`);
    }
    if (cfg.defaultModel && !ids.has(cfg.defaultModel)) {
      ids.set(cfg.defaultModel, cfg.defaultModel);
    }
    return Array.from(ids.entries()).map(([id, label]) => ({ id, label }));
  }, [models, cfg.defaultModel]);

  const activeMemMeta = MEMORY_TABS.find((tab) => tab.id === activeMemTab) ?? MEMORY_TABS[0];
  const activeMemFile = activeMemMeta.file;
  const activeMemLabel = isVi ? activeMemMeta.labelVi : activeMemMeta.labelEn;

  const dirtyByTab: Record<MemoryTab, boolean> = useMemo(
    () => ({
      profile: Boolean(memory && memDraft.profile !== memory.profile),
      preferences: Boolean(memory && memDraft.preferences !== memory.preferences),
      notes: Boolean(memory && memDraft.notes !== memory.notes),
    }),
    [memory, memDraft],
  );
  const isActiveMemDirty = activeMemTab !== "archive" && dirtyByTab[activeMemTab];
  const activeMemContent = activeMemTab === "archive" ? memArchive : memDraft[activeMemTab];

  const runMemorySearch = useCallback(
    async (rawQuery?: string) => {
      const q = (rawQuery ?? memSearchQuery).trim();
      if (!q) {
        setMemSearchHits(null);
        return;
      }
      try {
        const res = await hubApi.searchAssistantMemory(q);
        setMemSearchHits(res.data);
        setMemArchive(res.archive || "");
      } catch (e) {
        notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
      }
    },
    [memSearchQuery, notify, t],
  );

  // Tìm kiếm FTS5 debounce khi gõ trong sidebar.
  useEffect(() => {
    if (isSettingsMode) return;
    const q = memSearchQuery.trim();
    if (!q) {
      setMemSearchHits(null);
      return;
    }
    const timer = window.setTimeout(() => {
      void runMemorySearch(q);
    }, 280);
    return () => window.clearTimeout(timer);
  }, [memSearchQuery, isSettingsMode, runMemorySearch]);

  const handleSaveMemory = useCallback(async () => {
    if (activeMemTab === "archive" || savingMem) return;
    setSavingMem(true);
    try {
      const saved = await hubApi.saveAssistantMemory(activeMemTab, memDraft[activeMemTab]);
      setMemory(saved);
      setMemDraft({
        profile: saved.profile,
        preferences: saved.preferences,
        notes: saved.notes,
      });
      notify(t("assistant.memorySaved").replace("{file}", activeMemFile));
    } catch (e) {
      notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
    } finally {
      setSavingMem(false);
    }
  }, [activeMemTab, activeMemFile, memDraft, notify, savingMem, t]);

  // Hỗ trợ phím tắt ⌘S / Ctrl+S để lưu tệp bộ nhớ đang mở.
  useEffect(() => {
    if (isSettingsMode || activeTab !== "memory" || activeMemTab === "archive") return;
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        if (isActiveMemDirty) void handleSaveMemory();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isSettingsMode, activeTab, activeMemTab, isActiveMemDirty, handleSaveMemory]);

  const handleQuickRemember = async () => {
    const note = quickNote.trim();
    if (!note) return;
    try {
      await hubApi.rememberAssistantNote(note);
      setQuickNote("");
      setQuickOpen(false);
      notify(t("assistant.chat.rememberOk"));
      await load();
      if (memSearchQuery.trim()) await runMemorySearch(memSearchQuery.trim());
    } catch (e) {
      notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
    }
  };

  const renderMemIcon = (id: MemoryViewTab) => {
    if (id === "profile") return <UserRound size={15} className="assistant-nav-icon" />;
    if (id === "preferences") return <SlidersHorizontal size={15} className="assistant-nav-icon" />;
    if (id === "notes") return <StickyNote size={15} className="assistant-nav-icon" />;
    return <Archive size={15} className="assistant-nav-icon" />;
  };

  if (!isSettingsMode) {
    const lineCount = countLines(activeMemContent);
    const charCount = activeMemContent.length;
    const wordCount = countWords(activeMemContent);

    return (
      <div className="assistant-layout">
        {/* Cột trái: Sidebar bộ nhớ & tự động hóa */}
        <aside className="assistant-sidebar" aria-label={isVi ? "Bộ nhớ & Tự động hóa" : "Memory & Automation"}>
          <div className="assistant-search-wrap">
            <Search size={13} className="assistant-search-icon" />
            <input
              className="input assistant-search-input"
              placeholder={isVi ? "Tìm trong bộ nhớ..." : "Search memory..."}
              value={memSearchQuery}
              onChange={(e) => setMemSearchQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void runMemorySearch();
                else if (e.key === "Escape") {
                  setMemSearchQuery("");
                  setMemSearchHits(null);
                }
              }}
            />
            {memSearchQuery && (
              <button
                type="button"
                className="assistant-search-clear"
                aria-label={isVi ? "Xóa tìm kiếm" : "Clear search"}
                onClick={() => {
                  setMemSearchQuery("");
                  setMemSearchHits(null);
                }}
              >
                <X size={12} />
              </button>
            )}
          </div>

          <button
            type="button"
            className="assistant-quick-btn"
            onClick={() => {
              setQuickOpen((prev) => {
                const next = !prev;
                if (next) {
                  window.setTimeout(() => quickInputRef.current?.focus(), 30);
                }
                return next;
              });
            }}
          >
            <Plus size={14} /> {t("assistant.mem.quickBtn")}
          </button>

          <div className="assistant-nav-groups">
            <div className="assistant-nav-group">
              <div className="assistant-nav-group-label">
                {isVi ? "Bộ nhớ dài hạn" : "Long-term memory"}
              </div>
              {MEMORY_TABS.map((tab) => {
                const content = tab.id === "archive" ? memArchive : memDraft[tab.id];
                const isActive = activeTab === "memory" && activeMemTab === tab.id;
                const isDirty = tab.id !== "archive" && dirtyByTab[tab.id];
                const subText =
                  tab.id === "archive"
                    ? `${tab.file} · ${isVi ? "Chỉ đọc" : "Read-only"}`
                    : `${tab.file} · ${countLines(content)} ${isVi ? "dòng" : "lines"}`;
                return (
                  <button
                    key={tab.id}
                    type="button"
                    className={`assistant-nav-item ${isActive ? "active" : ""}`}
                    onClick={() => {
                      setActiveTab("memory");
                      setActiveMemTab(tab.id);
                      if (tab.id === "archive") setMemViewMode("preview");
                    }}
                  >
                    {renderMemIcon(tab.id)}
                    <span className="assistant-nav-text">
                      <span className="assistant-nav-title">{isVi ? tab.labelVi : tab.labelEn}</span>
                      <span className="assistant-nav-sub">{subText}</span>
                    </span>
                    {isDirty && (
                      <span
                        className="assistant-dirty-dot"
                        title={isVi ? "Có thay đổi chưa lưu" : "Unsaved changes"}
                      />
                    )}
                  </button>
                );
              })}
            </div>

            <div className="assistant-nav-group">
              <div className="assistant-nav-group-label">
                {isVi ? "Tự động hóa" : "Automation"}
              </div>
              <button
                type="button"
                className={`assistant-nav-item ${activeTab === "schedules" ? "active" : ""}`}
                onClick={() => setActiveTab("schedules")}
              >
                <CalendarClock size={15} className="assistant-nav-icon" />
                <span className="assistant-nav-text">
                  <span className="assistant-nav-title">{t("assistant.tabSchedules")}</span>
                  <span className="assistant-nav-sub">
                    {isVi
                      ? `${schedulesCount.enabled} đang bật`
                      : `${schedulesCount.enabled} enabled`}
                  </span>
                </span>
                <span className="assistant-count-pill">{schedulesCount.total}</span>
              </button>
            </div>
          </div>

          <div className="assistant-sidebar-footer">
            <button
              type="button"
              className="assistant-dir-btn"
              title={memory?.memoryDir ?? "~/.codex-hub/memory"}
              onClick={() => {
                if (!memory?.memoryDir) return;
                void navigator.clipboard
                  ?.writeText(memory.memoryDir)
                  .then(() =>
                    notify(isVi ? "Đã sao chép đường dẫn thư mục bộ nhớ." : "Copied memory folder path."),
                  )
                  .catch(() => undefined);
              }}
            >
              <FolderOpen size={13} />
              <span>{memory?.memoryDir ? shortenHomePath(memory.memoryDir) : "~/.codex-hub/memory"}</span>
            </button>
            <button
              type="button"
              className="chat-icon-btn"
              title={t("common.refresh")}
              aria-label={t("common.refresh")}
              onClick={() => void load()}
            >
              <RefreshCw size={13} />
            </button>
          </div>
        </aside>

        {/* Cột phải: Canvas tài liệu / Lịch chạy */}
        <section className="assistant-main">
          <header className="assistant-doc-header">
            {activeTab === "memory" ? (
              <>
                <div className="assistant-doc-title-group">
                  <h1 className="assistant-doc-title">{activeMemLabel}</h1>
                  <span className="assistant-file-pill">{activeMemFile}</span>
                  {activeMemTab === "archive" ? (
                    <span className="badge neutral">{isVi ? "Chỉ đọc" : "Read-only"}</span>
                  ) : isActiveMemDirty ? (
                    <span className="badge warning">{isVi ? "Chưa lưu" : "Unsaved"}</span>
                  ) : (
                    <span className="badge ready">{isVi ? "Đã lưu" : "Saved"}</span>
                  )}
                </div>

                <div className="assistant-doc-actions">
                  {activeMemTab !== "archive" && (
                    <div className="assistant-seg" role="tablist" aria-label="View mode">
                      <button
                        type="button"
                        role="tab"
                        aria-selected={memViewMode === "preview"}
                        className={`assistant-seg-btn ${memViewMode === "preview" ? "active" : ""}`}
                        onClick={() => setMemViewMode("preview")}
                      >
                        <Eye size={13} /> {isVi ? "Xem" : "Preview"}
                      </button>
                      <button
                        type="button"
                        role="tab"
                        aria-selected={memViewMode === "edit"}
                        className={`assistant-seg-btn ${memViewMode === "edit" ? "active" : ""}`}
                        onClick={() => setMemViewMode("edit")}
                      >
                        <Pencil size={12} /> {isVi ? "Chỉnh sửa" : "Edit"}
                      </button>
                    </div>
                  )}

                  {activeMemTab !== "archive" && (isActiveMemDirty || memViewMode === "edit") && (
                    <button
                      type="button"
                      className="btn primary"
                      style={{ height: 30, fontSize: 12.5 }}
                      disabled={savingMem || !isActiveMemDirty}
                      onClick={() => void handleSaveMemory()}
                    >
                      <Save size={13} /> {isVi ? "Lưu" : "Save"}
                    </button>
                  )}

                  <button
                    type="button"
                    className="btn"
                    style={{ height: 30, fontSize: 12.5 }}
                    onClick={() => void load()}
                  >
                    <RefreshCw size={13} /> {t("common.refresh")}
                  </button>
                </div>
              </>
            ) : (
              <>
                <div className="assistant-doc-title-group">
                  <h1 className="assistant-doc-title">{t("assistant.tabSchedules")}</h1>
                  <span className="assistant-file-pill">
                    {isVi
                      ? `${schedulesCount.enabled}/${schedulesCount.total} bật`
                      : `${schedulesCount.enabled}/${schedulesCount.total} enabled`}
                  </span>
                </div>
                <div className="assistant-doc-actions">
                  <button
                    type="button"
                    className="btn"
                    style={{ height: 30, fontSize: 12.5 }}
                    onClick={() => void load()}
                  >
                    <RefreshCw size={13} /> {t("common.refresh")}
                  </button>
                </div>
              </>
            )}
          </header>

          {quickOpen && (
            <div className="assistant-quick-bar">
              <Plus size={14} style={{ color: "var(--primary)", flexShrink: 0 }} />
              <input
                ref={quickInputRef}
                className="input"
                placeholder={t("assistant.mem.quickPlaceholder")}
                value={quickNote}
                onChange={(e) => setQuickNote(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void handleQuickRemember();
                  else if (e.key === "Escape") setQuickOpen(false);
                }}
              />
              <button
                type="button"
                className="btn primary"
                style={{ height: 32, fontSize: 12.5 }}
                disabled={!quickNote.trim()}
                onClick={() => void handleQuickRemember()}
              >
                {isVi ? "Lưu vào notes.md" : "Save to notes.md"}
              </button>
              <button
                type="button"
                className="chat-icon-btn"
                aria-label={t("common.cancel")}
                onClick={() => setQuickOpen(false)}
              >
                <X size={14} />
              </button>
            </div>
          )}

          <div className="assistant-doc-scroll">
            {memSearchHits !== null && (
              <div className="assistant-search-panel">
                <div className="between">
                  <strong style={{ fontSize: 13 }}>
                    {isVi
                      ? `Kết quả tìm kiếm "${memSearchQuery.trim()}" (${memSearchHits.length})`
                      : `Search results for "${memSearchQuery.trim()}" (${memSearchHits.length})`}
                  </strong>
                  <button
                    type="button"
                    className="btn"
                    style={{ height: 26, fontSize: 11.5 }}
                    onClick={() => {
                      setMemSearchQuery("");
                      setMemSearchHits(null);
                    }}
                  >
                    {isVi ? "Đóng" : "Clear"}
                  </button>
                </div>
                {memSearchHits.length === 0 ? (
                  <div style={{ fontSize: 12.5, color: "var(--text-tertiary)" }}>
                    {t("assistant.mem.searchEmpty")}
                  </div>
                ) : (
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    {memSearchHits.map((hit) => {
                      const targetTab: MemoryViewTab =
                        hit.tab === "profile" ||
                        hit.tab === "preferences" ||
                        hit.tab === "notes" ||
                        hit.tab === "archive"
                          ? hit.tab
                          : "notes";
                      return (
                        <button
                          key={`${hit.tab}-${hit.entryId}`}
                          type="button"
                          className="assistant-search-hit"
                          onClick={() => {
                            setActiveTab("memory");
                            setActiveMemTab(targetTab);
                            setMemViewMode("preview");
                          }}
                        >
                          <div className="row" style={{ gap: 6 }}>
                            <span className="badge neutral">{hit.tab}.md</span>
                            {hit.tag && <span className="badge ready">#{hit.tag}</span>}
                            {hit.status !== "active" && (
                              <span className="badge warning">{hit.status}</span>
                            )}
                          </div>
                          <div className="assistant-search-hit-text">{hit.content}</div>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            )}

            {activeTab === "memory" ? (
              <div className="assistant-doc-card">
                {memViewMode === "preview" || activeMemTab === "archive" ? (
                  <div className="assistant-doc-body">
                    {activeMemContent.trim() ? (
                      <MarkdownView content={activeMemContent} />
                    ) : (
                      <div className="assistant-doc-empty">
                        {activeMemTab === "archive"
                          ? t("assistant.mem.archiveEmpty")
                          : isVi
                            ? `Chưa có nội dung trong ${activeMemFile}. Bấm "Chỉnh sửa" để bắt đầu ghi.`
                            : `No content in ${activeMemFile} yet. Switch to Edit to start writing.`}
                      </div>
                    )}
                  </div>
                ) : (
                  <div className="assistant-doc-body edit-mode">
                    <textarea
                      className="assistant-md-editor"
                      value={memDraft[activeMemTab]}
                      onChange={(e) =>
                        setMemDraft((prev) => ({ ...prev, [activeMemTab]: e.target.value }))
                      }
                      placeholder={`# ${activeMemLabel}\n...`}
                      spellCheck={false}
                    />
                  </div>
                )}
                <footer className="assistant-doc-footer">
                  <span className="mono">
                    {isVi
                      ? `${lineCount} dòng · ${wordCount} từ · ${charCount} ký tự`
                      : `${lineCount} lines · ${wordCount} words · ${charCount} chars`}
                  </span>
                  <span>
                    {activeMemTab === "archive" ? (
                      isVi ? "Tệp lưu trữ chỉ đọc (quyền 0600)" : "Read-only archive (mode 0600)"
                    ) : (
                      <>
                        <kbd className="assistant-kbd">⌘S</kbd>
                        {isVi ? "để lưu" : "to save"}
                      </>
                    )}
                  </span>
                </footer>
              </div>
            ) : (
              <div className="assistant-doc-card wide">
                <AssistantSchedulesTab
                  embedded
                  models={models}
                  defaultModel={cfg.defaultModel}
                  onCountChange={(enabled, total) => setSchedulesCount({ enabled, total })}
                  onOpenCronThread={(scheduleId) => {
                    onOpenChatThread?.(`assistant:cron:${scheduleId}`);
                  }}
                  notify={notify}
                />
              </div>
            )}
          </div>
        </section>
      </div>
    );
  }

  return (
    <div className="settings-embedded-body">
      <div className="row" style={{ justifyContent: "flex-end" }}>
        <button type="button" className="btn" onClick={() => void load()}>
          <RefreshCw size={13} /> {t("common.refresh")}
        </button>
      </div>

      {activeTab === "settings" && (
        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="between">
              <strong>{t("assistant.overviewTitle")}</strong>
              <span className={`badge ${cfg.enabled ? "ready" : "paused"}`}>
                {cfg.enabled ? t("assistant.enabled") : t("assistant.disabled")}
              </span>
            </div>
            <div className="row" style={{ gap: 10, flexWrap: "wrap" }}>
              <label
                style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1, minWidth: 200 }}
              >
                <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                  {t("assistant.defaultModel")}
                </span>
                <select
                  className="select"
                  value={cfg.defaultModel}
                  onChange={(e) => setCfg({ ...cfg, defaultModel: e.target.value })}
                >
                  {modelOptions.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 160 }}>
                <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                  {t("assistant.reasoningEffort")}
                </span>
                <select
                  className="select"
                  value={cfg.defaultReasoningEffort ?? ""}
                  onChange={(e) =>
                    setCfg({ ...cfg, defaultReasoningEffort: e.target.value || null })
                  }
                >
                  <option value="">{t("assistant.effortDefault")}</option>
                  <option value="low">low</option>
                  <option value="medium">medium</option>
                  <option value="high">high</option>
                  <option value="xhigh">xhigh</option>
                </select>
              </label>
              <label
                style={{ display: "flex", flexDirection: "column", gap: 4, flex: 2, minWidth: 220 }}
              >
                <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                  {t("assistant.persona")}
                </span>
                <input
                  className="input"
                  placeholder={t("assistant.personaPlaceholder")}
                  value={cfg.personaPrompt ?? ""}
                  onChange={(e) => setCfg({ ...cfg, personaPrompt: e.target.value || null })}
                />
              </label>
            </div>
            <div className="row" style={{ gap: 18, flexWrap: "wrap", fontSize: 13 }}>
              <label className="row" style={{ gap: 6 }}>
                <input
                  type="checkbox"
                  checked={cfg.enabled}
                  onChange={(e) => setCfg({ ...cfg, enabled: e.target.checked })}
                />
                {t("assistant.enableAssistant")}
              </label>
              <label className="row" style={{ gap: 6 }}>
                <input
                  type="checkbox"
                  checked={Boolean(cfg.codexMcpEnabled)}
                  onChange={(e) => setCfg({ ...cfg, codexMcpEnabled: e.target.checked })}
                />
                {t("assistant.codexMcp")}
              </label>
              <label className="row" style={{ gap: 6 }}>
                <input
                  type="checkbox"
                  checked={cfg.memoryEnabled ?? true}
                  onChange={(e) => setCfg({ ...cfg, memoryEnabled: e.target.checked })}
                />
                {t("assistant.memoryHint")}
              </label>
              <label className="row" style={{ gap: 6 }}>
                <input
                  type="checkbox"
                  checked={cfg.skillsEnabled ?? true}
                  onChange={(e) => setCfg({ ...cfg, skillsEnabled: e.target.checked })}
                />
                {t("assistant.skills")}
              </label>
              <label className="row" style={{ gap: 6 }}>
                <input
                  type="checkbox"
                  checked={cfg.learningToolsEnabled ?? true}
                  onChange={(e) => setCfg({ ...cfg, learningToolsEnabled: e.target.checked })}
                />
                {t("assistant.learningTools")}
              </label>
              <label className="row" style={{ gap: 6, color: "var(--color-text-warning)" }}>
                <input
                  type="checkbox"
                  checked={Boolean(cfg.securityFullAccess)}
                  onChange={(e) => setCfg({ ...cfg, securityFullAccess: e.target.checked })}
                />
                <ShieldAlert size={14} /> {t("assistant.fullAccess")}
              </label>
            </div>
            {cfg.securityFullAccess && (
              <div style={{ fontSize: 12, color: "var(--color-text-error)" }}>
                {t("assistant.fullAccessWarn")}
              </div>
            )}
            <div className="row" style={{ justifyContent: "flex-end" }}>
              <button
                className="btn primary"
                onClick={async () => {
                  try {
                    await hubApi.saveAssistant(cfg);
                    notify(t("assistant.saved"));
                    await load();
                  } catch (e) {
                    notify(t("assistant.saveErr").replace("{e}", (e as Error).message));
                  }
                }}
              >
                <Save size={14} /> {t("assistant.saveBtn")}
              </button>
            </div>
          </div>

          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="between">
              <div>
                <strong>{t("assistant.tgTitle")}</strong>
                <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                  {t("assistant.tgDesc")}
                </div>
              </div>
              <span className={`badge ${tgRunning ? "ready" : "paused"}`}>
                {tgRunning
                  ? t("assistant.tgRunning").replace("{n}", String(tgProcessed))
                  : t("assistant.tgStopped")}
              </span>
            </div>

            <label className="between">
              <span style={{ fontSize: 13 }}>{t("assistant.tgAutoStart")}</span>
              <input
                type="checkbox"
                checked={tgEnabled}
                onChange={(e) => setTgEnabled(e.target.checked)}
              />
            </label>

            <div className="row" style={{ gap: 10, flexWrap: "wrap" }}>
              <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
                <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                  {t("assistant.tgBotToken")} {tgHasToken ? t("assistant.tgBotTokenSaved") : ""}
                </span>
                <input
                  className="input"
                  type="password"
                  value={tgTokenInput}
                  onChange={(e) => setTgTokenInput(e.target.value)}
                  placeholder="123456:ABC..."
                />
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
                <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                  {t("assistant.tgAllowedChats")}
                </span>
                <input
                  className="input"
                  value={tgChats}
                  onChange={(e) => setTgChats(e.target.value)}
                  placeholder="1681666674"
                />
              </label>
            </div>

            <div
              className="card"
              style={{
                background: "var(--color-background-control)",
                display: "flex",
                justifyContent: "space-between",
                alignItems: "center",
                flexWrap: "wrap",
                gap: 8,
              }}
            >
              <div style={{ fontSize: 13 }}>
                <div style={{ fontWeight: 600 }}>
                  <KeyRound size={13} /> {t("assistant.tgPairingTitle")}
                </div>
                {pairing?.active && pairing.code ? (
                  <div className="mono" style={{ marginTop: 4 }}>
                    {t("assistant.tgPairingSendCmd")} <strong>/pair {pairing.code}</strong>
                  </div>
                ) : pairing?.pairedChatId ? (
                  <div style={{ marginTop: 4, color: "var(--color-text-accent)" }}>
                    {t("assistant.tgPairingPaired")}{" "}
                    <span className="mono">{pairing.pairedChatId}</span>
                  </div>
                ) : (
                  <div style={{ marginTop: 4, color: "var(--color-text-tertiary)" }}>
                    {t("assistant.tgPairingHint")}
                  </div>
                )}
              </div>
              <div className="row" style={{ gap: 8 }}>
                {pairing?.active ? (
                  <button
                    className="btn danger"
                    onClick={async () => {
                      setPairing(await hubApi.cancelTelegramPairing());
                      notify(t("assistant.tgPairingCanceled"));
                    }}
                  >
                    {t("assistant.tgPairingCancel")}
                  </button>
                ) : (
                  <button
                    className="btn"
                    onClick={async () => {
                      const st = await hubApi.startTelegramPairing();
                      setPairing(st);
                      notify(t("assistant.tgPairingCreated").replace("{code}", st.code ?? ""));
                    }}
                  >
                    {t("assistant.tgPairingStart")}
                  </button>
                )}
              </div>
            </div>

            {tgError && (
              <div style={{ fontSize: 12, color: "var(--color-text-error)" }}>
                {t("assistant.tgLastError").replace("{e}", tgError)}
              </div>
            )}

            <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
              <button
                className="btn"
                onClick={async () => {
                  try {
                    if (tgRunning) await hubApi.stopTelegram();
                    else await hubApi.startTelegram();
                    await load();
                    notify(tgRunning ? t("assistant.tgStoppedToast") : t("assistant.tgStarted"));
                  } catch (e) {
                    notify(t("assistant.tgErr").replace("{e}", (e as Error).message));
                  }
                }}
              >
                {tgRunning ? t("assistant.tgStop") : t("assistant.tgStart")}
              </button>
              <button
                className="btn primary"
                onClick={async () => {
                  const ids = tgChats
                    .split(",")
                    .map((s) => Number(s.trim()))
                    .filter((n) => Number.isFinite(n) && n !== 0);
                  await hubApi.saveTelegram({
                    enabled: tgEnabled,
                    botToken: tgTokenInput.trim() || null,
                    allowedChatIds: ids,
                    defaultModel: tgModel.trim() || null,
                  });
                  setTgTokenInput("");
                  await load();
                  notify(t("assistant.tgSaved"));
                }}
              >
                <Save size={14} /> {t("assistant.tgSaveBtn")}
              </button>
            </div>
          </div>

          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 12 }}>
            <div className="card table-wrap">
              <div style={{ fontWeight: 600, marginBottom: 8 }}>
                {t("assistant.threadsTitle").replace("{n}", String(threads.length))}
              </div>
              {threads.length === 0 ? (
                <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                  {t("assistant.threadsEmpty")}
                </div>
              ) : (
                <table className="table">
                  <thead>
                    <tr>
                      <th>{t("assistant.colThread")}</th>
                      <th>{t("assistant.colModel")}</th>
                      <th>{t("assistant.colMsg")}</th>
                      <th>{t("assistant.colActions")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {pagedThreads.map((th) => (
                      <tr key={th.threadId}>
                        <td className="mono">{th.title}</td>
                        <td className="mono">{th.lastModel}</td>
                        <td className="mono">{th.messageCount}</td>
                        <td>
                          {confirmDeleteThreadId === th.threadId ? (
                            <div className="row" style={{ gap: 4 }}>
                              <button
                                className="btn danger"
                                onClick={async () => {
                                  try {
                                    await hubApi.deleteAssistantThread(th.threadId);
                                    setConfirmDeleteThreadId(null);
                                    notify(t("assistant.threadDeleted"));
                                    await load();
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
                                {t("assistant.confirmDelete")}
                              </button>
                              <button
                                className="btn"
                                onClick={() => setConfirmDeleteThreadId(null)}
                              >
                                {t("common.cancel")}
                              </button>
                            </div>
                          ) : (
                            <button
                              className="btn danger"
                              title={t("assistant.deleteThread")}
                              onClick={() => setConfirmDeleteThreadId(th.threadId)}
                            >
                              <Trash2 size={12} />
                            </button>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
              <PaginationBar
                compact
                totalItems={threads.length}
                page={threadsPage}
                pageSize={8}
                pageSizeOptions={[8]}
                onPageChange={setThreadsPage}
                isVi={isVi}
              />
            </div>

            <div className="card table-wrap">
              <div style={{ fontWeight: 600, marginBottom: 8 }}>
                {t("assistant.auditTitle").replace("{n}", String(audit.length))}
              </div>
              {audit.length === 0 ? (
                <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                  {t("assistant.auditEmpty")}
                </div>
              ) : (
                <table className="table">
                  <thead>
                    <tr>
                      <th>{t("assistant.colSource")}</th>
                      <th>{t("assistant.colAction")}</th>
                      <th>{t("assistant.colDetail")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {pagedAudit.map((a) => (
                      <tr key={a.id}>
                        <td>
                          <span className={`badge ${a.ok ? "ready" : "error"}`}>{a.source}</span>
                        </td>
                        <td className="mono">{a.action}</td>
                        <td className="mono">{a.detail}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
              <PaginationBar
                compact
                totalItems={audit.length}
                page={auditPage}
                pageSize={8}
                pageSizeOptions={[8]}
                onPageChange={setAuditPage}
                isVi={isVi}
              />
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
