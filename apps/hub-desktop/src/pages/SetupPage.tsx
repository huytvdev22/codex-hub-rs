import { useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  Eye,
  EyeOff,
  LogIn,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { DetectedBrowser, FailoverSettings, hubApi, ProfileItem, StorageReport } from "../lib/api";
import { useI18n } from "../lib/i18n";

const PROVIDERS = [
  { id: "gemini", name: "Google Gemini", available: true },
  { id: "chatgpt", name: "ChatGPT Web", available: true },
  { id: "claude", name: "Claude Web", available: true },
  { id: "ai-studio", name: "Google AI Studio", available: true },
  { id: "duck-ai", name: "Duck.ai", available: true },
  { id: "m365-copilot", name: "M365 Copilot", available: true },
];

export function SetupPage({
  notify,
  gatewayStartupError,
}: {
  notify: (msg: string) => void;
  gatewayStartupError?: string | null;
}) {
  const { t } = useI18n();
  const [selectedProvider, setSelectedProvider] = useState("gemini");
  const [profiles, setProfiles] = useState<ProfileItem[]>([]);
  const [browsers, setBrowsers] = useState<DetectedBrowser[]>([]);
  const [headedMap, setHeadedMap] = useState<Record<string, boolean>>({});
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [newId, setNewId] = useState("");
  const [newName, setNewName] = useState("");
  const [bundlePass, setBundlePass] = useState("");
  const [overwriteImport, setOverwriteImport] = useState(false);
  const [codexStatus, setCodexStatus] = useState<{
    connected: boolean;
    configPath: string;
    currentBaseUrl: string | null;
    expectedBaseUrl: string;
    subagentProtocol: string;
    warning: string | null;
  } | null>(null);
  const [replaceRoute, setReplaceRoute] = useState(true);
  const [subagentMode, setSubagentMode] = useState("compatibility-v1");
  const [failover, setFailover] = useState<FailoverSettings | null>(null);
  const [storage, setStorage] = useState<StorageReport | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const formatBytes = (b: number) => {
    if (b >= 1024 * 1024 * 1024) return `${(b / (1024 * 1024 * 1024)).toFixed(2)} GB`;
    if (b >= 1024 * 1024) return `${(b / (1024 * 1024)).toFixed(1)} MB`;
    if (b >= 1024) return `${(b / 1024).toFixed(1)} KB`;
    return `${b} B`;
  };

  const toggleProviderInList = (list: string[], id: string) =>
    list.includes(id) ? list.filter((x) => x !== id) : [...list, id];

  const load = async () => {
    try {
      const [pRes, bRes, cRes, fRes, sRes] = await Promise.all([
        hubApi.listProfiles(),
        hubApi.listBrowsers(),
        hubApi.getCodexStatus().catch(() => null),
        hubApi.getFailover().catch(() => null),
        hubApi.getStorage().catch(() => null),
      ]);
      setProfiles(pRes.data);
      setBrowsers(bRes.data);
      if (cRes) {
        setCodexStatus(cRes);
        setSubagentMode(cRes.subagentProtocol || "compatibility-v1");
      }
      if (fRes) setFailover(fRes);
      if (sRes) setStorage(sRes);
    } catch (e) {
      notify(`Lỗi nạp dữ liệu: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const hasLoginInProgress = profiles.some((p) => p.loginInProgress);
  useEffect(() => {
    if (!hasLoginInProgress) return;
    const timer = window.setInterval(() => void load(), 2500);
    return () => window.clearInterval(timer);
  }, [hasLoginInProgress]);

  const visibleProfiles = profiles.filter((p) => p.provider === selectedProvider);

  const runAction = async (key: string, fn: () => Promise<unknown>, okMsg: string) => {
    setBusy(key);
    try {
      await fn();
      notify(okMsg);
      await load();
    } catch (e) {
      notify(`Lỗi: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  };

  const handleAdd = async (e: React.FormEvent) => {
    e.preventDefault();
    const id = newId.trim().toLowerCase();
    if (!id) return;
    await runAction(
      "create",
      () => hubApi.createProfile(selectedProvider, id, newName.trim() || undefined),
      `Đã tạo profile ${selectedProvider}/${id}`,
    );
    setNewId("");
    setNewName("");
  };

  const statusLabel = (p: ProfileItem) => {
    if (p.loginInProgress || p.status === "signing_in") return "Signing in...";
    if (p.status === "paused") return "Paused";
    if (p.status === "signed_out") return "Signed out";
    if (p.status === "cooldown") {
      if (p.resetAtMs) {
        const d = new Date(p.resetAtMs);
        return `Cooldown · ${d.getHours().toString().padStart(2, "0")}:${d.getMinutes().toString().padStart(2, "0")}`;
      }
      return "Cooldown";
    }
    return "Ready";
  };

  return (
    <div className="page-container">
      <div className="between">
        <div>
          <h1 className="page-title">{t("setup.title")}</h1>
          <p className="page-desc">{t("setup.desc")}</p>
        </div>
        <button className="btn" onClick={() => void load()}>
          <RefreshCw size={14} /> {t("common.refresh")}
        </button>
      </div>

      {!gatewayStartupError && browsers.length === 0 && (
        <div className="banner-warn">
          <div className="row">
            <AlertTriangle size={16} />
            <span>
              Chưa tìm thấy Chrome / Edge / Brave / Chromium trên máy. Tải Chrome for Testing portable
              vào `~/.codex-hub/browser/`.
            </span>
          </div>
          <button
            className="btn primary"
            disabled={busy === "install-browser"}
            onClick={() =>
              void runAction(
                "install-browser",
                () => hubApi.installBrowser(),
                "Đã cài đặt Chrome for Testing thành công!",
              )
            }
          >
            <Download size={14} /> {busy === "install-browser" ? "Đang tải..." : "Tải Chrome for Testing"}
          </button>
        </div>
      )}

      <div className="split-setup">
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ fontSize: 11, color: "var(--color-text-tertiary)", padding: "0 8px 6px" }}>
            PROVIDERS
          </div>
          {PROVIDERS.map((prov) => {
            const count = profiles.filter((p) => p.provider === prov.id && !p.disabled).length;
            return (
              <button
                key={prov.id}
                className={`provider-row ${selectedProvider === prov.id ? "active" : ""}`}
                disabled={!prov.available}
                onClick={() => setSelectedProvider(prov.id)}
              >
                <span>{prov.name}</span>
                <span className={`badge ${prov.available ? (count > 0 ? "ready" : "neutral") : "neutral"}`}>
                  {prov.available ? `${count} ready` : "Chặng 5"}
                </span>
              </button>
            );
          })}
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          <form className="card row" onSubmit={(e) => void handleAdd(e)}>
            <input
              className="input"
              placeholder="profile_id (vd: work)"
              value={newId}
              onChange={(e) => setNewId(e.target.value)}
              style={{ width: 170 }}
            />
            <input
              className="input"
              placeholder="Tên hiển thị (tùy chọn)"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              style={{ flex: 1, minWidth: 160 }}
            />
            <button className="btn primary" type="submit" disabled={!newId.trim() || busy === "create"}>
              <Plus size={14} /> Thêm profile
            </button>
          </form>

          {visibleProfiles.length === 0 ? (
            <div className="card" style={{ color: "var(--color-text-secondary)" }}>
              Chưa có profile nào cho {selectedProvider}. Hãy tạo profile ở trên rồi bấm{" "}
              <strong>Sign in</strong>.
            </div>
          ) : (
            <div className="profiles-grid">
              {visibleProfiles.map((p) => {
                const key = `${p.provider}/${p.id}`;
                const isHeaded = Boolean(headedMap[key]);
                return (
                  <div key={key} className="profile-card">
                    <div className="between">
                      <div>
                        <div style={{ fontWeight: 600 }}>{p.displayName}</div>
                        <div className="mono" style={{ color: "var(--color-text-tertiary)" }}>
                          {key}
                        </div>
                      </div>
                      <span
                        className={`badge ${p.loginInProgress ? "cooldown" : p.status}`}
                      >
                        {statusLabel(p)}
                      </span>
                    </div>

                    {p.sessionRefreshDue && !p.loginInProgress && (
                      <div
                        className="banner-warn"
                        style={{ padding: "8px 10px", fontSize: 12 }}
                      >
                        <span>{t("setup.sessionDue")}</span>
                        <button
                          className="btn"
                          style={{ height: 26, padding: "0 8px", fontSize: 11 }}
                          disabled={busy === `snooze:${key}`}
                          onClick={() =>
                            void runAction(
                              `snooze:${key}`,
                              () => hubApi.snoozeProfileRefreshReminder(p.provider, p.id),
                              `Đã gia hạn nhắc làm mới phiên 48h cho ${key}.`,
                            )
                          }
                        >
                          {t("setup.snooze48h")}
                        </button>
                      </div>
                    )}

                    {p.loginInProgress && (
                      <div
                        style={{
                          fontSize: 12,
                          color: "var(--color-text-secondary)",
                          background: "var(--color-surface-elevated)",
                          border: "1px solid var(--color-border)",
                          borderRadius: 8,
                          padding: "8px 10px",
                        }}
                      >
                        Đang mở Chrome đăng nhập — đăng nhập xong hãy bấm{" "}
                        <strong>Hoàn tất &amp; Đóng Chrome</strong> bên dưới (hoặc đóng Chrome bằng
                        Cmd+Q).
                      </div>
                    )}

                    <div className="row">
                      {p.loginInProgress ? (
                        <button
                          className="btn primary"
                          disabled={busy === `login-done:${key}`}
                          onClick={() =>
                            void runAction(
                              `login-done:${key}`,
                              async () => {
                                await hubApi.completeLogin(p.provider, p.id);
                                try {
                                  await hubApi.refreshModels(p.provider, p.id);
                                } catch {
                                  // Bỏ qua lỗi fetch model nhẹ để không làm hỏng bước lưu phiên.
                                }
                              },
                              `Đã đóng Chrome đăng nhập và cập nhật trạng thái sẵn sàng cho ${key}.`,
                            )
                          }
                        >
                          <CheckCircle2 size={13} /> Hoàn tất &amp; Đóng Chrome
                        </button>
                      ) : (
                        <button
                          className="btn primary"
                          disabled={busy === `login:${key}`}
                          onClick={() =>
                            void runAction(
                              `login:${key}`,
                              () => hubApi.loginProfile(p.provider, p.id),
                              `Đã mở Chrome đăng nhập cho ${key}. Xong hãy bấm 'Hoàn tất & Đóng Chrome'.`,
                            )
                          }
                        >
                          <LogIn size={13} /> Sign in
                        </button>
                      )}

                      <button
                        className="btn"
                        disabled={busy === `mode:${key}`}
                        onClick={() => {
                          const nextMode = isHeaded ? "headless-new" : "headed";
                          void runAction(
                            `mode:${key}`,
                            async () => {
                              await hubApi.setWindowMode(p.provider, p.id, nextMode);
                              setHeadedMap((m) => ({ ...m, [key]: nextMode === "headed" }));
                            },
                            `Đã chuyển ${key} sang ${nextMode}`,
                          );
                        }}
                      >
                        {isHeaded ? <EyeOff size={13} /> : <Eye size={13} />}
                        {isHeaded ? "Hide Browser" : "Show Browser"}
                      </button>

                      <button
                        className="btn"
                        disabled={busy === `fetch:${key}`}
                        onClick={() =>
                          void runAction(
                            `fetch:${key}`,
                            () => hubApi.refreshModels(p.provider, p.id),
                            `Đã quét danh sách model cho ${key}`,
                          )
                        }
                      >
                        <RefreshCw size={13} /> Fetch Models
                      </button>

                      <button
                        className="btn"
                        disabled={busy === `toggle:${key}`}
                        onClick={() =>
                          void runAction(
                            `toggle:${key}`,
                            () =>
                              p.disabled
                                ? hubApi.resumeProfile(p.provider, p.id)
                                : hubApi.pauseProfile(p.provider, p.id),
                            p.disabled ? `Đã kích hoạt ${key}` : `Đã tạm dừng ${key}`,
                          )
                        }
                      >
                        {p.disabled ? <Play size={13} /> : <Pause size={13} />}
                        {p.disabled ? "Resume" : "Pause"}
                      </button>

                      {confirmDelete === key ? (
                        <button
                          className="btn danger"
                          disabled={busy === `del:${key}`}
                          onClick={() => {
                            setConfirmDelete(null);
                            void runAction(
                              `del:${key}`,
                              () => hubApi.deleteProfile(p.provider, p.id),
                              `Đã xóa sạch ${key}`,
                            );
                          }}
                        >
                          <Trash2 size={13} /> Xác nhận xóa
                        </button>
                      ) : (
                        <button className="btn" onClick={() => setConfirmDelete(key)}>
                          <Trash2 size={13} /> Delete
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between">
          <div>
            <div style={{ fontWeight: 600 }}>Codex CLI Integration (`~/.codex/config.toml`)</div>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Tự động gắn route <code>openai_base_url</code> kèm rollback journal khôi phục nguyên
              trạng khi ngắt kết nối.
            </div>
          </div>
          <span className={`badge ${codexStatus?.connected ? "ready" : "paused"}`}>
            {codexStatus?.connected ? "Connected" : "Disconnected"}
          </span>
        </div>

        {codexStatus && (
          <div className="mono" style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
            {codexStatus.configPath} → {codexStatus.currentBaseUrl ?? "(mặc định OpenAI)"}
          </div>
        )}
        {codexStatus?.warning && (
          <div style={{ fontSize: 12, color: "var(--color-warning)" }}>{codexStatus.warning}</div>
        )}

        <div className="row" style={{ flexWrap: "wrap", gap: 10 }}>
          <label className="row" style={{ fontSize: 12, gap: 6 }}>
            <span>Subagents:</span>
            <select
              className="select"
              value={subagentMode}
              onChange={(e) => setSubagentMode(e.target.value)}
            >
              <option value="compatibility-v1">compatibility-v1</option>
              <option value="native">native</option>
            </select>
          </label>
          <label className="row" style={{ fontSize: 12, gap: 6 }}>
            <input
              type="checkbox"
              checked={replaceRoute}
              onChange={(e) => setReplaceRoute(e.target.checked)}
            />
            Thay thế `openai_base_url` cũ nếu có
          </label>
          {codexStatus?.connected ? (
            <button
              className="btn"
              disabled={busy === "codex-disc"}
              onClick={() =>
                void runAction(
                  "codex-disc",
                  () => hubApi.disconnectCodex(),
                  "Đã gỡ route khỏi ~/.codex/config.toml và khôi phục cấu hình cũ.",
                )
              }
            >
              Disconnect Codex CLI
            </button>
          ) : (
            <button
              className="btn primary"
              disabled={busy === "codex-conn"}
              onClick={() =>
                void runAction(
                  "codex-conn",
                  () => hubApi.connectCodex(replaceRoute, subagentMode),
                  "Đã kết nối Codex CLI vào Codex Hub Gateway!",
                )
              }
            >
              Install into Codex CLI
            </button>
          )}
        </div>
      </div>

      {failover && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between">
            <div>
              <div style={{ fontWeight: 600 }}>Auto-Switch &amp; Load Balance (Persistent)</div>
              <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                Lưu bền vững tại `~/.codex-hub/failover-settings.json`. Để trống danh sách provider
                nghĩa là áp dụng cho mọi nhà cung cấp.
              </div>
            </div>
            <button
              className="btn primary"
              disabled={busy === "failover"}
              onClick={() =>
                void runAction(
                  "failover",
                  () => hubApi.saveFailover(failover),
                  "Đã lưu cấu hình Auto-Switch & Load Balance.",
                )
              }
            >
              Lưu cấu hình
            </button>
          </div>
          <div className="row" style={{ flexWrap: "wrap", gap: 16, fontSize: 13 }}>
            <label className="row" style={{ gap: 6 }}>
              <input
                type="checkbox"
                checked={failover.autoSwitchOnQuota}
                onChange={(e) =>
                  setFailover({ ...failover, autoSwitchOnQuota: e.target.checked })
                }
              />
              Auto-Switch khi hết quota
            </label>
            <label className="row" style={{ gap: 6 }}>
              <input
                type="checkbox"
                checked={failover.autoSwitchOnAuth}
                onChange={(e) => setFailover({ ...failover, autoSwitchOnAuth: e.target.checked })}
              />
              Auto-Switch khi mất đăng nhập
            </label>
            <label className="row" style={{ gap: 6 }}>
              <input
                type="checkbox"
                checked={failover.loadBalance}
                onChange={(e) => setFailover({ ...failover, loadBalance: e.target.checked })}
              />
              Load Balance giữa các profile
            </label>
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 6, fontSize: 12 }}>
            <div style={{ color: "var(--color-text-secondary)" }}>
              Provider áp dụng Auto-Switch:
            </div>
            <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
              {PROVIDERS.map((p) => {
                const active = failover.autoSwitchProviders.includes(p.id);
                return (
                  <button
                    key={`as-${p.id}`}
                    className={`btn ${active ? "primary" : ""}`}
                    type="button"
                    onClick={() =>
                      setFailover({
                        ...failover,
                        autoSwitchProviders: toggleProviderInList(
                          failover.autoSwitchProviders,
                          p.id,
                        ),
                      })
                    }
                  >
                    {p.name}
                  </button>
                );
              })}
            </div>
            <div style={{ color: "var(--color-text-secondary)", marginTop: 4 }}>
              Provider áp dụng Load Balance:
            </div>
            <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
              {PROVIDERS.map((p) => {
                const active = failover.loadBalanceProviders.includes(p.id);
                return (
                  <button
                    key={`lb-${p.id}`}
                    className={`btn ${active ? "primary" : ""}`}
                    type="button"
                    onClick={() =>
                      setFailover({
                        ...failover,
                        loadBalanceProviders: toggleProviderInList(
                          failover.loadBalanceProviders,
                          p.id,
                        ),
                      })
                    }
                  >
                    {p.name}
                  </button>
                );
              })}
            </div>
          </div>
        </div>
      )}

      {storage && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between">
            <div>
              <div style={{ fontWeight: 600 }}>Storage &amp; Cache Cleanup</div>
              <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                Dọn thư mục cache Chromium để giải phóng ổ đĩa nhưng tuyệt đối giữ nguyên cookie &amp;
                phiên đăng nhập.
              </div>
            </div>
            <span className="badge neutral">Tổng: {formatBytes(storage.totalBytes)}</span>
          </div>
          <div className="stats-grid">
            <div className="stat-card">
              <div className="stat-label">Profiles</div>
              <div className="stat-value">{formatBytes(storage.profilesBytes)}</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">Cache có thể dọn</div>
              <div className="stat-value">{formatBytes(storage.cacheBytes)}</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">Logs</div>
              <div className="stat-value">{formatBytes(storage.logsBytes)}</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">Thư mục mồ côi</div>
              <div className="stat-value">{storage.orphans.length}</div>
            </div>
          </div>
          <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
            <button
              className="btn"
              disabled={busy === "clear-cache"}
              onClick={async () => {
                setBusy("clear-cache");
                try {
                  const res = await hubApi.clearStorageCaches();
                  notify(
                    `Đã giải phóng ${formatBytes(res.freedBytes)} (${res.removedEntries} thư mục cache).`,
                  );
                  await load();
                } catch (e) {
                  notify(`Lỗi dọn cache: ${(e as Error).message}`);
                } finally {
                  setBusy(null);
                }
              }}
            >
              Dọn Cache (Giữ Cookie)
            </button>
            <button
              className="btn danger"
              disabled={storage.orphans.length === 0 || busy === "rm-orphans"}
              onClick={async () => {
                setBusy("rm-orphans");
                try {
                  const res = await hubApi.removeOrphanStorage();
                  notify(
                    `Đã xóa ${res.removedEntries} thư mục mồ côi (${formatBytes(res.freedBytes)}).`,
                  );
                  await load();
                } catch (e) {
                  notify(`Lỗi xóa orphan: ${(e as Error).message}`);
                } finally {
                  setBusy(null);
                }
              }}
            >
              <Trash2 size={13} /> Xóa Thư Mục Mồ Côi ({storage.orphans.length})
            </button>
          </div>
        </div>
      )}

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div>
          <div style={{ fontWeight: 600 }}>Backup &amp; Restore `.codexprofiles` (AES-256-GCM)</div>
          <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
            Đóng gói mã hóa toàn bộ profile (tự bỏ qua Cache/LOCK) hoặc khôi phục sang máy mới.
          </div>
        </div>
        <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
          <input
            className="input"
            type="password"
            placeholder="Mật khẩu mã hóa (≥ 4 ký tự)"
            value={bundlePass}
            onChange={(e) => setBundlePass(e.target.value)}
            style={{ width: 240 }}
          />
          <label className="row" style={{ fontSize: 12, gap: 6 }}>
            <input
              type="checkbox"
              checked={overwriteImport}
              onChange={(e) => setOverwriteImport(e.target.checked)}
            />
            Ghi đè nếu trùng ID
          </label>
          <button
            className="btn"
            disabled={bundlePass.trim().length < 4 || busy === "export"}
            onClick={async () => {
              setBusy("export");
              try {
                const res = await hubApi.exportProfiles(bundlePass);
                const bin = Uint8Array.from(atob(res.b64Bundle), (c) => c.charCodeAt(0));
                const blob = new Blob([bin], { type: "application/octet-stream" });
                const url = URL.createObjectURL(blob);
                const a = document.createElement("a");
                a.href = url;
                a.download = res.filename;
                a.click();
                URL.revokeObjectURL(url);
                notify(`Đã xuất ${res.profileCount} profile (${res.fileCount} tệp).`);
              } catch (e) {
                notify(`Lỗi export: ${(e as Error).message}`);
              } finally {
                setBusy(null);
              }
            }}
          >
            <Download size={13} /> Export .codexprofiles
          </button>
          <label className="btn" style={{ cursor: "pointer" }}>
            Import .codexprofiles
            <input
              type="file"
              accept=".codexprofiles"
              style={{ display: "none" }}
              onChange={async (e) => {
                const file = e.target.files?.[0];
                e.target.value = "";
                if (!file) return;
                if (bundlePass.trim().length < 4) {
                  notify("Hãy nhập mật khẩu giải mã trước khi chọn tệp.");
                  return;
                }
                setBusy("import");
                try {
                  const buf = new Uint8Array(await file.arrayBuffer());
                  let bin = "";
                  for (let i = 0; i < buf.length; i += 1) {
                    bin += String.fromCharCode(buf[i]);
                  }
                  const res = await hubApi.importProfiles(bundlePass, btoa(bin), overwriteImport);
                  notify(
                    `Đã nhập ${res.importedProfiles.length} profile (${res.skippedProfiles.length} bỏ qua).`,
                  );
                  await load();
                } catch (err) {
                  notify(`Lỗi import: ${(err as Error).message}`);
                } finally {
                  setBusy(null);
                }
              }}
            />
          </label>
        </div>
      </div>
    </div>
  );
}
