import { useEffect, useMemo, useState } from "react";
import {
  Brain,
  CalendarClock,
  KeyRound,
  Plus,
  RefreshCw,
  Save,
  Search,
  ShieldAlert,
  Trash2,
} from "lucide-react";
import { AssistantSchedulesTab } from "../components/AssistantSchedulesTab";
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

const MEMORY_TABS: Array<{ id: MemoryViewTab; file: string }> = [
  { id: "profile", file: "profile.md" },
  { id: "preferences", file: "preferences.md" },
  { id: "notes", file: "notes.md" },
  { id: "archive", file: "archive.md" },
];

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
  const [memSearchQuery, setMemSearchQuery] = useState("");
  const [memSearchHits, setMemSearchHits] = useState<MemorySearchHitItem[] | null>(null);
  const [quickNote, setQuickNote] = useState("");
  const [savingMem, setSavingMem] = useState(false);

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
      const [a, tg, p, th, au, mdl, mem, memMeta] = await Promise.all([
        hubApi.getAssistant(),
        hubApi.getTelegram(),
        hubApi.getTelegramPairingStatus().catch(() => null),
        hubApi.listAssistantThreads().catch(() => ({ data: [] })),
        hubApi.listAssistantAudit().catch(() => ({ data: [] })),
        hubApi.listModels().catch(() => ({ data: [] })),
        hubApi.getAssistantMemory().catch(() => null),
        hubApi.searchAssistantMemory("", undefined, undefined, 10).catch(() => null),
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

  const activeMemFile = MEMORY_TABS.find((tab) => tab.id === activeMemTab)?.file ?? "profile.md";

  const runMemorySearch = async () => {
    try {
      const res = await hubApi.searchAssistantMemory(memSearchQuery.trim());
      setMemSearchHits(res.data);
      setMemArchive(res.archive || "");
    } catch (e) {
      notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
    }
  };

  const handleQuickRemember = async () => {
    const note = quickNote.trim();
    if (!note) return;
    try {
      await hubApi.rememberAssistantNote(note);
      setQuickNote("");
      notify(t("assistant.chat.rememberOk"));
      await load();
      if (memSearchHits !== null) await runMemorySearch();
    } catch (e) {
      notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
    }
  };

  return (
    <div className={isSettingsMode ? "settings-embedded-body" : "page-container"}>
      {isSettingsMode ? (
        <div className="row" style={{ justifyContent: "flex-end" }}>
          <button type="button" className="btn" onClick={() => void load()}>
            <RefreshCw size={13} /> {t("common.refresh")}
          </button>
        </div>
      ) : (
        <div className="between" style={{ flexWrap: "wrap", gap: 10 }}>
          <div>
            <h1 className="page-title">{t("assistant.title")}</h1>
            <p className="page-desc">{t("assistant.desc")}</p>
          </div>
          <div className="row" style={{ gap: 8 }}>
            <div className="tabs">
              <button
                type="button"
                className={`tab-btn ${activeTab === "memory" ? "active" : ""}`}
                onClick={() => setActiveTab("memory")}
              >
                <Brain size={13} style={{ verticalAlign: "-2px", marginRight: 5 }} />
                {t("assistant.tabMemory")}
              </button>
              <button
                type="button"
                className={`tab-btn ${activeTab === "schedules" ? "active" : ""}`}
                onClick={() => setActiveTab("schedules")}
              >
                <CalendarClock size={13} style={{ verticalAlign: "-2px", marginRight: 5 }} />
                {t("assistant.tabSchedules")}
              </button>
            </div>
            <button className="btn" onClick={() => void load()}>
              <RefreshCw size={14} /> {t("common.refresh")}
            </button>
          </div>
        </div>
      )}

      {activeTab === "memory" && (
        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
              <input
                className="input"
                style={{ flex: 1, minWidth: 220 }}
                placeholder={t("assistant.mem.quickPlaceholder")}
                value={quickNote}
                onChange={(e) => setQuickNote(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void handleQuickRemember();
                }}
              />
              <button type="button" className="btn primary" onClick={() => void handleQuickRemember()}>
                <Plus size={14} /> {t("assistant.mem.quickBtn")}
              </button>
            </div>
            <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
              <input
                className="input"
                style={{ flex: 1, minWidth: 220 }}
                placeholder={t("assistant.mem.searchPlaceholder")}
                value={memSearchQuery}
                onChange={(e) => setMemSearchQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void runMemorySearch();
                }}
              />
              <button type="button" className="btn" onClick={() => void runMemorySearch()}>
                <Search size={14} /> {t("assistant.mem.searchBtn")}
              </button>
              {memSearchHits !== null && (
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    setMemSearchQuery("");
                    setMemSearchHits(null);
                  }}
                >
                  {t("common.cancel")}
                </button>
              )}
            </div>
            {memSearchHits !== null && (
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                {memSearchHits.length === 0 ? (
                  <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                    {t("assistant.mem.searchEmpty")}
                  </div>
                ) : (
                  memSearchHits.map((hit) => (
                    <div key={`${hit.tab}-${hit.entryId}`} className="mem-hit-row">
                      <div className="row" style={{ gap: 5 }}>
                        <span className="badge neutral">{hit.tab}.md</span>
                        {hit.tag && <span className="badge ready">#{hit.tag}</span>}
                        {hit.status !== "active" && (
                          <span className="badge warning">{hit.status}</span>
                        )}
                      </div>
                      <div style={{ fontSize: 13 }}>{hit.content}</div>
                    </div>
                  ))
                )}
              </div>
            )}
          </div>

          {memory && (
            <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
                <div>
                  <strong>{t("assistant.memoryTitle")}</strong>
                  <div
                    className="mono"
                    style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}
                  >
                    {t("assistant.memoryDesc").replace("{dir}", memory.memoryDir)}
                  </div>
                </div>
                <div className="tabs">
                  {MEMORY_TABS.map((tab) => (
                    <button
                      key={tab.id}
                      className={`tab-btn ${activeMemTab === tab.id ? "active" : ""}`}
                      onClick={() => setActiveMemTab(tab.id)}
                    >
                      {tab.file}
                    </button>
                  ))}
                </div>
              </div>

              {activeMemTab === "archive" ? (
                <textarea
                  className="input mono"
                  style={{ height: "auto", padding: 10 }}
                  rows={12}
                  readOnly
                  value={memArchive || t("assistant.mem.archiveEmpty")}
                />
              ) : (
                <>
                  <textarea
                    className="input mono"
                    style={{ height: "auto", padding: 10 }}
                    rows={12}
                    value={memDraft[activeMemTab]}
                    onChange={(e) =>
                      setMemDraft((prev) => ({ ...prev, [activeMemTab]: e.target.value }))
                    }
                  />
                  <div className="row" style={{ justifyContent: "flex-end" }}>
                    <button
                      className="btn primary"
                      disabled={savingMem}
                      onClick={async () => {
                        setSavingMem(true);
                        try {
                          const saved = await hubApi.saveAssistantMemory(
                            activeMemTab,
                            memDraft[activeMemTab],
                          );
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
                      }}
                    >
                      <Save size={14} />{" "}
                      {t("assistant.memorySaveBtn").replace("{file}", activeMemFile)}
                    </button>
                  </div>
                </>
              )}
            </div>
          )}
        </div>
      )}

      {activeTab === "schedules" && (
        <AssistantSchedulesTab
          models={models}
          defaultModel={cfg.defaultModel}
          onOpenCronThread={(scheduleId) => {
            onOpenChatThread?.(`assistant:cron:${scheduleId}`);
          }}
          notify={notify}
        />
      )}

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
