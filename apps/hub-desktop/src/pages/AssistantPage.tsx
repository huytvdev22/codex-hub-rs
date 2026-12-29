import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  Bot,
  CalendarClock,
  Eye,
  FolderOpen,
  KeyRound,
  MessageSquare,
  Pencil,
  Plus,
  Save,
  Search,
  Send,
  ShieldAlert,
  SlidersHorizontal,
  StickyNote,
  Trash2,
  UserRound,
  Users,
  X,
} from "lucide-react";
import { AgentIcon } from "../components/AgentIcon";
import { AssistantAgentsTab } from "../components/AssistantAgentsTab";
import { AssistantSchedulesTab } from "../components/AssistantSchedulesTab";
import { MarkdownView } from "../components/MarkdownView";
import { PaginationBar } from "../components/PaginationBar";
import {
  AgentProfileItem,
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

type PageTab = "agents" | "memory" | "schedules" | "settings";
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

function SettingsToggle({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className={`ui-switch ${checked ? "checked" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span className="ui-switch-thumb" />
    </button>
  );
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
  const [settingsSubTab, setSettingsSubTab] = useState<"assistant" | "telegram" | "activity">(
    "assistant",
  );
  const [activityTab, setActivityTab] = useState<"threads" | "audit">("threads");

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
  const [agents, setAgents] = useState<AgentProfileItem[]>([]);
  const [memoryScope, setMemoryScope] = useState<string>("shared");
  const memoryScopeRef = useRef(memoryScope);
  memoryScopeRef.current = memoryScope;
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

  const loadMemoryForScope = useCallback(
    async (scope: string) => {
      try {
        const mem = await hubApi.getAssistantMemory(scope);
        setMemory(mem);
        setMemDraft({
          profile: mem.profile,
          preferences: mem.preferences,
          notes: mem.notes,
        });
        setMemArchive(mem.archive || "");
      } catch (e) {
        notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
      }
    },
    [notify, t],
  );

  const loadAgents = useCallback(async () => {
    const res = await hubApi.listAssistantAgents().catch(() => ({ data: [] }));
    setAgents(res.data);
  }, []);

  const load = async () => {
    try {
      const curScope = memoryScopeRef.current;
      const [a, tg, p, th, au, mdl, mem, schedRes, agRes] = await Promise.all([
        hubApi.getAssistant(),
        hubApi.getTelegram(),
        hubApi.getTelegramPairingStatus().catch(() => null),
        hubApi.listAssistantThreads().catch(() => ({ data: [] })),
        hubApi.listAssistantAudit().catch(() => ({ data: [] })),
        hubApi.listModels().catch(() => ({ data: [] })),
        hubApi.getAssistantMemory(curScope).catch(() => null),
        hubApi.listSchedules().catch(() => ({ data: [] })),
        hubApi.listAssistantAgents().catch(() => ({ data: [] })),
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
      setAgents(agRes.data);
      if (mem) {
        setMemory(mem);
        setMemDraft({
          profile: mem.profile,
          preferences: mem.preferences,
          notes: mem.notes,
        });
        setMemArchive(mem.archive || "");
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
    if (initialTab === "agents" || initialTab === "memory" || initialTab === "schedules") {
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

  const defaultAgentId = useMemo(
    () => agents.find((a) => a.isDefault)?.id ?? agents[0]?.id ?? "",
    [agents],
  );
  const rootMemoryAgentId = useMemo(
    () => agents.find((a) => a.useRootMemory)?.id ?? defaultAgentId,
    [agents, defaultAgentId],
  );

  useEffect(() => {
    if (
      memoryScope !== "shared" &&
      agents.length > 0 &&
      !agents.some((a) => a.id === memoryScope)
    ) {
      setMemoryScope("shared");
      setActiveMemTab("profile");
    }
  }, [agents, memoryScope]);

  const scopedMemoryTabs = useMemo<
    Array<{ id: MemoryViewTab; file: string; labelVi: string; labelEn: string }>
  >(() => {
    if (memoryScope === "shared") {
      return [
        {
          id: "profile",
          file: "profile.md",
          labelVi: "Hồ sơ cá nhân (Chung)",
          labelEn: "Shared Profile",
        },
      ];
    }
    const usesRootMem = agents.find((a) => a.id === memoryScope)?.useRootMemory ?? false;
    return [
      {
        id: "preferences",
        file: usesRootMem ? "preferences.md" : "playbook.md",
        labelVi: usesRootMem ? "Quy tắc & Điều phối" : "Kinh nghiệm & Quy tắc nghề",
        labelEn: usesRootMem ? "Preferences" : "Specialist Playbook",
      },
      {
        id: "notes",
        file: "notes.md",
        labelVi: "Ghi chú dài hạn riêng",
        labelEn: "Scoped Notes",
      },
      {
        id: "archive",
        file: "archive.md",
        labelVi: "Lưu trữ riêng",
        labelEn: "Scoped Archive",
      },
    ];
  }, [agents, memoryScope]);

  const handleSelectMemoryScope = useCallback(
    (nextScope: string) => {
      setMemoryScope(nextScope);
      setActiveTab("memory");
      if (nextScope === "shared") {
        setActiveMemTab("profile");
      } else if (activeMemTab === "profile") {
        setActiveMemTab("preferences");
      }
      void loadMemoryForScope(nextScope);
    },
    [activeMemTab, loadMemoryForScope],
  );

  const activeMemMeta =
    scopedMemoryTabs.find((tab) => tab.id === activeMemTab) ??
    scopedMemoryTabs[0] ??
    MEMORY_TABS[0];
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
  const hasAnyMemDirtyRef = useRef(false);
  hasAnyMemDirtyRef.current = dirtyByTab.profile || dirtyByTab.preferences || dirtyByTab.notes;
  const lastFocusRefreshRef = useRef(0);

  // Tự đồng bộ âm thầm khi cửa sổ lấy lại focus nếu không có bản nháp chưa lưu.
  useEffect(() => {
    const onFocus = () => {
      if (hasAnyMemDirtyRef.current) return;
      const now = Date.now();
      if (now - lastFocusRefreshRef.current < 4000) return;
      lastFocusRefreshRef.current = now;
      void load();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  });
  const activeMemContent = activeMemTab === "archive" ? memArchive : memDraft[activeMemTab];

  const runMemorySearch = useCallback(
    async (rawQuery?: string) => {
      const q = (rawQuery ?? memSearchQuery).trim();
      if (!q) {
        setMemSearchHits(null);
        return;
      }
      try {
        const res = await hubApi.searchAssistantMemory(
          q,
          undefined,
          undefined,
          25,
          memoryScope === "shared" ? "all" : memoryScope,
        );
        setMemSearchHits(res.data);
        if (res.archive) setMemArchive(res.archive);
      } catch (e) {
        notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
      }
    },
    [memSearchQuery, memoryScope, notify, t],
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
      const saved = await hubApi.saveAssistantMemory(
        activeMemTab,
        memDraft[activeMemTab],
        memoryScope,
      );
      setMemory(saved);
      setMemDraft({
        profile: saved.profile,
        preferences: saved.preferences,
        notes: saved.notes,
      });
      if (saved.archive !== undefined) setMemArchive(saved.archive);
      notify(t("assistant.memorySaved").replace("{file}", activeMemFile));
    } catch (e) {
      notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
    } finally {
      setSavingMem(false);
    }
  }, [activeMemTab, activeMemFile, memDraft, memoryScope, notify, savingMem, t]);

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
    const targetAgent = memoryScope === "shared" ? defaultAgentId : memoryScope;
    try {
      await hubApi.rememberAssistantNote(note, undefined, targetAgent || undefined);
      setQuickNote("");
      setQuickOpen(false);
      notify(t("assistant.chat.rememberOk"));
      if (memoryScope === "shared" && defaultAgentId) {
        handleSelectMemoryScope(defaultAgentId);
      } else {
        await loadMemoryForScope(memoryScope);
      }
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
                {isVi ? "Đội ngũ" : "Specialists"}
              </div>
              <button
                type="button"
                className={`assistant-nav-item ${activeTab === "agents" ? "active" : ""}`}
                onClick={() => setActiveTab("agents")}
              >
                <Users size={15} className="assistant-nav-icon" />
                <span className="assistant-nav-text">
                  <span className="assistant-nav-title">
                    {isVi ? "Chuyên gia (Agents)" : "Specialists (Agents)"}
                  </span>
                  <span className="assistant-nav-sub">
                    {isVi ? "Bộ nhớ & đồ nghề riêng" : "Scoped memory & tools"}
                  </span>
                </span>
                <span className="assistant-count-pill">{agents.length}</span>
              </button>
            </div>

            <div className="assistant-nav-group">
              <div className="assistant-nav-group-label">
                {isVi ? "Bộ nhớ 2 tầng" : "2-Tier Memory"}
              </div>
              <div className="assistant-scope-pills">
                <button
                  type="button"
                  className={`assistant-scope-pill ${memoryScope === "shared" && activeTab === "memory" ? "active" : ""}`}
                  onClick={() => handleSelectMemoryScope("shared")}
                >
                  <UserRound size={12} /> <span>{isVi ? "Chung" : "Shared"}</span>
                </button>
                {agents.map((ag) => (
                  <button
                    key={ag.id}
                    type="button"
                    className={`assistant-scope-pill ${memoryScope === ag.id && activeTab === "memory" ? "active" : ""}`}
                    title={`${ag.name} (${ag.handle})`}
                    onClick={() => handleSelectMemoryScope(ag.id)}
                  >
                    <AgentIcon icon={ag.icon} size={12} /> <span>{ag.name}</span>
                  </button>
                ))}
              </div>
              {scopedMemoryTabs.map((tab) => {
                const content = tab.id === "archive" ? memArchive : memDraft[tab.id];
                const isActive = activeTab === "memory" && activeMemTab === tab.id;
                const isDirty = tab.id !== "archive" && dirtyByTab[tab.id];
                const subText =
                  tab.id === "archive"
                    ? `${tab.file} · ${isVi ? "Chỉ đọc" : "Read-only"}`
                    : `${tab.file} · ${countLines(content)} ${isVi ? "dòng" : "lines"}`;
                return (
                  <button
                    key={`${memoryScope}-${tab.id}`}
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
          </div>
        </aside>

        {/* Cột phải: Canvas tài liệu / Lịch chạy */}
        <section className="assistant-main">
          <header className="assistant-doc-header">
            {activeTab === "agents" ? (
              <div className="assistant-doc-title-group">
                <h1 className="assistant-doc-title">
                  {isVi ? "Đội ngũ Chuyên gia (Specialist Agents)" : "Specialist Agents"}
                </h1>
                <span className="assistant-file-pill">~/.codex-hub/agents.json</span>
              </div>
            ) : activeTab === "memory" ? (
              <>
                <div className="assistant-doc-title-group">
                  <h1 className="assistant-doc-title">{activeMemLabel}</h1>
                  {memoryScope !== "shared" && (() => {
                    const ag = agents.find((a) => a.id === memoryScope);
                    return ag ? (
                      <span className="badge ready" style={{ gap: 5 }}>
                        <AgentIcon icon={ag.icon} size={11} /> <span>{ag.name}</span>
                      </span>
                    ) : null;
                  })()}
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
                      const colonIdx = hit.tab.indexOf(":");
                      const hitScope =
                        colonIdx > 0
                          ? hit.tab.slice(0, colonIdx)
                          : hit.tab === "profile"
                            ? "shared"
                            : rootMemoryAgentId || "shared";
                      const rawFileKey = colonIdx > 0 ? hit.tab.slice(colonIdx + 1) : hit.tab;
                      const targetTab: MemoryViewTab =
                        rawFileKey === "profile"
                          ? "profile"
                          : rawFileKey === "preferences" || rawFileKey === "playbook"
                            ? "preferences"
                            : "notes";
                      return (
                        <button
                          key={`${hit.tab}-${hit.entryId}`}
                          type="button"
                          className="assistant-search-hit"
                          onClick={() => {
                            setMemoryScope(hitScope);
                            setActiveTab("memory");
                            setActiveMemTab(targetTab);
                            setMemViewMode("preview");
                            void loadMemoryForScope(hitScope);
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

            {activeTab === "agents" ? (
              <div className="assistant-doc-card wide">
                <AssistantAgentsTab
                  agents={agents}
                  models={models}
                  defaultModel={cfg.defaultModel}
                  isVi={isVi}
                  onAgentsChanged={loadAgents}
                  onOpenAgentMemory={(agentId) => {
                    setMemoryScope(agentId);
                    setActiveMemTab("preferences");
                    setActiveTab("memory");
                    void loadMemoryForScope(agentId);
                  }}
                  notify={notify}
                />
              </div>
            ) : activeTab === "memory" ? (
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
                  agents={agents}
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
      {activeTab === "settings" && (
        <div className="asst-settings-stack">
          <div
            className="asst-settings-tabs"
            role="tablist"
            aria-label={isVi ? "Mục cấu hình trợ lý" : "Assistant settings sections"}
          >
            <button
              type="button"
              role="tab"
              aria-selected={settingsSubTab === "assistant"}
              className={`asst-settings-tab ${settingsSubTab === "assistant" ? "active" : ""}`}
              onClick={() => setSettingsSubTab("assistant")}
            >
              <Bot size={14} />
              <span>{isVi ? "Trợ lý" : "Assistant"}</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={settingsSubTab === "telegram"}
              className={`asst-settings-tab ${settingsSubTab === "telegram" ? "active" : ""}`}
              onClick={() => setSettingsSubTab("telegram")}
            >
              <Send size={14} />
              <span>Telegram Bridge</span>
              {tgRunning && <span className="asst-settings-dot" aria-hidden="true" />}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={settingsSubTab === "activity"}
              className={`asst-settings-tab ${settingsSubTab === "activity" ? "active" : ""}`}
              onClick={() => setSettingsSubTab("activity")}
            >
              <MessageSquare size={14} />
              <span>{isVi ? "Hội thoại & Nhật ký" : "Threads & Audit"}</span>
              <span className="asst-settings-count">{threads.length}</span>
            </button>
          </div>

          {settingsSubTab === "assistant" && (
            <div className="asst-settings-panel">
              <div className="settings-section">
                <div className="settings-section-head">
                  <div className="asst-section-title-group">
                    <span className="settings-section-label">
                      {isVi ? "Cấu hình chung" : "General"}
                    </span>
                    <span className={`badge ${cfg.enabled ? "ready" : "paused"}`}>
                      {cfg.enabled ? t("assistant.enabled") : t("assistant.disabled")}
                    </span>
                  </div>
                  <button
                    type="button"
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

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.enableAssistant")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Cho phép trò chuyện qua Trợ lý trên Desktop và Telegram."
                        : "Allow chatting with the Assistant on Desktop and Telegram."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <SettingsToggle
                      checked={cfg.enabled}
                      onChange={(next) => setCfg({ ...cfg, enabled: next })}
                      label={t("assistant.enableAssistant")}
                    />
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.defaultModel")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Model ưu tiên khi tạo cuộc trò chuyện trợ lý mới."
                        : "Default model used for new assistant conversations."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <select
                      className="select settings-control-select asst-settings-select"
                      value={cfg.defaultModel}
                      onChange={(e) => setCfg({ ...cfg, defaultModel: e.target.value })}
                    >
                      {modelOptions.map((opt) => (
                        <option key={opt.id} value={opt.id}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.reasoningEffort")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Mức suy luận mặc định cho các model hỗ trợ Thinking."
                        : "Default reasoning effort for Thinking-capable models."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <select
                      className="select settings-control-select asst-settings-select"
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
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.persona")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Chỉ dẫn ngắn về phong cách phản hồi áp dụng mặc định."
                        : "Short tone or instruction hint applied by default."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <input
                      className="input asst-settings-input"
                      placeholder={t("assistant.personaPlaceholder")}
                      value={cfg.personaPrompt ?? ""}
                      onChange={(e) => setCfg({ ...cfg, personaPrompt: e.target.value || null })}
                    />
                  </div>
                </div>
              </div>

              <div className="settings-section">
                <div className="settings-section-head">
                  <span className="settings-section-label">
                    {isVi ? "Khả năng & Bảo mật" : "Capabilities & Security"}
                  </span>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.codexMcp")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Kết nối công cụ từ Codex MCP khi thực thi tác vụ."
                        : "Expose tools from Codex MCP during task execution."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <SettingsToggle
                      checked={Boolean(cfg.codexMcpEnabled)}
                      onChange={(next) => setCfg({ ...cfg, codexMcpEnabled: next })}
                      label={t("assistant.codexMcp")}
                    />
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.memoryHint")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Tự động nạp gợi ý từ bộ nhớ dài hạn (Markdown/FTS5)."
                        : "Automatically inject hints from long-term Markdown/FTS5 memory."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <SettingsToggle
                      checked={cfg.memoryEnabled ?? true}
                      onChange={(next) => setCfg({ ...cfg, memoryEnabled: next })}
                      label={t("assistant.memoryHint")}
                    />
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.skills")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Cho phép Trợ lý đọc và áp dụng các Skills đang bật."
                        : "Allow the Assistant to read and apply enabled Skills."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <SettingsToggle
                      checked={cfg.skillsEnabled ?? true}
                      onChange={(next) => setCfg({ ...cfg, skillsEnabled: next })}
                      label={t("assistant.skills")}
                    />
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.learningTools")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Cho phép tự ghi nhớ (Memory), tạo Skill và lập lịch Cron."
                        : "Allow updating Memory, creating Skills, and scheduling Cron jobs."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <SettingsToggle
                      checked={cfg.learningToolsEnabled ?? true}
                      onChange={(next) => setCfg({ ...cfg, learningToolsEnabled: next })}
                      label={t("assistant.learningTools")}
                    />
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title asst-row-warn-title">
                      <ShieldAlert size={14} />
                      <span>{t("assistant.fullAccess")}</span>
                    </div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Cho phép bỏ qua giới hạn an toàn khi thực thi công cụ qua MCP."
                        : "Allow bypassing safety restrictions when executing tools via MCP."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <SettingsToggle
                      checked={Boolean(cfg.securityFullAccess)}
                      onChange={(next) => setCfg({ ...cfg, securityFullAccess: next })}
                      label={t("assistant.fullAccess")}
                    />
                  </div>
                </div>

                {cfg.securityFullAccess && (
                  <div className="asst-warn-strip" role="alert">
                    <ShieldAlert size={14} />
                    <span>{t("assistant.fullAccessWarn")}</span>
                  </div>
                )}
              </div>
            </div>
          )}

          {settingsSubTab === "telegram" && (
            <div className="asst-settings-panel">
              <div className="settings-section">
                <div className="settings-section-head">
                  <div className="asst-section-title-group">
                    <span className="settings-section-label">{t("assistant.tgTitle")}</span>
                    <span className={`badge ${tgRunning ? "ready" : "paused"}`}>
                      {tgRunning
                        ? t("assistant.tgRunning").replace("{n}", String(tgProcessed))
                        : t("assistant.tgStopped")}
                    </span>
                  </div>
                  <div className="asst-section-actions">
                    <button
                      type="button"
                      className="btn"
                      onClick={async () => {
                        try {
                          if (tgRunning) await hubApi.stopTelegram();
                          else await hubApi.startTelegram();
                          await load();
                          notify(
                            tgRunning ? t("assistant.tgStoppedToast") : t("assistant.tgStarted"),
                          );
                        } catch (e) {
                          notify(t("assistant.tgErr").replace("{e}", (e as Error).message));
                        }
                      }}
                    >
                      {tgRunning ? t("assistant.tgStop") : t("assistant.tgStart")}
                    </button>
                    <button
                      type="button"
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
                <p className="asst-section-note">{t("assistant.tgDesc")}</p>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.tgAutoStart")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Tự động kết nối bot Telegram khi Gateway khởi động."
                        : "Automatically launch the Telegram bot when Gateway starts."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <SettingsToggle
                      checked={tgEnabled}
                      onChange={setTgEnabled}
                      label={t("assistant.tgAutoStart")}
                    />
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.tgBotToken")}</div>
                    <div className="settings-row-desc">
                      {tgHasToken
                        ? isVi
                          ? "Đã lưu an toàn — bỏ trống nếu muốn giữ nguyên token hiện tại."
                          : "Saved securely — leave blank to keep the current token."
                        : isVi
                          ? "Nhập Bot Token từ @BotFather (lưu bảo mật quyền 0600)."
                          : "Enter your @BotFather token (stored with 0600 permissions)."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <input
                      className="input asst-settings-input mono"
                      type="password"
                      value={tgTokenInput}
                      onChange={(e) => setTgTokenInput(e.target.value)}
                      placeholder="123456:ABC..."
                    />
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title">{t("assistant.tgAllowedChats")}</div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Chỉ các Chat ID này mới được phép gửi lệnh tới trợ lý."
                        : "Only these Chat IDs are permitted to message the assistant."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <input
                      className="input asst-settings-input mono"
                      value={tgChats}
                      onChange={(e) => setTgChats(e.target.value)}
                      placeholder="1681666674"
                    />
                  </div>
                </div>

                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title asst-row-icon-title">
                      <KeyRound size={14} />
                      <span>{t("assistant.tgPairingTitle")}</span>
                    </div>
                    {pairing?.active && pairing.code ? (
                      <div className="settings-row-desc">
                        {t("assistant.tgPairingSendCmd")}{" "}
                        <strong className="mono">/pair {pairing.code}</strong>
                      </div>
                    ) : pairing?.pairedChatId ? (
                      <div className="settings-row-desc asst-pairing-ok">
                        {t("assistant.tgPairingPaired")}{" "}
                        <span className="mono">{pairing.pairedChatId}</span>
                      </div>
                    ) : (
                      <div className="settings-row-desc">{t("assistant.tgPairingHint")}</div>
                    )}
                  </div>
                  <div className="settings-row-control">
                    {pairing?.active ? (
                      <button
                        type="button"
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
                        type="button"
                        className="btn"
                        onClick={async () => {
                          const st = await hubApi.startTelegramPairing();
                          setPairing(st);
                          notify(
                            t("assistant.tgPairingCreated").replace("{code}", st.code ?? ""),
                          );
                        }}
                      >
                        {t("assistant.tgPairingStart")}
                      </button>
                    )}
                  </div>
                </div>

                {tgError && (
                  <div className="asst-warn-strip" role="alert">
                    <ShieldAlert size={14} />
                    <span>{t("assistant.tgLastError").replace("{e}", tgError)}</span>
                  </div>
                )}
              </div>
            </div>
          )}

          {settingsSubTab === "activity" && (
            <div className="asst-settings-panel">
              <div className="asst-activity-bar">
                <button
                  type="button"
                  className={`models-pill-btn ${activityTab === "threads" ? "active" : ""}`}
                  onClick={() => setActivityTab("threads")}
                >
                  <span>{isVi ? "Threads gần đây" : "Recent threads"}</span>
                  <span className="models-pill-count">{threads.length}</span>
                </button>
                <button
                  type="button"
                  className={`models-pill-btn ${activityTab === "audit" ? "active" : ""}`}
                  onClick={() => setActivityTab("audit")}
                >
                  <span>{isVi ? "Activity Audit" : "Activity Audit"}</span>
                  <span className="models-pill-count">{audit.length}</span>
                </button>
              </div>

              {activityTab === "threads" ? (
                <div className="asst-table-surface">
                  {threads.length === 0 ? (
                    <div className="providers-empty">{t("assistant.threadsEmpty")}</div>
                  ) : (
                    <div className="table-wrap">
                      <table className="table asst-table">
                        <thead>
                          <tr>
                            <th>{t("assistant.colThread")}</th>
                            <th>{t("assistant.colModel")}</th>
                            <th style={{ width: 68 }}>{t("assistant.colMsg")}</th>
                            <th style={{ width: 140, textAlign: "right" }}>
                              {t("assistant.colActions")}
                            </th>
                          </tr>
                        </thead>
                        <tbody>
                          {pagedThreads.map((th) => (
                            <tr key={th.threadId}>
                              <td>
                                {onOpenChatThread ? (
                                  <button
                                    type="button"
                                    className="asst-thread-link"
                                    onClick={() => onOpenChatThread(th.threadId)}
                                    title={th.title}
                                  >
                                    {th.title}
                                  </button>
                                ) : (
                                  <span className="asst-thread-text">{th.title}</span>
                                )}
                              </td>
                              <td className="mono asst-cell-muted">{th.lastModel}</td>
                              <td className="mono asst-cell-muted">{th.messageCount}</td>
                              <td style={{ textAlign: "right" }}>
                                {confirmDeleteThreadId === th.threadId ? (
                                  <div
                                    className="row"
                                    style={{ gap: 6, justifyContent: "flex-end" }}
                                  >
                                    <button
                                      type="button"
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
                                      type="button"
                                      className="btn"
                                      onClick={() => setConfirmDeleteThreadId(null)}
                                    >
                                      {t("common.cancel")}
                                    </button>
                                  </div>
                                ) : (
                                  <button
                                    type="button"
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
                    </div>
                  )}
                  <div className="asst-table-foot">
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
                </div>
              ) : (
                <div className="asst-table-surface">
                  {audit.length === 0 ? (
                    <div className="providers-empty">{t("assistant.auditEmpty")}</div>
                  ) : (
                    <div className="table-wrap">
                      <table className="table asst-table">
                        <thead>
                          <tr>
                            <th style={{ width: 108 }}>{t("assistant.colSource")}</th>
                            <th style={{ width: 160 }}>{t("assistant.colAction")}</th>
                            <th>{t("assistant.colDetail")}</th>
                          </tr>
                        </thead>
                        <tbody>
                          {pagedAudit.map((a) => (
                            <tr key={a.id}>
                              <td>
                                <span className={`badge ${a.ok ? "ready" : "error"}`}>
                                  {a.source}
                                </span>
                              </td>
                              <td className="mono asst-cell-muted">{a.action}</td>
                              <td className="mono asst-audit-detail">{a.detail}</td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  )}
                  <div className="asst-table-foot">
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
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
