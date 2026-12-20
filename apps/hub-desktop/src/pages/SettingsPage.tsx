import { useEffect, useState } from "react";
import { Pause, Play, Save } from "lucide-react";
import { HealthzResponse, hubApi, HubSettings } from "../lib/api";

export function SettingsPage({ notify }: { notify: (msg: string) => void }) {
  const [settings, setSettings] = useState<HubSettings | null>(null);
  const [health, setHealth] = useState<HealthzResponse | null>(null);
  const [asstModel, setAsstModel] = useState("gemini/auto");
  const [asstPersona, setAsstPersona] = useState("");
  const [tgEnabled, setTgEnabled] = useState(false);
  const [tgRunning, setTgRunning] = useState(false);
  const [tgHasToken, setTgHasToken] = useState(false);
  const [tgTokenInput, setTgTokenInput] = useState("");
  const [tgChats, setTgChats] = useState("");
  const [tgModel, setTgModel] = useState("gemini/auto");
  const [tgProcessed, setTgProcessed] = useState(0);
  const [tgError, setTgError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const load = async () => {
    try {
      const [s, h, a, t] = await Promise.all([
        hubApi.getSettings(),
        hubApi.healthz(),
        hubApi.getAssistant(),
        hubApi.getTelegram(),
      ]);
      setSettings(s);
      setHealth(h);
      setAsstModel(a.defaultModel);
      setAsstPersona(a.personaPrompt ?? "");
      setTgEnabled(t.enabled);
      setTgRunning(t.running);
      setTgHasToken(t.hasBotToken);
      setTgChats(t.allowedChatIds.join(", "));
      setTgModel(t.defaultModel ?? "gemini/auto");
      setTgProcessed(t.processedMessages);
      setTgError(t.lastError);
    } catch (e) {
      notify(`Lỗi tải settings: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const handleSave = async () => {
    if (!settings) return;
    setSaving(true);
    try {
      const saved = await hubApi.saveSettings(settings);
      setSettings(saved);
      notify("Đã lưu cấu hình `~/.codex-hub/config.json`.");
    } catch (e) {
      notify(`Lỗi lưu cấu hình: ${(e as Error).message}`);
    } finally {
      setSaving(false);
    }
  };

  if (!settings) {
    return <div className="page-container">Đang tải cấu hình...</div>;
  }

  return (
    <div className="page-container" style={{ maxWidth: "var(--settings-width)" }}>
      <div>
        <h1 className="page-title">Settings</h1>
        <p className="page-desc">
          Điều chỉnh Low-resource mode (trần 3 tab / 2 tab idle), tắt âm trình duyệt và điều khiển
          gateway cục bộ.
        </p>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between">
          <div>
            <div style={{ fontWeight: 600 }}>Trạng thái Gateway</div>
            <div className="mono" style={{ color: "var(--color-text-tertiary)" }}>
              http://{settings.host}:{settings.port} · activeTurns={health?.activeTurns ?? 0}
            </div>
          </div>
          <div className="row">
            <span className={`badge ${health?.draining ? "cooldown" : "ready"}`}>
              {health?.draining ? "Draining" : "Running"}
            </span>
            <button
              className="btn"
              onClick={async () => {
                if (health?.draining) await hubApi.resume();
                else await hubApi.drain();
                await load();
              }}
            >
              {health?.draining ? <Play size={13} /> : <Pause size={13} />}
              {health?.draining ? "Resume" : "Drain"}
            </button>
          </div>
        </div>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <label className="between">
          <div>
            <div style={{ fontWeight: 500 }}>Low-resource mode</div>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Giới hạn số tab Chrome và tự evict tab idle khi RAM trống xuống thấp.
            </div>
          </div>
          <input
            type="checkbox"
            checked={settings.lowResource.enabled}
            onChange={(e) =>
              setSettings({
                ...settings,
                lowResource: { ...settings.lowResource, enabled: e.target.checked },
              })
            }
          />
        </label>

        <div className="row">
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Max total tabs</span>
            <input
              className="input"
              type="number"
              min={1}
              max={16}
              value={settings.lowResource.maxTotalTabs}
              onChange={(e) =>
                setSettings({
                  ...settings,
                  lowResource: { ...settings.lowResource, maxTotalTabs: Number(e.target.value) || 3 },
                })
              }
              style={{ width: 120 }}
            />
          </label>

          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Max idle tabs</span>
            <input
              className="input"
              type="number"
              min={0}
              max={16}
              value={settings.lowResource.maxIdleTabs}
              onChange={(e) =>
                setSettings({
                  ...settings,
                  lowResource: { ...settings.lowResource, maxIdleTabs: Number(e.target.value) || 2 },
                })
              }
              style={{ width: 120 }}
            />
          </label>

          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Min free RAM (MB)</span>
            <input
              className="input"
              type="number"
              min={256}
              value={settings.lowResource.minFreeRamMb}
              onChange={(e) =>
                setSettings({
                  ...settings,
                  lowResource: {
                    ...settings.lowResource,
                    minFreeRamMb: Number(e.target.value) || 1024,
                  },
                })
              }
              style={{ width: 140 }}
            />
          </label>
        </div>

        <label className="between">
          <div>
            <div style={{ fontWeight: 500 }}>Mute browser audio</div>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Tắt âm toàn bộ tab trình duyệt chạy nền.
            </div>
          </div>
          <input
            type="checkbox"
            checked={settings.muteBrowserAudio}
            onChange={(e) => setSettings({ ...settings, muteBrowserAudio: e.target.checked })}
          />
        </label>

        <div className="row">
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Server Port</span>
            <input
              className="input"
              type="number"
              value={settings.port}
              onChange={(e) => setSettings({ ...settings, port: Number(e.target.value) || 17841 })}
              style={{ width: 130 }}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Default Model</span>
            <input
              className="input"
              value={settings.defaultModel}
              onChange={(e) => setSettings({ ...settings, defaultModel: e.target.value })}
            />
          </label>
        </div>

        <div className="row" style={{ justifyContent: "flex-end" }}>
          <button className="btn primary" disabled={saving} onClick={() => void handleSave()}>
            <Save size={14} /> {saving ? "Đang lưu..." : "Lưu cấu hình"}
          </button>
        </div>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between">
          <div>
            <div style={{ fontWeight: 600 }}>In-Process Assistant &amp; Telegram Bridge</div>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Chạy cùng tiến trình gateway (không daemon mồ côi). Token lưu bảo mật quyền 0600.
            </div>
          </div>
          <span className={`badge ${tgRunning ? "ready" : "paused"}`}>
            {tgRunning ? `Running · ${tgProcessed} msg` : "Stopped"}
          </span>
        </div>

        <div className="row">
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              Assistant Default Model
            </span>
            <input
              className="input"
              value={asstModel}
              onChange={(e) => setAsstModel(e.target.value)}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 2 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              Persona / Instructions (tùy chọn)
            </span>
            <input
              className="input"
              value={asstPersona}
              onChange={(e) => setAsstPersona(e.target.value)}
              placeholder="Ví dụ: Trả lời ngắn gọn bằng Tiếng Việt."
            />
          </label>
        </div>

        <label className="between">
          <span style={{ fontSize: 13 }}>Bật tự khởi động Telegram Bridge</span>
          <input
            type="checkbox"
            checked={tgEnabled}
            onChange={(e) => setTgEnabled(e.target.checked)}
          />
        </label>

        <div className="row">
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

        {tgError && (
          <div style={{ fontSize: 12, color: "var(--color-danger)" }}>Lỗi gần nhất: {tgError}</div>
        )}

        <div className="row" style={{ justifyContent: "flex-end" }}>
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
              try {
                await hubApi.saveAssistant({
                  enabled: true,
                  defaultModel: asstModel.trim() || "gemini/auto",
                  personaPrompt: asstPersona.trim() || null,
                  maxHistoryTurns: 20,
                });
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
                notify("Đã lưu cấu hình Assistant & Telegram.");
              } catch (e) {
                notify(`Lỗi lưu: ${(e as Error).message}`);
              }
            }}
          >
            <Save size={14} /> Lưu Assistant &amp; Telegram
          </button>
        </div>
      </div>
    </div>
  );
}
