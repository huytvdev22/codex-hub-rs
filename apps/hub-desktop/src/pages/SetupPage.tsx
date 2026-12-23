import { useEffect, useRef, useState } from "react";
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
  embedded = false,
}: {
  notify: (msg: string) => void;
  gatewayStartupError?: string | null;
  embedded?: boolean;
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
      setHeadedMap(
        Object.fromEntries(
          pRes.data.map((p) => [`${p.provider}/${p.id}`, p.windowMode === "headed"]),
        ),
      );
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

  // Tự đồng bộ âm thầm khi cửa sổ lấy lại focus (throttle 5s).
  const lastFocusRef = useRef(0);
  useEffect(() => {
    const onFocus = () => {
      const now = Date.now();
      if (now - lastFocusRef.current < 5000) return;
      lastFocusRef.current = now;
      void load();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  });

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

  const isSignedIn = (p: ProfileItem) =>
    (p.authStatus === "signed_in" || p.authStatus === "signedin") &&
    p.status !== "signed_out" &&
    p.status !== "needs_sign_in";

  const statusLabel = (p: ProfileItem) => {
    if (p.loginInProgress || p.status === "signing_in") return "Signing in...";
    if (p.status === "paused") return "Paused";
    if (p.status === "blocked") return "Blocked / CAPTCHA";
    if (p.status === "signed_out") return "Signed out";
    if (p.status === "needs_sign_in") return t("setup.statusNeedsSignIn");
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
    <div className={embedded ? "settings-embedded-body" : "page-container"}>
      {embedded ? (
        <div className="between" style={{ gap: 8, flexWrap: "wrap" }}>
          <div className="models-provider-pills" role="tablist" aria-label={t("setup.providers")}>
            {PROVIDERS.map((prov) => {
              const count = profiles.filter(
                (p) => p.provider === prov.id && !p.disabled && p.status === "ready",
              ).length;
              return (
                <button
                  key={prov.id}
                  type="button"
                  role="tab"
                  aria-selected={selectedProvider === prov.id}
                  className={`models-pill-btn ${selectedProvider === prov.id ? "active" : ""}`}
                  onClick={() => setSelectedProvider(prov.id)}
                >
                  <span>{prov.name.replace("Google ", "").replace(" Web", "")}</span>
                  <span className="models-pill-count">{count}</span>
                </button>
              );
            })}
          </div>
        </div>
      ) : (
        <div className="between">
          <div>
            <h1 className="page-title">{t("setup.title")}</h1>
            <p className="page-desc">{t("setup.desc")}</p>
          </div>
        </div>
      )}

      {!gatewayStartupError && browsers.length === 0 && (
        <div className="banner-warn">
          <div className="row">
            <AlertTriangle size={16} />
            <span>{t("setup.noBrowserBanner")}</span>
          </div>
          <button
            className="btn primary"
            disabled={busy === "install-browser"}
            onClick={() =>
              void runAction(
                "install-browser",
                () => hubApi.installBrowser(),
                t("setup.installCftOk"),
              )
            }
          >
            <Download size={14} />{" "}
            {busy === "install-browser" ? t("setup.installing") : t("setup.installCft")}
          </button>
        </div>
      )}

      <div className={embedded ? "settings-setup-single" : "split-setup"}>
        {!embedded && (
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <div style={{ fontSize: 11, color: "var(--color-text-tertiary)", padding: "0 8px 6px" }}>
              {t("setup.providers")}
            </div>
            {PROVIDERS.map((prov) => {
              const count = profiles.filter(
                (p) => p.provider === prov.id && !p.disabled && p.status === "ready",
              ).length;
              return (
                <button
                  key={prov.id}
                  className={`provider-row ${selectedProvider === prov.id ? "active" : ""}`}
                  disabled={!prov.available}
                  onClick={() => setSelectedProvider(prov.id)}
                >
                  <span>{prov.name}</span>
                  <span className={`badge ${prov.available ? (count > 0 ? "ready" : "neutral") : "neutral"}`}>
                    {`${count} ${t("setup.readyCount")}`}
                  </span>
                </button>
              );
            })}
          </div>
        )}

        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          <form className="card row" onSubmit={(e) => void handleAdd(e)}>
            <input
              className="input"
              placeholder={t("setup.profileIdPlaceholder")}
              value={newId}
              onChange={(e) => setNewId(e.target.value)}
              style={{ width: 170 }}
            />
            <input
              className="input"
              placeholder={t("setup.displayNamePlaceholder")}
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              style={{ flex: 1, minWidth: 160 }}
            />
            <button className="btn primary" type="submit" disabled={!newId.trim() || busy === "create"}>
              <Plus size={14} /> {t("setup.addProfile")}
            </button>
          </form>

          {visibleProfiles.length === 0 ? (
            <div className="card" style={{ color: "var(--color-text-secondary)" }}>
              {t("setup.emptyProfiles")} ({selectedProvider})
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
                          {p.preferHeaded && (
                            <span
                              className="badge neutral"
                              style={{ marginLeft: 6, fontSize: 10, padding: "1px 6px" }}
                            >
                              Headed
                            </span>
                          )}
                        </div>
                      </div>
                      <span
                        className={`badge ${
                          p.status === "blocked"
                            ? "error"
                            : p.loginInProgress || p.status === "needs_sign_in"
                              ? "cooldown"
                              : p.status
                        }`}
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
                        {t("setup.loginBanner")}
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
                              `Đã đóng cửa sổ đăng nhập và cập nhật trạng thái sẵn sàng cho ${key}.`,
                            )
                          }
                        >
                          <CheckCircle2 size={13} /> {t("setup.finishCloseChrome")}
                        </button>
                      ) : !isSignedIn(p) ? (
                        <button
                          className="btn primary"
                          disabled={busy === `login:${key}`}
                          onClick={() =>
                            void runAction(
                              `login:${key}`,
                              () => hubApi.loginProfile(p.provider, p.id),
                              `Đã mở cửa sổ đăng nhập cho ${key}. Đăng nhập xong chỉ cần đóng cửa sổ (hoặc bấm 'Hoàn tất đăng nhập').`,
                            )
                          }
                        >
                          <LogIn size={13} /> {t("setup.signIn")}
                        </button>
                      ) : p.sessionRefreshDue ? (
                        <button
                          className="btn primary"
                          disabled={busy === `login:${key}`}
                          onClick={() =>
                            void runAction(
                              `login:${key}`,
                              () => hubApi.loginProfile(p.provider, p.id),
                              `Đã mở cửa sổ đăng nhập cho ${key}. Đăng nhập xong chỉ cần đóng cửa sổ (hoặc bấm 'Hoàn tất đăng nhập').`,
                            )
                          }
                        >
                          <LogIn size={13} /> {t("setup.signInAgain")}
                        </button>
                      ) : null}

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
                        {isHeaded ? t("setup.hideBrowser") : t("setup.showBrowser")}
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
                        <RefreshCw size={13} /> {t("setup.fetchModels")}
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
                        {p.disabled ? t("setup.resume") : t("setup.pause")}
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
                          <Trash2 size={13} /> {t("setup.confirmDelete")}
                        </button>
                      ) : (
                        <button className="btn" onClick={() => setConfirmDelete(key)}>
                          <Trash2 size={13} /> {t("setup.delete")}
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
            <div style={{ fontWeight: 600 }}>{t("setup.codexTitle")}</div>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              {t("setup.codexDesc")}
            </div>
          </div>
          <span className={`badge ${codexStatus?.connected ? "ready" : "paused"}`}>
            {codexStatus?.connected ? t("setup.codexConnected") : t("setup.codexDisconnected")}
          </span>
        </div>

        {codexStatus && (
          <div className="mono" style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
            {codexStatus.configPath} → {codexStatus.currentBaseUrl ?? t("setup.codexDefault")}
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
            {t("setup.codexReplaceRoute")}
          </label>
          {codexStatus?.connected ? (
            <button
              className="btn"
              disabled={busy === "codex-disc"}
              onClick={() =>
                void runAction(
                  "codex-disc",
                  () => hubApi.disconnectCodex(),
                  t("setup.codexDisconnectOk"),
                )
              }
            >
              {t("setup.codexDisconnect")}
            </button>
          ) : (
            <button
              className="btn primary"
              disabled={busy === "codex-conn"}
              onClick={() =>
                void runAction(
                  "codex-conn",
                  () => hubApi.connectCodex(replaceRoute, subagentMode),
                  t("setup.codexConnectOk"),
                )
              }
            >
              {t("setup.codexConnect")}
            </button>
          )}
        </div>
      </div>

      {failover && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between">
            <div>
              <div style={{ fontWeight: 600 }}>{t("setup.failoverTitle")}</div>
              <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                {t("setup.failoverDesc")}
              </div>
            </div>
            <button
              className="btn primary"
              disabled={busy === "failover"}
              onClick={() =>
                void runAction(
                  "failover",
                  () => hubApi.saveFailover(failover),
                  t("setup.failoverSaved"),
                )
              }
            >
              {t("common.save")}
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
              {t("setup.failoverQuota")}
            </label>
            <label className="row" style={{ gap: 6 }}>
              <input
                type="checkbox"
                checked={failover.autoSwitchOnAuth}
                onChange={(e) => setFailover({ ...failover, autoSwitchOnAuth: e.target.checked })}
              />
              {t("setup.failoverAuth")}
            </label>
            <label className="row" style={{ gap: 6 }}>
              <input
                type="checkbox"
                checked={failover.loadBalance}
                onChange={(e) => setFailover({ ...failover, loadBalance: e.target.checked })}
              />
              {t("setup.failoverLb")}
            </label>
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 6, fontSize: 12 }}>
            <div style={{ color: "var(--color-text-secondary)" }}>
              {t("setup.failoverAsProviders")}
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
              {t("setup.failoverLbProviders")}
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
              <div style={{ fontWeight: 600 }}>{t("setup.storageTitle")}</div>
              <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                {t("setup.storageDesc")}
              </div>
            </div>
            <span className="badge neutral">
              {t("setup.storageTotal")}: {formatBytes(storage.totalBytes)}
            </span>
          </div>
          <div className="stats-grid">
            <div className="stat-card">
              <div className="stat-label">{t("setup.storageProfiles")}</div>
              <div className="stat-value">{formatBytes(storage.profilesBytes)}</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">{t("setup.storageCache")}</div>
              <div className="stat-value">{formatBytes(storage.cacheBytes)}</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">{t("setup.storageLogs")}</div>
              <div className="stat-value">{formatBytes(storage.logsBytes)}</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">{t("setup.storageOrphans")}</div>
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
              {t("setup.clearCache")}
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
              <Trash2 size={13} /> {t("setup.removeOrphans")} ({storage.orphans.length})
            </button>
          </div>
        </div>
      )}

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div>
          <div style={{ fontWeight: 600 }}>{t("setup.backupTitle")}</div>
          <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
            {t("setup.backupDesc")}
          </div>
        </div>
        <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
          <input
            className="input"
            type="password"
            placeholder={t("setup.backupPassPlaceholder")}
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
            {t("setup.backupOverwrite")}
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
                notify(
                  (res.webviewCookieCount ?? 0) > 0
                    ? `Đã xuất ${res.profileCount} profile (${res.fileCount} tệp, ${res.webviewCookieCount} cookie WebView).`
                    : `Đã xuất ${res.profileCount} profile (${res.fileCount} tệp).`,
                );
              } catch (e) {
                notify(`Lỗi export: ${(e as Error).message}`);
              } finally {
                setBusy(null);
              }
            }}
          >
            <Download size={13} /> {t("setup.backupExport")}
          </button>
          <label className="btn" style={{ cursor: "pointer" }}>
            {t("setup.backupImport")}
            <input
              type="file"
              accept=".codexprofiles"
              style={{ display: "none" }}
              onChange={async (e) => {
                const file = e.target.files?.[0];
                e.target.value = "";
                if (!file) return;
                if (bundlePass.trim().length < 4) {
                  notify(t("setup.backupNeedPass"));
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
                    (res.webviewCookiesImported ?? 0) > 0
                      ? `Đã nhập ${res.importedProfiles.length} profile (${res.skippedProfiles.length} bỏ qua, ${res.webviewCookiesImported} cookie WebView).`
                      : `Đã nhập ${res.importedProfiles.length} profile (${res.skippedProfiles.length} bỏ qua).`,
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
