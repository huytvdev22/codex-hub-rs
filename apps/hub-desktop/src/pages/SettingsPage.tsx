import { useEffect, useState } from "react";
import { Pause, Play, RefreshCw, Save, Sparkles, Stethoscope, Trash2, XCircle } from "lucide-react";
import {
  DoctorReport,
  HealthzResponse,
  hubApi,
  HubSettings,
  UiState,
  UpdateCheckResult,
  UpdaterSettings,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

export function SettingsPage({
  notify,
  uiState,
  onChangeUiState,
  onReopenOnboarding,
}: {
  notify: (msg: string) => void;
  uiState?: UiState;
  onChangeUiState?: (next: UiState) => void;
  onReopenOnboarding?: () => void;
}) {
  const { t } = useI18n();
  const [settings, setSettings] = useState<HubSettings | null>(null);
  const [health, setHealth] = useState<HealthzResponse | null>(null);
  const [doctor, setDoctor] = useState<DoctorReport | null>(null);
  const [updater, setUpdater] = useState<UpdaterSettings | null>(null);
  const [updateCheck, setUpdateCheck] = useState<UpdateCheckResult | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [saving, setSaving] = useState(false);

  const load = async () => {
    try {
      const [s, h, u] = await Promise.all([
        hubApi.getSettings(),
        hubApi.healthz(),
        hubApi.getUpdaterSettings().catch(() => null),
      ]);
      setSettings(s);
      setHealth(h);
      if (u) setUpdater(u);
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
        <h1 className="page-title">{t("settings.title")}</h1>
        <p className="page-desc">{t("settings.desc")}</p>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
          <div>
            <div style={{ fontWeight: 600 }}>Trạng thái Gateway</div>
            <div className="mono" style={{ color: "var(--color-text-tertiary)" }}>
              http://{settings.host}:{settings.port} · activeTurns={health?.activeTurns ?? 0} ·
              httpActiveTurns={health?.httpActiveTurns ?? 0}
            </div>
          </div>
          <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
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
            <button
              className="btn danger"
              onClick={async () => {
                const res = await hubApi.cancelAllTurns();
                notify(res.message);
                await load();
              }}
            >
              <XCircle size={13} /> Cancel all active turns
            </button>
            <button
              className="btn"
              onClick={async () => {
                try {
                  const rep = await hubApi.runDoctor();
                  setDoctor(rep);
                  notify(rep.ok ? "Doctor: Hệ thống khỏe mạnh!" : "Doctor phát hiện cảnh báo.");
                } catch (e) {
                  notify(`Lỗi Doctor: ${(e as Error).message}`);
                }
              }}
            >
              <Stethoscope size={13} /> Doctor
            </button>
          </div>
        </div>

        {doctor && (
          <div
            className="card"
            style={{ background: "var(--color-bg-elevated)", fontSize: 12, lineHeight: 1.6 }}
          >
            <div>
              <strong>Doctor Report:</strong>{" "}
              <span className={`badge ${doctor.ok ? "ready" : "cooldown"}`}>
                {doctor.ok ? "OK" : `${doctor.warnings.length} warning(s)`}
              </span>
            </div>
            <div className="mono">
              OS: {doctor.os} · Browsers: {doctor.browserCount} · Profiles: {doctor.profileCount} ·
              Codex: {doctor.codexConnected ? "Connected" : "Disconnected"}
            </div>
            {doctor.warnings.map((w) => (
              <div key={w} style={{ color: "var(--color-danger)" }}>
                - {w}
              </div>
            ))}
          </div>
        )}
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

        <div className="row" style={{ flexWrap: "wrap", gap: 10 }}>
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
              style={{ width: 110 }}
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
              style={{ width: 110 }}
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
              style={{ width: 130 }}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Stall Timeout (s)</span>
            <input
              className="input"
              type="number"
              min={30}
              max={1800}
              value={settings.stallTimeoutSec}
              onChange={(e) =>
                setSettings({ ...settings, stallTimeoutSec: Number(e.target.value) || 180 })
              }
              style={{ width: 130 }}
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

        <div className="row" style={{ flexWrap: "wrap", gap: 10 }}>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Server Port</span>
            <input
              className="input"
              type="number"
              value={settings.port}
              onChange={(e) => setSettings({ ...settings, port: Number(e.target.value) || 17841 })}
              style={{ width: 120 }}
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
          <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Connector Name</span>
            <input
              className="input"
              value={settings.connectorName ?? "Codex Hub"}
              onChange={(e) => setSettings({ ...settings, connectorName: e.target.value })}
            />
          </label>
        </div>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <strong>Cài đặt nâng cao &amp; Experimental</strong>
        <label className="between">
          <span style={{ fontSize: 13 }}>showBrowserDuringTurns (hiện Chrome khi chạy turn)</span>
          <input
            type="checkbox"
            checked={Boolean(settings.showBrowserDuringTurns)}
            onChange={(e) =>
              setSettings({ ...settings, showBrowserDuringTurns: e.target.checked })
            }
          />
        </label>
        <label className="between">
          <span style={{ fontSize: 13 }}>useSavedChats (lưu lịch sử chat trên nền tảng web)</span>
          <input
            type="checkbox"
            checked={settings.useSavedChats ?? true}
            onChange={(e) => setSettings({ ...settings, useSavedChats: e.target.checked })}
          />
        </label>
        <label className="between">
          <span style={{ fontSize: 13 }}>experimentalBiggerContext</span>
          <input
            type="checkbox"
            checked={Boolean(settings.experimentalBiggerContext)}
            onChange={(e) =>
              setSettings({ ...settings, experimentalBiggerContext: e.target.checked })
            }
          />
        </label>
        <label className="between">
          <span style={{ fontSize: 13 }}>experimentalSkillAttachments</span>
          <input
            type="checkbox"
            checked={Boolean(settings.experimentalSkillAttachments)}
            onChange={(e) =>
              setSettings({ ...settings, experimentalSkillAttachments: e.target.checked })
            }
          />
        </label>
        <label className="between">
          <span style={{ fontSize: 13 }}>experimentalFreshConversationPerTurn</span>
          <input
            type="checkbox"
            checked={Boolean(settings.experimentalFreshConversationPerTurn)}
            onChange={(e) =>
              setSettings({ ...settings, experimentalFreshConversationPerTurn: e.target.checked })
            }
          />
        </label>
        <label className="between">
          <div>
            <div style={{ fontSize: 13 }}>Disable Codex auto-compact</div>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Đồng bộ `model_auto_compact_token_limit = 0` trong `~/.codex/config.toml`.
            </div>
          </div>
          <input
            type="checkbox"
            checked={Boolean(settings.disableCodexAutoCompact)}
            onChange={async (e) => {
              const disabled = e.target.checked;
              setSettings({ ...settings, disableCodexAutoCompact: disabled });
              try {
                const res = await hubApi.setCodexAutoCompact(disabled);
                notify(res.message);
              } catch (err) {
                notify(`Lỗi cập nhật auto-compact: ${(err as Error).message}`);
              }
            }}
          />
        </label>

        <div className="between" style={{ marginTop: 6 }}>
          <button
            className="btn danger"
            onClick={async () => {
              try {
                const res = await hubApi.disconnectCodex();
                notify(res.message);
              } catch (e) {
                notify(`Lỗi gỡ tích hợp Codex: ${(e as Error).message}`);
              }
            }}
          >
            <Trash2 size={13} /> Uninstall Codex Integration
          </button>
          <button className="btn primary" disabled={saving} onClick={() => void handleSave()}>
            <Save size={14} /> {saving ? t("common.loading") : t("common.save")}
          </button>
        </div>
      </div>

      {uiState && onChangeUiState && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between">
            <strong>{t("settings.uiOsTitle")}</strong>
            {onReopenOnboarding && (
              <button className="btn" onClick={onReopenOnboarding}>
                <Sparkles size={13} /> {t("settings.reopenOnboarding")}
              </button>
            )}
          </div>
          <label className="between">
            <span style={{ fontSize: 13 }}>{t("settings.language")}</span>
            <select
              className="input"
              style={{ width: 150 }}
              value={uiState.language}
              onChange={(e) =>
                onChangeUiState({
                  ...uiState,
                  language: e.target.value === "en" ? "en" : "vi",
                })
              }
            >
              <option value="vi">Tiếng Việt</option>
              <option value="en">English</option>
            </select>
          </label>
          <label className="between">
            <div>
              <div style={{ fontSize: 13 }}>{t("settings.autoStart")}</div>
              <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                {t("settings.autoStartDesc")}
              </div>
            </div>
            <input
              type="checkbox"
              checked={uiState.autoStart}
              onChange={(e) => onChangeUiState({ ...uiState, autoStart: e.target.checked })}
            />
          </label>
        </div>
      )}

      {updater && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
            <strong>{t("settings.updaterTitle")}</strong>
            <button
              className="btn primary"
              disabled={checkingUpdate}
              onClick={async () => {
                setCheckingUpdate(true);
                try {
                  const res = await hubApi.checkForUpdates();
                  setUpdateCheck(res);
                  notify(res.statusMessage);
                } catch (e) {
                  notify(`Lỗi kiểm tra cập nhật: ${(e as Error).message}`);
                } finally {
                  setCheckingUpdate(false);
                }
              }}
            >
              <RefreshCw size={13} /> {checkingUpdate ? t("common.loading") : t("settings.updaterCheck")}
            </button>
          </div>
          <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
            {t("settings.updaterNoKey")}
          </div>
          <div className="row" style={{ gap: 10, flexWrap: "wrap" }}>
            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                {t("settings.updaterChannel")}
              </span>
              <select
                className="input"
                style={{ width: 130 }}
                value={updater.channel}
                onChange={async (e) => {
                  const next = { ...updater, channel: e.target.value };
                  setUpdater(await hubApi.saveUpdaterSettings(next));
                }}
              >
                <option value="stable">stable</option>
                <option value="beta">beta</option>
              </select>
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
              <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                GitHub Repo (owner/repo)
              </span>
              <input
                className="input"
                value={updater.repo}
                onChange={(e) => setUpdater({ ...updater, repo: e.target.value })}
                onBlur={async () => {
                  const saved = await hubApi.saveUpdaterSettings(updater);
                  setUpdater(saved);
                }}
              />
            </label>
          </div>
          <label className="between" style={{ fontSize: 13 }}>
            <span>{t("settings.updaterAutoCheck")}</span>
            <input
              type="checkbox"
              checked={updater.autoCheck}
              onChange={async (e) => {
                const next = { ...updater, autoCheck: e.target.checked };
                setUpdater(await hubApi.saveUpdaterSettings(next));
              }}
            />
          </label>
          {updateCheck && (
            <div className="card" style={{ fontSize: 12, display: "flex", flexDirection: "column", gap: 6 }}>
              <div className="between">
                <span className="mono">
                  v{updateCheck.currentVersion} → {updateCheck.latestVersion ?? "—"}
                </span>
                <span className={`badge ${updateCheck.updateAvailable ? "cooldown" : "ready"}`}>
                  {updateCheck.signingKeyConfigured ? "Signed" : "Manual"}
                </span>
              </div>
              <div>{updateCheck.statusMessage}</div>
              <div className="row" style={{ gap: 8 }}>
                {updateCheck.releaseUrl && (
                  <a
                    className="btn"
                    href={updateCheck.releaseUrl}
                    target="_blank"
                    rel="noreferrer"
                    style={{ textDecoration: "none" }}
                  >
                    GitHub Releases
                  </a>
                )}
                {updateCheck.latestVersion && updateCheck.updateAvailable && (
                  <button
                    className="btn"
                    onClick={async () => {
                      const saved = await hubApi.ignoreUpdateVersion(updateCheck.latestVersion);
                      setUpdater(saved);
                      setUpdateCheck({ ...updateCheck, ignored: true, updateAvailable: false });
                      notify("Đã bỏ qua phiên bản này.");
                    }}
                  >
                    {t("settings.updaterIgnore")}
                  </button>
                )}
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
