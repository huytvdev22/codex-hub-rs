import { useEffect, useMemo, useState } from "react";
import { KeyRound, RefreshCw, Save, ShieldAlert, Trash2 } from "lucide-react";
import {
  AssistantAuditEntry,
  AssistantConfig,
  AssistantMemoryFiles,
  AssistantThread,
  hubApi,
  ModelItem,
  TelegramPairingState,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

type MemoryTab = "profile" | "preferences" | "notes";

const MEMORY_TABS: Array<{ id: MemoryTab; file: string }> = [
  { id: "profile", file: "profile.md" },
  { id: "preferences", file: "preferences.md" },
  { id: "notes", file: "notes.md" },
];

export function AssistantPage({ notify }: { notify: (msg: string) => void }) {
  const { t } = useI18n();
  const [cfg, setCfg] = useState<AssistantConfig>({
    enabled: true,
    defaultModel: "gemini/auto",
    defaultReasoningEffort: null,
    personaPrompt: null,
    maxHistoryTurns: 20,
    codexMcpEnabled: false,
    memoryEnabled: true,
    skillsEnabled: true,
    securityFullAccess: false,
  });
  const [models, setModels] = useState<ModelItem[]>([]);
  const [memory, setMemory] = useState<AssistantMemoryFiles | null>(null);
  const [activeMemTab, setActiveMemTab] = useState<MemoryTab>("profile");
  const [memDraft, setMemDraft] = useState<Record<MemoryTab, string>>({
    profile: "",
    preferences: "",
    notes: "",
  });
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
  const [confirmDeleteThreadId, setConfirmDeleteThreadId] = useState<string | null>(null);
  const [audit, setAudit] = useState<AssistantAuditEntry[]>([]);

  const load = async () => {
    try {
      const [a, tg, p, th, au, mdl, mem] = await Promise.all([
        hubApi.getAssistant(),
        hubApi.getTelegram(),
        hubApi.getTelegramPairingStatus().catch(() => null),
        hubApi.listAssistantThreads().catch(() => ({ data: [] })),
        hubApi.listAssistantAudit().catch(() => ({ data: [] })),
        hubApi.listModels().catch(() => ({ data: [] })),
        hubApi.getAssistantMemory().catch(() => null),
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

  return (
    <div className="page-container">
      <div className="between">
        <div>
          <h1 className="page-title">{t("assistant.title")}</h1>
          <p className="page-desc">{t("assistant.desc")}</p>
        </div>
        <button className="btn" onClick={() => void load()}>
          <RefreshCw size={14} /> {t("common.refresh")}
        </button>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between">
          <strong>{t("assistant.overviewTitle")}</strong>
          <span className={`badge ${cfg.enabled ? "ready" : "paused"}`}>
            {cfg.enabled ? t("assistant.enabled") : t("assistant.disabled")}
          </span>
        </div>
        <div className="row" style={{ gap: 10, flexWrap: "wrap" }}>
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1, minWidth: 200 }}>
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
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 2, minWidth: 220 }}>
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
          <label className="row" style={{ gap: 6, color: "var(--color-warning, #f59e0b)" }}>
            <input
              type="checkbox"
              checked={Boolean(cfg.securityFullAccess)}
              onChange={(e) => setCfg({ ...cfg, securityFullAccess: e.target.checked })}
            />
            <ShieldAlert size={14} /> {t("assistant.fullAccess")}
          </label>
        </div>
        {cfg.securityFullAccess && (
          <div style={{ fontSize: 12, color: "var(--color-danger)" }}>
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

      {memory && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
            <div>
              <strong>{t("assistant.memoryTitle")}</strong>
              <div className="mono" style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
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
          <textarea
            className="input mono"
            rows={8}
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
              <Save size={14} /> {t("assistant.memorySaveBtn").replace("{file}", activeMemFile)}
            </button>
          </div>
        </div>
      )}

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
            background: "var(--color-bg-elevated)",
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
              <div style={{ marginTop: 4, color: "var(--color-accent)" }}>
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
          <div style={{ fontSize: 12, color: "var(--color-danger)" }}>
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
                {threads.map((th) => (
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
                {audit.map((a) => (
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
        </div>
      </div>
    </div>
  );
}
