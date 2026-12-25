import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  Archive,
  Check,
  CheckCircle2,
  Download,
  Eye,
  EyeOff,
  LogIn,
  MoreHorizontal,
  Pause,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Shuffle,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import {
  DetectedBrowser,
  FailoverSettings,
  hubApi,
  ModelItem,
  ProfileItem,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

const PROVIDERS = [
  { id: "gemini", shortName: "Gemini", name: "Google Gemini" },
  { id: "chatgpt", shortName: "ChatGPT", name: "ChatGPT Web" },
  { id: "claude", shortName: "Claude", name: "Claude Web" },
  { id: "ai-studio", shortName: "AI Studio", name: "Google AI Studio" },
  { id: "duck-ai", shortName: "Duck.ai", name: "Duck.ai" },
  { id: "m365-copilot", shortName: "M365 Copilot", name: "M365 Copilot" },
];

const FAILOVER_KEY = "__failover__";

function getModelProvider(model: ModelItem): string {
  const owned = model.owned_by?.trim().toLowerCase();
  if (owned) return owned;
  const slashIdx = model.id.indexOf("/");
  return slashIdx > 0 ? model.id.slice(0, slashIdx).toLowerCase() : "";
}

function ProfileOverflowMenu({
  anchorRect,
  profile,
  isHeaded,
  isVi,
  busyKey,
  onClose,
  onToggleBrowser,
  onFetchModels,
  onTogglePause,
  onDelete,
}: {
  anchorRect: DOMRect;
  profile: ProfileItem;
  isHeaded: boolean;
  isVi: boolean;
  busyKey: string | null;
  onClose: () => void;
  onToggleBrowser: () => void;
  onFetchModels: () => void;
  onTogglePause: () => void;
  onDelete: () => void;
}) {
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({
    left: anchorRect.right - 220,
    top: anchorRect.bottom + 6,
  });
  const [confirmDelete, setConfirmDelete] = useState(false);

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const left = Math.max(pad, Math.min(anchorRect.right - rect.width, vw - rect.width - pad));
    const preferTop = anchorRect.bottom + 6;
    const top =
      preferTop + rect.height > vh - pad
        ? Math.max(pad, anchorRect.top - rect.height - 6)
        : preferTop;
    setPos({ left, top });
  }, [anchorRect]);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    const onScrollOrResize = () => onClose();
    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", onScrollOrResize);
    window.addEventListener("scroll", onScrollOrResize, true);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", onScrollOrResize);
      window.removeEventListener("scroll", onScrollOrResize, true);
    };
  }, [onClose]);

  const key = `${profile.provider}/${profile.id}`;
  return createPortal(
    <div
      ref={menuRef}
      className="thread-ctx-menu"
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onMouseDown={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        disabled={busyKey === `mode:${key}`}
        onClick={() => {
          onToggleBrowser();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          {isHeaded ? <EyeOff size={14} /> : <Eye size={14} />}
          <span>
            {isHeaded
              ? isVi
                ? "Ẩn trình duyệt"
                : "Hide browser"
              : isVi
                ? "Mở trình duyệt"
                : "Show browser"}
          </span>
        </span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        disabled={busyKey === `fetch:${key}`}
        onClick={() => {
          onFetchModels();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <RefreshCw size={14} />
          <span>{isVi ? "Quét model cho tài khoản này" : "Fetch models for account"}</span>
        </span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        disabled={busyKey === `toggle:${key}`}
        onClick={() => {
          onTogglePause();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          {profile.disabled ? <Play size={14} /> : <Pause size={14} />}
          <span>
            {profile.disabled
              ? isVi
                ? "Kích hoạt tài khoản"
                : "Resume account"
              : isVi
                ? "Tạm dừng tài khoản"
                : "Pause account"}
          </span>
        </span>
      </button>

      <div className="thread-ctx-sep" role="separator" />

      <button
        type="button"
        role="menuitem"
        className={`thread-ctx-item is-danger ${confirmDelete ? "is-confirm" : ""}`}
        disabled={busyKey === `del:${key}`}
        onClick={() => {
          if (!confirmDelete) {
            setConfirmDelete(true);
            return;
          }
          onDelete();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Trash2 size={14} />
          <span>
            {confirmDelete
              ? isVi
                ? "Bấm lại để xóa"
                : "Click again to delete"
              : isVi
                ? "Xóa tài khoản"
                : "Delete account"}
          </span>
        </span>
      </button>
    </div>,
    document.body,
  );
}

export function ProvidersPage({
  notify,
  gatewayStartupError,
}: {
  notify: (msg: string) => void;
  gatewayStartupError?: string | null;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";

  const [selectedKey, setSelectedKey] = useState<string>("gemini");
  const [profiles, setProfiles] = useState<ProfileItem[]>([]);
  const [models, setModels] = useState<ModelItem[]>([]);
  const [providerEnabled, setProviderEnabled] = useState<Record<string, boolean>>({});
  const [browsers, setBrowsers] = useState<DetectedBrowser[]>([]);
  const [headedMap, setHeadedMap] = useState<Record<string, boolean>>({});
  const [failover, setFailover] = useState<FailoverSettings | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const [showAddForm, setShowAddForm] = useState(false);
  const [newId, setNewId] = useState("");
  const [newName, setNewName] = useState("");
  const [modelSearch, setModelSearch] = useState("");

  const [menuState, setMenuState] = useState<{
    key: string;
    rect: DOMRect;
  } | null>(null);

  const [backupModalOpen, setBackupModalOpen] = useState(false);
  const [bundlePass, setBundlePass] = useState("");
  const [overwriteImport, setOverwriteImport] = useState(false);
  const [includeChromeUserData, setIncludeChromeUserData] = useState(true);

  const applyCatalogResponse = (res: {
    data: ModelItem[];
    providerEnabled?: Record<string, boolean>;
  }) => {
    setModels(res.data);
    if (res.providerEnabled) setProviderEnabled(res.providerEnabled);
  };

  const load = useCallback(async () => {
    try {
      const [pRes, mRes, bRes, fRes] = await Promise.all([
        hubApi.listProfiles(),
        hubApi.listModels(),
        hubApi.listBrowsers(),
        hubApi.getFailover().catch(() => null),
      ]);
      setProfiles(pRes.data);
      setHeadedMap(
        Object.fromEntries(
          pRes.data.map((p) => [`${p.provider}/${p.id}`, p.windowMode === "headed"]),
        ),
      );
      applyCatalogResponse(mRes);
      setBrowsers(bRes.data);
      if (fRes) setFailover(fRes);
    } catch (e) {
      notify(isVi ? `Lỗi nạp dữ liệu: ${(e as Error).message}` : `Load failed: ${(e as Error).message}`);
    }
  }, [isVi, notify]);

  useEffect(() => {
    void load();
  }, [load]);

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
  }, [load]);

  const hasLoginInProgress = profiles.some((p) => p.loginInProgress);
  useEffect(() => {
    if (!hasLoginInProgress) return;
    const timer = window.setInterval(() => void load(), 2500);
    return () => window.clearInterval(timer);
  }, [hasLoginInProgress, load]);

  useEffect(() => {
    if (!backupModalOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setBackupModalOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [backupModalOpen]);

  const runAction = async (key: string, fn: () => Promise<unknown>, okMsg: string) => {
    setBusy(key);
    try {
      await fn();
      notify(okMsg);
      await load();
    } catch (e) {
      notify(isVi ? `Lỗi: ${(e as Error).message}` : `Error: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  };

  const isFailoverView = selectedKey === FAILOVER_KEY;
  const activeProviderMeta = useMemo(
    () => PROVIDERS.find((p) => p.id === selectedKey) ?? PROVIDERS[0],
    [selectedKey],
  );
  const isProviderOn = providerEnabled[activeProviderMeta.id] ?? true;

  const providerProfiles = useMemo(
    () => profiles.filter((p) => p.provider === activeProviderMeta.id),
    [profiles, activeProviderMeta.id],
  );

  const providerModelsAll = useMemo(
    () => models.filter((m) => getModelProvider(m) === activeProviderMeta.id),
    [models, activeProviderMeta.id],
  );

  const visibleModels = useMemo(() => {
    const q = modelSearch.trim().toLowerCase();
    if (!q) return providerModelsAll;
    return providerModelsAll.filter(
      (m) => m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q),
    );
  }, [providerModelsAll, modelSearch]);

  const isSignedIn = (p: ProfileItem) =>
    (p.authStatus === "signed_in" || p.authStatus === "signedin") &&
    p.status !== "signed_out" &&
    p.status !== "needs_sign_in";

  const statusInfo = (p: ProfileItem): { label: string; cls: string } => {
    if (p.loginInProgress || p.status === "signing_in") {
      return { label: isVi ? "Đang đăng nhập..." : "Signing in...", cls: "cooldown" };
    }
    if (p.status === "paused") return { label: "Paused", cls: "paused" };
    if (p.status === "blocked") return { label: "Blocked", cls: "error" };
    if (p.status === "signed_out") return { label: "Signed out", cls: "signed_out" };
    if (p.status === "needs_sign_in") {
      return { label: t("setup.statusNeedsSignIn"), cls: "cooldown" };
    }
    if (p.status === "cooldown") {
      if (p.resetAtMs) {
        const d = new Date(p.resetAtMs);
        return {
          label: `Cooldown · ${d.getHours().toString().padStart(2, "0")}:${d.getMinutes().toString().padStart(2, "0")}`,
          cls: "cooldown",
        };
      }
      return { label: "Cooldown", cls: "cooldown" };
    }
    return { label: "Ready", cls: "ready" };
  };

  const handleSelectProvider = (id: string) => {
    setSelectedKey(id);
    setShowAddForm(false);
    setModelSearch("");
    setMenuState(null);
  };

  const handleAddProfile = async (e: React.FormEvent) => {
    e.preventDefault();
    const id = newId.trim().toLowerCase();
    if (!id) return;
    await runAction(
      "create",
      () => hubApi.createProfile(activeProviderMeta.id, id, newName.trim() || undefined),
      isVi
        ? `Đã tạo tài khoản ${activeProviderMeta.id}/${id}`
        : `Created account ${activeProviderMeta.id}/${id}`,
    );
    setNewId("");
    setNewName("");
    setShowAddForm(false);
  };

  const handleToggleProvider = async () => {
    const next = !isProviderOn;
    try {
      await hubApi.toggleProvider(activeProviderMeta.id, next);
      setProviderEnabled((prev) => ({ ...prev, [activeProviderMeta.id]: next }));
      await load();
      notify(
        t(next ? "models.toggleOkOn" : "models.toggleOkOff").replace(
          "{p}",
          activeProviderMeta.id,
        ),
      );
    } catch (e) {
      notify(t("models.toggleErr").replace("{e}", (e as Error).message));
    }
  };

  const handleRefreshProviderModels = async () => {
    setBusy(`refresh:${activeProviderMeta.id}`);
    try {
      const res = await hubApi.refreshModels(activeProviderMeta.id);
      applyCatalogResponse(res);
      notify(t("models.refreshOk").replace("{p}", activeProviderMeta.id));
    } catch (e) {
      notify(
        t("models.refreshErr")
          .replace("{p}", activeProviderMeta.id)
          .replace("{e}", (e as Error).message),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleOverrideModel = async (id: string, enabled: boolean, reasoningOverride?: string) => {
    try {
      await hubApi.overrideModel(id, enabled, reasoningOverride ?? "");
      await load();
      notify(t("models.overrideOk").replace("{id}", id));
    } catch (e) {
      notify(t("models.overrideErr").replace("{e}", (e as Error).message));
    }
  };

  const handleResetModels = async () => {
    try {
      const res = await hubApi.resetModels();
      applyCatalogResponse(res);
      notify(t("models.resetOk"));
    } catch (e) {
      notify(t("models.resetErr").replace("{e}", (e as Error).message));
    }
  };

  const toggleProviderInList = (list: string[], id: string) =>
    list.includes(id) ? list.filter((x) => x !== id) : [...list, id];

  const activeMenuProfile = menuState
    ? profiles.find((p) => `${p.provider}/${p.id}` === menuState.key) ?? null
    : null;

  return (
    <div className="providers-container">
      {/* Thanh tác vụ gọn đầu trang */}
      <div className="providers-top-actions">
        <button
          type="button"
          className="btn"
          onClick={() => setBackupModalOpen(true)}
        >
          <Archive size={13} />
          <span>{isVi ? "Sao lưu / Nhập" : "Backup / Import"}</span>
        </button>
        <button
          type="button"
          className="btn"
          onClick={() => void handleResetModels()}
        >
          <RotateCcw size={13} />
          <span>{isVi ? "Khôi phục model" : "Reset models"}</span>
        </button>
      </div>

      {!gatewayStartupError && browsers.length === 0 && (
        <div className="banner-warn">
          <div className="row">
            <AlertTriangle size={15} />
            <span>{t("setup.noBrowserBanner")}</span>
          </div>
          <button
            type="button"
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
            <Download size={13} />{" "}
            {busy === "install-browser" ? t("setup.installing") : t("setup.installCft")}
          </button>
        </div>
      )}

      {/* Bố cục Master–Detail kiểu Cherry Studio V2 */}
      <div className="providers-shell">
        <aside className="providers-rail" aria-label={isVi ? "Danh sách nhà cung cấp" : "Providers"}>
          <div className="providers-rail-group">
            {PROVIDERS.map((prov) => {
              const pList = profiles.filter((p) => p.provider === prov.id);
              const readyCount = pList.filter((p) => !p.disabled && p.status === "ready").length;
              const totalCount = pList.length;
              const mCount = models.filter((m) => getModelProvider(m) === prov.id).length;
              const enabled = providerEnabled[prov.id] ?? true;
              const dotCls = !enabled
                ? "off"
                : readyCount > 0
                  ? "ready"
                  : totalCount > 0
                    ? "warn"
                    : "off";
              const isActive = selectedKey === prov.id;
              return (
                <button
                  key={prov.id}
                  type="button"
                  className={`providers-rail-item ${isActive ? "active" : ""} ${!enabled ? "dim" : ""}`}
                  onClick={() => handleSelectProvider(prov.id)}
                >
                  <span className={`providers-rail-dot ${dotCls}`} aria-hidden="true" />
                  <span className="providers-rail-info">
                    <span className="providers-rail-name">{prov.shortName}</span>
                    <span className="providers-rail-meta mono">
                      {readyCount}/{totalCount} {isVi ? "tk" : "acc"} · {mCount} model
                    </span>
                  </span>
                </button>
              );
            })}
          </div>

          <div className="providers-rail-sep" />

          <button
            type="button"
            className={`providers-rail-item ${isFailoverView ? "active" : ""}`}
            onClick={() => handleSelectProvider(FAILOVER_KEY)}
          >
            <Shuffle size={14} className="providers-rail-icon" />
            <span className="providers-rail-info">
              <span className="providers-rail-name">
                {isVi ? "Điều phối & Failover" : "Failover & Balance"}
              </span>
              <span className="providers-rail-meta">
                {isVi ? "Auto-Switch · Load Balance" : "Auto-Switch · Load Balance"}
              </span>
            </span>
          </button>
        </aside>

        <section className="providers-detail">
          {isFailoverView ? (
            <>
              <div className="providers-detail-head">
                <div className="providers-detail-head-info">
                  <h2 className="providers-detail-title">{t("setup.failoverTitle")}</h2>
                  <p className="providers-detail-desc">{t("setup.failoverDesc")}</p>
                </div>
                {failover && (
                  <button
                    type="button"
                    className="btn primary"
                    style={{ flexShrink: 0 }}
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
                )}
              </div>

              {!failover ? (
                <div className="providers-empty">{t("common.loading")}</div>
              ) : (
                <div className="providers-failover-body">
                  <div className="settings-section">
                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-title">{t("setup.failoverQuota")}</div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "Tự chuyển sang tài khoản dự phòng khi tài khoản hiện tại chạm giới hạn."
                            : "Automatically switch to a standby account when quota is exhausted."}
                        </div>
                      </div>
                      <div className="settings-row-control">
                        <button
                          type="button"
                          role="switch"
                          aria-checked={failover.autoSwitchOnQuota}
                          aria-label={t("setup.failoverQuota")}
                          className={`ui-switch ${failover.autoSwitchOnQuota ? "checked" : ""}`}
                          onClick={() =>
                            setFailover({
                              ...failover,
                              autoSwitchOnQuota: !failover.autoSwitchOnQuota,
                            })
                          }
                        >
                          <span className="ui-switch-thumb" />
                        </button>
                      </div>
                    </div>

                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-title">{t("setup.failoverAuth")}</div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "Bỏ qua tài khoản hết hạn phiên đăng nhập khi định tuyến lượt mới."
                            : "Skip signed-out accounts when routing new turns."}
                        </div>
                      </div>
                      <div className="settings-row-control">
                        <button
                          type="button"
                          role="switch"
                          aria-checked={failover.autoSwitchOnAuth}
                          aria-label={t("setup.failoverAuth")}
                          className={`ui-switch ${failover.autoSwitchOnAuth ? "checked" : ""}`}
                          onClick={() =>
                            setFailover({
                              ...failover,
                              autoSwitchOnAuth: !failover.autoSwitchOnAuth,
                            })
                          }
                        >
                          <span className="ui-switch-thumb" />
                        </button>
                      </div>
                    </div>

                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-title">{t("setup.failoverLb")}</div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "San tải các luồng mới sang tài khoản rảnh hơn trong cùng nhà cung cấp."
                            : "Distribute new threads to idle accounts within the same provider."}
                        </div>
                      </div>
                      <div className="settings-row-control">
                        <button
                          type="button"
                          role="switch"
                          aria-checked={failover.loadBalance}
                          aria-label={t("setup.failoverLb")}
                          className={`ui-switch ${failover.loadBalance ? "checked" : ""}`}
                          onClick={() =>
                            setFailover({ ...failover, loadBalance: !failover.loadBalance })
                          }
                        >
                          <span className="ui-switch-thumb" />
                        </button>
                      </div>
                    </div>
                  </div>

                  <div className="providers-section-block">
                    <div className="providers-section-head">
                      <span className="providers-section-label">{t("setup.failoverAsProviders")}</span>
                      <span className="providers-section-hint">
                        {failover.autoSwitchProviders.length === 0
                          ? isVi
                            ? "Mặc định: tất cả"
                            : "Default: all"
                          : isVi
                            ? `Đã chọn ${failover.autoSwitchProviders.length}/${PROVIDERS.length}`
                            : `Selected ${failover.autoSwitchProviders.length}/${PROVIDERS.length}`}
                      </span>
                    </div>
                    <div className="models-provider-pills">
                      {PROVIDERS.map((p) => {
                        const active = failover.autoSwitchProviders.includes(p.id);
                        return (
                          <button
                            key={`as-${p.id}`}
                            type="button"
                            aria-pressed={active}
                            className={`providers-select-chip ${active ? "is-selected" : ""}`}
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
                            <span className="providers-select-check" aria-hidden="true">
                              {active && <Check size={10} strokeWidth={3} />}
                            </span>
                            <span>{p.shortName}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <div className="providers-section-block">
                    <div className="providers-section-head">
                      <span className="providers-section-label">{t("setup.failoverLbProviders")}</span>
                      <span className="providers-section-hint">
                        {failover.loadBalanceProviders.length === 0
                          ? isVi
                            ? "Mặc định: tất cả"
                            : "Default: all"
                          : isVi
                            ? `Đã chọn ${failover.loadBalanceProviders.length}/${PROVIDERS.length}`
                            : `Selected ${failover.loadBalanceProviders.length}/${PROVIDERS.length}`}
                      </span>
                    </div>
                    <div className="models-provider-pills">
                      {PROVIDERS.map((p) => {
                        const active = failover.loadBalanceProviders.includes(p.id);
                        return (
                          <button
                            key={`lb-${p.id}`}
                            type="button"
                            aria-pressed={active}
                            className={`providers-select-chip ${active ? "is-selected" : ""}`}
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
                            <span className="providers-select-check" aria-hidden="true">
                              {active && <Check size={10} strokeWidth={3} />}
                            </span>
                            <span>{p.shortName}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </div>
              )}
            </>
          ) : (
            <>
              {/* Header của provider đang chọn */}
              <div className="providers-detail-head">
                <div className="providers-detail-title-wrap">
                  <h2 className="providers-detail-title">{activeProviderMeta.name}</h2>
                  <span className={`badge ${isProviderOn ? "ready" : "paused"}`}>
                    {isProviderOn ? t("models.providerOn") : t("models.providerOff")}
                  </span>
                </div>
                <div className="providers-detail-actions">
                  <button
                    type="button"
                    className="btn"
                    disabled={busy === `refresh:${activeProviderMeta.id}`}
                    onClick={() => void handleRefreshProviderModels()}
                  >
                    <RefreshCw
                      size={13}
                      className={busy === `refresh:${activeProviderMeta.id}` ? "chat-spin" : ""}
                    />
                    <span>
                      {busy === `refresh:${activeProviderMeta.id}`
                        ? t("models.scanning")
                        : isVi
                          ? "Quét model"
                          : "Fetch models"}
                    </span>
                  </button>
                  <button
                    type="button"
                    className="btn primary"
                    onClick={() => setShowAddForm((prev) => !prev)}
                  >
                    <Plus size={13} />
                    <span>{isVi ? "Thêm tài khoản" : "Add account"}</span>
                  </button>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={isProviderOn}
                    aria-label={`${activeProviderMeta.name} toggle`}
                    className={`ui-switch ${isProviderOn ? "checked" : ""}`}
                    onClick={() => void handleToggleProvider()}
                  >
                    <span className="ui-switch-thumb" />
                  </button>
                </div>
              </div>

              {/* Khu vực 1: Tài khoản (Flat Divider Rows) */}
              <div className="providers-section-block">
                <div className="providers-section-head">
                  <span className="providers-section-label">
                    {isVi ? "Tài khoản" : "Accounts"} ({providerProfiles.length})
                  </span>
                </div>

                {showAddForm && (
                  <form className="providers-add-inline" onSubmit={(e) => void handleAddProfile(e)}>
                    <input
                      className="input mono"
                      placeholder={t("setup.profileIdPlaceholder")}
                      value={newId}
                      autoFocus
                      onChange={(e) => setNewId(e.target.value)}
                    />
                    <input
                      className="input"
                      placeholder={t("setup.displayNamePlaceholder")}
                      value={newName}
                      onChange={(e) => setNewName(e.target.value)}
                    />
                    <button
                      type="submit"
                      className="btn primary"
                      disabled={!newId.trim() || busy === "create"}
                    >
                      {isVi ? "Tạo" : "Create"}
                    </button>
                    <button
                      type="button"
                      className="btn"
                      onClick={() => {
                        setShowAddForm(false);
                        setNewId("");
                        setNewName("");
                      }}
                    >
                      {isVi ? "Hủy" : "Cancel"}
                    </button>
                  </form>
                )}

                <div className="providers-flat-list">
                  {providerProfiles.length === 0 ? (
                    <div className="providers-empty">
                      {t("setup.emptyProfiles")} ({activeProviderMeta.shortName})
                    </div>
                  ) : (
                    providerProfiles.map((p) => {
                      const key = `${p.provider}/${p.id}`;
                      const isHeaded = Boolean(headedMap[key]);
                      const st = statusInfo(p);
                      const signedIn = isSignedIn(p);

                      return (
                        <div key={key} className="providers-account-row">
                          <div className="providers-account-main">
                            <div className="providers-account-info">
                              <div className="providers-account-title-line">
                                <span className="providers-account-name">{p.displayName}</span>
                                <span className={`badge ${st.cls}`}>{st.label}</span>
                                {p.preferHeaded && (
                                  <span className="badge neutral" style={{ fontSize: 10 }}>
                                    Headed
                                  </span>
                                )}
                              </div>
                              <div className="providers-account-sub mono">{key}</div>
                            </div>

                            <div className="providers-account-actions">
                              {p.loginInProgress ? (
                                <button
                                  type="button"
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
                                      isVi
                                        ? `Đã hoàn tất đăng nhập cho ${key}.`
                                        : `Completed sign-in for ${key}.`,
                                    )
                                  }
                                >
                                  <CheckCircle2 size={13} />
                                  <span>{isVi ? "Hoàn tất" : "Finish"}</span>
                                </button>
                              ) : !signedIn ? (
                                <button
                                  type="button"
                                  className="btn primary"
                                  disabled={busy === `login:${key}`}
                                  onClick={() =>
                                    void runAction(
                                      `login:${key}`,
                                      () => hubApi.loginProfile(p.provider, p.id),
                                      isVi
                                        ? `Đã mở cửa sổ đăng nhập cho ${key}.`
                                        : `Opened sign-in window for ${key}.`,
                                    )
                                  }
                                >
                                  <LogIn size={13} />
                                  <span>{t("setup.signIn")}</span>
                                </button>
                              ) : p.sessionRefreshDue ? (
                                <button
                                  type="button"
                                  className="btn primary"
                                  disabled={busy === `login:${key}`}
                                  onClick={() =>
                                    void runAction(
                                      `login:${key}`,
                                      () => hubApi.loginProfile(p.provider, p.id),
                                      isVi
                                        ? `Đã mở cửa sổ đăng nhập lại cho ${key}.`
                                        : `Opened re-sign-in window for ${key}.`,
                                    )
                                  }
                                >
                                  <LogIn size={13} />
                                  <span>{t("setup.signInAgain")}</span>
                                </button>
                              ) : p.disabled ? (
                                <button
                                  type="button"
                                  className="btn"
                                  disabled={busy === `toggle:${key}`}
                                  onClick={() =>
                                    void runAction(
                                      `toggle:${key}`,
                                      () => hubApi.resumeProfile(p.provider, p.id),
                                      isVi ? `Đã kích hoạt ${key}` : `Resumed ${key}`,
                                    )
                                  }
                                >
                                  <Play size={13} />
                                  <span>{t("setup.resume")}</span>
                                </button>
                              ) : (
                                <button
                                  type="button"
                                  className="btn"
                                  disabled={busy === `mode:${key}`}
                                  onClick={() => {
                                    const nextMode = isHeaded ? "headless-new" : "headed";
                                    void runAction(
                                      `mode:${key}`,
                                      async () => {
                                        await hubApi.setWindowMode(p.provider, p.id, nextMode);
                                        setHeadedMap((m) => ({
                                          ...m,
                                          [key]: nextMode === "headed",
                                        }));
                                      },
                                      isVi
                                        ? `Đã chuyển ${key} sang ${nextMode}`
                                        : `Switched ${key} to ${nextMode}`,
                                    );
                                  }}
                                >
                                  {isHeaded ? <EyeOff size={13} /> : <Eye size={13} />}
                                  <span>
                                    {isHeaded ? t("setup.hideBrowser") : t("setup.showBrowser")}
                                  </span>
                                </button>
                              )}

                              <button
                                type="button"
                                className="btn providers-more-btn"
                                aria-label={isVi ? "Thao tác khác" : "More actions"}
                                aria-haspopup="menu"
                                aria-expanded={menuState?.key === key}
                                onClick={(e) => {
                                  const rect = e.currentTarget.getBoundingClientRect();
                                  setMenuState((prev) =>
                                    prev?.key === key ? null : { key, rect },
                                  );
                                }}
                              >
                                <MoreHorizontal size={15} />
                              </button>
                            </div>
                          </div>

                          {p.sessionRefreshDue && !p.loginInProgress && (
                            <div className="providers-inline-note">
                              <span>{t("setup.sessionDue")}</span>
                              <button
                                type="button"
                                className="btn providers-note-btn"
                                disabled={busy === `snooze:${key}`}
                                onClick={() =>
                                  void runAction(
                                    `snooze:${key}`,
                                    () => hubApi.snoozeProfileRefreshReminder(p.provider, p.id),
                                    isVi
                                      ? `Đã gia hạn nhắc làm mới phiên 48h cho ${key}.`
                                      : `Snoozed 48h reminder for ${key}.`,
                                  )
                                }
                              >
                                {t("setup.snooze48h")}
                              </button>
                            </div>
                          )}

                          {p.loginInProgress && (
                            <div className="providers-inline-note">{t("setup.loginBanner")}</div>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>
              </div>

              {/* Khu vực 2: Models (Flat Divider Rows, không phân trang 15 dòng cứng) */}
              <div className="providers-section-block">
                <div className="providers-section-head">
                  <span className="providers-section-label">
                    Models ({providerModelsAll.length})
                  </span>
                  {providerModelsAll.length >= 4 && (
                    <div className="providers-model-search">
                      <Search size={12} className="models-search-icon" />
                      <input
                        className="input providers-model-search-input"
                        placeholder={isVi ? "Lọc model..." : "Filter models..."}
                        value={modelSearch}
                        onChange={(e) => setModelSearch(e.target.value)}
                      />
                      {modelSearch && (
                        <button
                          type="button"
                          className="settings-search-clear"
                          aria-label="Clear"
                          onClick={() => setModelSearch("")}
                        >
                          <X size={11} />
                        </button>
                      )}
                    </div>
                  )}
                </div>

                <div className="model-flat-list" role="list">
                  {visibleModels.length === 0 ? (
                    <div className="providers-empty">
                      {modelSearch
                        ? isVi
                          ? "Không có model khớp từ khóa."
                          : "No matching models."
                        : t("models.emptyProvider").replace(/\{p\}/g, activeProviderMeta.name)}
                    </div>
                  ) : (
                    visibleModels.map((m) => {
                      const profCount = m.supported_profiles?.length ?? 0;
                      const profTip = m.supported_profiles?.join(", ");
                      const levels =
                        m.supported_reasoning_levels && m.supported_reasoning_levels.length > 0
                          ? m.supported_reasoning_levels
                          : activeProviderMeta.id.includes("claude")
                            ? ["low", "medium", "high", "xhigh"]
                            : activeProviderMeta.id.includes("m365")
                              ? ["low", "high"]
                              : ["low", "medium", "high"];

                      return (
                        <div
                          key={m.id}
                          role="listitem"
                          className={`model-flat-row ${!isProviderOn || !m.enabled ? "is-dim" : ""}`}
                        >
                          <div className="model-flat-info">
                            <div className="model-flat-title-line">
                              <span className="model-flat-name">{m.display_name || m.id}</span>
                              {m.supports_reasoning && (
                                <span className="picker-reasoning-badge">Thinking</span>
                              )}
                            </div>
                            <div className="mono model-flat-id" title={profTip}>
                              {m.id}
                              {profCount > 0 ? ` · ${profCount} ${isVi ? "tài khoản" : "acc"}` : ""}
                            </div>
                          </div>

                          <div className="model-flat-controls">
                            {m.supports_reasoning ? (
                              <select
                                className="select model-flat-effort"
                                aria-label={`${m.id} reasoning effort`}
                                value={m.reasoning_override ?? ""}
                                onChange={(e) =>
                                  void handleOverrideModel(m.id, m.enabled, e.target.value)
                                }
                              >
                                <option value="">{t("models.effortDefault")}</option>
                                {levels.map((lvl) => (
                                  <option key={lvl} value={lvl}>
                                    {lvl === "low"
                                      ? t("models.effortLow")
                                      : lvl === "medium"
                                        ? t("models.effortMedium")
                                        : lvl === "high"
                                          ? t("models.effortHigh")
                                          : lvl === "xhigh"
                                            ? "XHigh"
                                            : lvl}
                                  </option>
                                ))}
                              </select>
                            ) : (
                              <span
                                className="providers-no-effort"
                                title={isVi ? "Model không hỗ trợ Thinking" : "No Thinking support"}
                              >
                                —
                              </span>
                            )}
                            <button
                              type="button"
                              role="switch"
                              aria-checked={m.enabled}
                              aria-label={`${m.display_name || m.id} enabled`}
                              className={`ui-switch ${m.enabled ? "checked" : ""}`}
                              onClick={() =>
                                void handleOverrideModel(m.id, !m.enabled, m.reasoning_override ?? "")
                              }
                            >
                              <span className="ui-switch-thumb" />
                            </button>
                          </div>
                        </div>
                      );
                    })
                  )}
                </div>
              </div>
            </>
          )}
        </section>
      </div>

      {/* Menu overflow cho từng profile */}
      {menuState && activeMenuProfile && (
        <ProfileOverflowMenu
          anchorRect={menuState.rect}
          profile={activeMenuProfile}
          isHeaded={Boolean(headedMap[menuState.key])}
          isVi={isVi}
          busyKey={busy}
          onClose={() => setMenuState(null)}
          onToggleBrowser={() => {
            const key = menuState.key;
            const isHeaded = Boolean(headedMap[key]);
            const nextMode = isHeaded ? "headless-new" : "headed";
            void runAction(
              `mode:${key}`,
              async () => {
                await hubApi.setWindowMode(
                  activeMenuProfile.provider,
                  activeMenuProfile.id,
                  nextMode,
                );
                setHeadedMap((m) => ({ ...m, [key]: nextMode === "headed" }));
              },
              isVi ? `Đã chuyển ${key} sang ${nextMode}` : `Switched ${key} to ${nextMode}`,
            );
          }}
          onFetchModels={() => {
            const key = menuState.key;
            void runAction(
              `fetch:${key}`,
              () => hubApi.refreshModels(activeMenuProfile.provider, activeMenuProfile.id),
              isVi ? `Đã quét danh sách model cho ${key}` : `Fetched models for ${key}`,
            );
          }}
          onTogglePause={() => {
            const key = menuState.key;
            void runAction(
              `toggle:${key}`,
              () =>
                activeMenuProfile.disabled
                  ? hubApi.resumeProfile(activeMenuProfile.provider, activeMenuProfile.id)
                  : hubApi.pauseProfile(activeMenuProfile.provider, activeMenuProfile.id),
              activeMenuProfile.disabled
                ? isVi
                  ? `Đã kích hoạt ${key}`
                  : `Resumed ${key}`
                : isVi
                  ? `Đã tạm dừng ${key}`
                  : `Paused ${key}`,
            );
          }}
          onDelete={() => {
            const key = menuState.key;
            void runAction(
              `del:${key}`,
              () => hubApi.deleteProfile(activeMenuProfile.provider, activeMenuProfile.id),
              isVi ? `Đã xóa sạch ${key}` : `Deleted ${key}`,
            );
          }}
        />
      )}

      {/* Modal Sao lưu / Nhập .codexprofiles */}
      {backupModalOpen &&
        createPortal(
          <div className="ws-modal-backdrop" onClick={() => setBackupModalOpen(false)}>
            <div
              className="providers-modal-card"
              role="dialog"
              aria-modal="true"
              aria-label={t("setup.backupTitle")}
              onClick={(e) => e.stopPropagation()}
            >
              <div className="providers-modal-head">
                <div>
                  <h3 className="providers-modal-title">{t("setup.backupTitle")}</h3>
                  <p className="providers-detail-desc">{t("setup.backupDesc")}</p>
                </div>
                <button
                  type="button"
                  className="chat-icon-btn"
                  aria-label="Close"
                  onClick={() => setBackupModalOpen(false)}
                >
                  <X size={15} />
                </button>
              </div>

              <div className="providers-modal-body">
                <input
                  className="input"
                  type="password"
                  placeholder={t("setup.backupPassPlaceholder")}
                  value={bundlePass}
                  onChange={(e) => setBundlePass(e.target.value)}
                />

                <div className="providers-modal-switch-row">
                  <span>{t("setup.backupIncludeChrome")}</span>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={includeChromeUserData}
                    aria-label={t("setup.backupIncludeChrome")}
                    className={`ui-switch ${includeChromeUserData ? "checked" : ""}`}
                    onClick={() => setIncludeChromeUserData((prev) => !prev)}
                  >
                    <span className="ui-switch-thumb" />
                  </button>
                </div>

                <div className="providers-modal-switch-row">
                  <span>{t("setup.backupOverwrite")}</span>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={overwriteImport}
                    aria-label={t("setup.backupOverwrite")}
                    className={`ui-switch ${overwriteImport ? "checked" : ""}`}
                    onClick={() => setOverwriteImport((prev) => !prev)}
                  >
                    <span className="ui-switch-thumb" />
                  </button>
                </div>

                <div className="providers-modal-actions">
                  <button
                    type="button"
                    className="btn primary"
                    disabled={bundlePass.trim().length < 4 || busy === "export"}
                    onClick={async () => {
                      setBusy("export");
                      try {
                        const res = await hubApi.exportProfilesBinary(bundlePass, {
                          includeChromeUserData,
                        });
                        const sizeKb = res.blob.size / 1024;
                        const sizeLabel =
                          sizeKb >= 1024
                            ? `${(sizeKb / 1024).toFixed(2)} MB`
                            : `${sizeKb.toFixed(1)} KB`;
                        const url = URL.createObjectURL(res.blob);
                        const a = document.createElement("a");
                        a.href = url;
                        a.download = res.filename;
                        a.click();
                        window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
                        notify(
                          res.webviewCookieCount > 0
                            ? `Đã xuất ${res.profileCount} profile (${res.fileCount} tệp, ${res.webviewCookieCount} cookie WebView, ${sizeLabel}).`
                            : `Đã xuất ${res.profileCount} profile (${res.fileCount} tệp, ${sizeLabel}).`,
                        );
                      } catch (e) {
                        notify(`Lỗi export: ${(e as Error).message}`);
                      } finally {
                        setBusy(null);
                      }
                    }}
                  >
                    <Download size={13} />
                    <span>{t("setup.backupExport")}</span>
                  </button>

                  <label className="btn" style={{ cursor: "pointer" }}>
                    <Upload size={13} />
                    <span>{t("setup.backupImport")}</span>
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
                          const res = await hubApi.importProfilesBinary(
                            bundlePass,
                            file,
                            overwriteImport,
                          );
                          notify(
                            (res.webviewCookiesImported ?? 0) > 0
                              ? `Đã nhập ${res.importedProfiles.length} profile (${res.skippedProfiles.length} bỏ qua, ${res.webviewCookiesImported} cookie WebView).`
                              : `Đã nhập ${res.importedProfiles.length} profile (${res.skippedProfiles.length} bỏ qua).`,
                          );
                          await load();
                          setBackupModalOpen(false);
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
          </div>,
          document.body,
        )}
    </div>
  );
}
