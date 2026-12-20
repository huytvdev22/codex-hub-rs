import { useEffect, useState } from "react";
import { KeyRound, RefreshCw, Save, ShieldAlert } from "lucide-react";
import {
  AssistantAuditEntry,
  AssistantConfig,
  AssistantThread,
  hubApi,
  TelegramPairingState,
} from "../lib/api";

export function AssistantPage({ notify }: { notify: (msg: string) => void }) {
  const [cfg, setCfg] = useState<AssistantConfig>({
    enabled: true,
    defaultModel: "gemini/auto",
    personaPrompt: null,
    maxHistoryTurns: 20,
    codexMcpEnabled: false,
    memoryEnabled: true,
    skillsEnabled: true,
    securityFullAccess: false,
  });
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
  const [audit, setAudit] = useState<AssistantAuditEntry[]>([]);

  const load = async () => {
    try {
      const [a, t, p, th, au] = await Promise.all([
        hubApi.getAssistant(),
        hubApi.getTelegram(),
        hubApi.getTelegramPairingStatus().catch(() => null),
        hubApi.listAssistantThreads().catch(() => ({ data: [] })),
        hubApi.listAssistantAudit().catch(() => ({ data: [] })),
      ]);
      setCfg({
        enabled: a.enabled,
        defaultModel: a.defaultModel,
        personaPrompt: a.personaPrompt,
        maxHistoryTurns: a.maxHistoryTurns,
        codexMcpEnabled: Boolean(a.codexMcpEnabled),
        memoryEnabled: a.memoryEnabled ?? true,
        skillsEnabled: a.skillsEnabled ?? true,
        securityFullAccess: Boolean(a.securityFullAccess),
      });
      setTgEnabled(t.enabled);
      setTgRunning(t.running);
      setTgHasToken(t.hasBotToken);
      setTgChats(t.allowedChatIds.join(", "));
      setTgModel(t.defaultModel ?? "gemini/auto");
      setTgProcessed(t.processedMessages);
      setTgError(t.lastError);
      if (p) setPairing(p);
      setThreads(th.data);
      setAudit(au.data);
    } catch (e) {
      notify(`Lỗi tải Assistant: ${(e as Error).message}`);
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

  return (
    <div className="page-container">
      <div className="between">
        <div>
          <h1 className="page-title">Assistant &amp; Telegram</h1>
          <p className="page-desc">
            Trung tâm điều khiển Assistant in-process, ghép đôi Telegram (`/pair`), bảo mật Full
            access và nhật ký hoạt động.
          </p>
        </div>
        <button className="btn" onClick={() => void load()}>
          <RefreshCw size={14} /> Làm mới
        </button>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between">
          <strong>Overview &amp; Security</strong>
          <span className={`badge ${cfg.enabled ? "ready" : "paused"}`}>
            {cfg.enabled ? "Enabled" : "Disabled"}
          </span>
        </div>
        <div className="row" style={{ gap: 10, flexWrap: "wrap" }}>
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Default Model</span>
            <input
              className="input"
              value={cfg.defaultModel}
              onChange={(e) => setCfg({ ...cfg, defaultModel: e.target.value })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 2 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Persona</span>
            <input
              className="input"
              placeholder="Ví dụ: Trả lời ngắn gọn bằng Tiếng Việt."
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
            Bật Assistant
          </label>
          <label className="row" style={{ gap: 6 }}>
            <input
              type="checkbox"
              checked={Boolean(cfg.codexMcpEnabled)}
              onChange={(e) => setCfg({ ...cfg, codexMcpEnabled: e.target.checked })}
            />
            Codex MCP
          </label>
          <label className="row" style={{ gap: 6 }}>
            <input
              type="checkbox"
              checked={cfg.memoryEnabled ?? true}
              onChange={(e) => setCfg({ ...cfg, memoryEnabled: e.target.checked })}
            />
            Memory Hint
          </label>
          <label className="row" style={{ gap: 6 }}>
            <input
              type="checkbox"
              checked={cfg.skillsEnabled ?? true}
              onChange={(e) => setCfg({ ...cfg, skillsEnabled: e.target.checked })}
            />
            Skills
          </label>
          <label className="row" style={{ gap: 6, color: "var(--color-warning, #f59e0b)" }}>
            <input
              type="checkbox"
              checked={Boolean(cfg.securityFullAccess)}
              onChange={(e) => setCfg({ ...cfg, securityFullAccess: e.target.checked })}
            />
            <ShieldAlert size={14} /> Full access
          </label>
        </div>
        {cfg.securityFullAccess && (
          <div style={{ fontSize: 12, color: "var(--color-danger)" }}>
            Cảnh báo: Chế độ Full access cho phép Assistant thao tác quyền cao qua MCP khi được nối.
          </div>
        )}
        <div className="row" style={{ justifyContent: "flex-end" }}>
          <button
            className="btn primary"
            onClick={async () => {
              await hubApi.saveAssistant(cfg);
              notify("Đã lưu cấu hình Assistant.");
              await load();
            }}
          >
            <Save size={14} /> Lưu Assistant
          </button>
        </div>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between">
          <div>
            <strong>Telegram Bridge &amp; Pairing</strong>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Chạy in-process (không sinh daemon mồ côi). Bot token lưu bảo mật quyền 0600.
            </div>
          </div>
          <span className={`badge ${tgRunning ? "ready" : "paused"}`}>
            {tgRunning ? `Running · ${tgProcessed} msg` : "Stopped"}
          </span>
        </div>

        <label className="between">
          <span style={{ fontSize: 13 }}>Tự khởi động Telegram Bridge cùng Gateway</span>
          <input
            type="checkbox"
            checked={tgEnabled}
            onChange={(e) => setTgEnabled(e.target.checked)}
          />
        </label>

        <div className="row" style={{ gap: 10, flexWrap: "wrap" }}>
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              Bot Token {tgHasToken ? "(đã lưu — bỏ trống để giữ nguyên)" : ""}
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
              Allowed Chat IDs (cách nhau dấu phẩy)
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
              <KeyRound size={13} /> Ghép đôi nhanh (Telegram Pairing)
            </div>
            {pairing?.active && pairing.code ? (
              <div className="mono" style={{ marginTop: 4 }}>
                Gửi lệnh này vào bot Telegram: <strong>/pair {pairing.code}</strong>
              </div>
            ) : pairing?.pairedChatId ? (
              <div style={{ marginTop: 4, color: "var(--color-accent)" }}>
                Đã ghép đôi Chat ID: <span className="mono">{pairing.pairedChatId}</span>
              </div>
            ) : (
              <div style={{ marginTop: 4, color: "var(--color-text-tertiary)" }}>
                Tạo mã 6 ký tự (hiệu lực 10 phút) để thêm Chat ID tự động.
              </div>
            )}
          </div>
          <div className="row" style={{ gap: 8 }}>
            {pairing?.active ? (
              <button
                className="btn danger"
                onClick={async () => {
                  setPairing(await hubApi.cancelTelegramPairing());
                  notify("Đã hủy mã ghép đôi.");
                }}
              >
                Hủy mã
              </button>
            ) : (
              <button
                className="btn"
                onClick={async () => {
                  const st = await hubApi.startTelegramPairing();
                  setPairing(st);
                  notify(`Đã tạo mã ghép đôi: /pair ${st.code}`);
                }}
              >
                Tạo mã ghép đôi
              </button>
            )}
          </div>
        </div>

        {tgError && (
          <div style={{ fontSize: 12, color: "var(--color-danger)" }}>Lỗi gần nhất: {tgError}</div>
        )}

        <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
          <button
            className="btn"
            onClick={async () => {
              try {
                if (tgRunning) await hubApi.stopTelegram();
                else await hubApi.startTelegram();
                await load();
                notify(tgRunning ? "Đã dừng Telegram Bridge." : "Đã bật Telegram Bridge.");
              } catch (e) {
                notify(`Lỗi Telegram: ${(e as Error).message}`);
              }
            }}
          >
            {tgRunning ? "Stop Telegram" : "Start Telegram"}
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
              notify("Đã lưu cấu hình Telegram.");
            }}
          >
            <Save size={14} /> Lưu Telegram
          </button>
        </div>
      </div>

      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 12 }}>
        <div className="card table-wrap">
          <div style={{ fontWeight: 600, marginBottom: 8 }}>Threads gần đây ({threads.length})</div>
          {threads.length === 0 ? (
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>Chưa có thread.</div>
          ) : (
            <table className="table">
              <thead>
                <tr>
                  <th>Thread</th>
                  <th>Model</th>
                  <th>Msg</th>
                </tr>
              </thead>
              <tbody>
                {threads.map((t) => (
                  <tr key={t.threadId}>
                    <td className="mono">{t.title}</td>
                    <td className="mono">{t.lastModel}</td>
                    <td className="mono">{t.messageCount}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>

        <div className="card table-wrap">
          <div style={{ fontWeight: 600, marginBottom: 8 }}>Activity Audit ({audit.length})</div>
          {audit.length === 0 ? (
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Chưa có nhật ký hoạt động.
            </div>
          ) : (
            <table className="table">
              <thead>
                <tr>
                  <th>Nguồn</th>
                  <th>Hành động</th>
                  <th>Chi tiết</th>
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
