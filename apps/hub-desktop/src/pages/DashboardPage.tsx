import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  Bot,
  Cpu,
  Eye,
  EyeOff,
  LogIn,
  RefreshCw,
  Square,
  Trash2,
} from "lucide-react";
import {
  DashboardAlert,
  DashboardLiveTurn,
  DashboardProfileHealth,
  DashboardRecentEvent,
  DashboardSnapshot,
  DashboardStreamState,
  hubApi,
  subscribeDashboardEvents,
} from "../lib/api";
import { MessageKey, useI18n } from "../lib/i18n";

export type AppRoute = "chat" | "monitor" | "assistant" | "settings";

const TURN_PHASES = [
  "queued",
  "acquiring",
  "navigating",
  "selecting_model",
  "submitting",
  "generating",
  "extracting",
] as const;

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 MB";
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.round(bytes / 1024)} KB`;
}

function formatDurationMs(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) return "—";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  const m = Math.floor(ms / 60_000);
  const s = Math.floor((ms % 60_000) / 1000);
  return `${m}m${String(s).padStart(2, "0")}s`;
}

function formatUptime(sec: number): string {
  if (sec < 60) return `${sec}s`;
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m ${sec % 60}s`;
}

function formatClock(ms: number): string {
  try {
    return new Date(ms).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return "—";
  }
}

function phaseLabelKey(phase: string): MessageKey {
  switch (phase) {
    case "queued":
      return "dash.phase.queued";
    case "acquiring":
      return "dash.phase.acquiring";
    case "navigating":
      return "dash.phase.navigating";
    case "selecting_model":
      return "dash.phase.selecting_model";
    case "submitting":
      return "dash.phase.submitting";
    case "generating":
      return "dash.phase.generating";
    case "extracting":
      return "dash.phase.extracting";
    default:
      return "dash.phase.queued";
  }
}

function eventStatusMeta(ev: DashboardRecentEvent, t: (k: MessageKey) => string) {
  const s = ev.status.toLowerCase();
  if (s === "blocked" || ev.category === "blocked" || ev.category === "quota") {
    return { cls: "cooldown", label: t("dash.status.blocked") };
  }
  if (s !== "ok") {
    return { cls: "error", label: t("dash.status.err") };
  }
  if (!ev.hasEnvelope) {
    return { cls: "neutral", label: t("dash.status.noEnv") };
  }
  return { cls: "ready", label: t("dash.status.ok") };
}

function profileBadgeClass(status: string): string {
  if (status === "ready") return "ready";
  if (status === "paused") return "paused";
  if (status === "blocked" || status === "signed_out") return "error";
  return "cooldown";
}

export function DashboardPage({
  notify,
  gatewayStartupError,
  embedded = false,
  onNavigate,
  onOpenSettings,
  onOpenMonitoringTab,
  onOpenDiagnostic,
}: {
  notify: (msg: string) => void;
  gatewayStartupError?: string | null;
  embedded?: boolean;
  onNavigate: (route: AppRoute) => void;
  onOpenSettings?: (section: "profiles" | "models" | "assistant") => void;
  onOpenMonitoringTab?: (tab: "usage" | "performance" | "diagnostics") => void;
  onOpenDiagnostic: (rpId: string) => void;
}) {
  const { t } = useI18n();
  const [snap, setSnap] = useState<DashboardSnapshot | null>(null);
  const [streamState, setStreamState] = useState<DashboardStreamState>("connecting");
  const [isVisible, setIsVisible] = useState(() => document.visibilityState === "visible");
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [nowTick, setNowTick] = useState(() => Date.now());
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    const updateVis = () => setIsVisible(document.visibilityState === "visible");
    const onHide = () => setIsVisible(false);
    document.addEventListener("visibilitychange", updateVis);
    window.addEventListener("pagehide", onHide);
    return () => {
      document.removeEventListener("visibilitychange", updateVis);
      window.removeEventListener("pagehide", onHide);
    };
  }, []);

  // Chỉ giữ luồng SSE mở khi trang Dashboard đang hiển thị và không bị xung đột cổng.
  useEffect(() => {
    abortRef.current?.abort();
    abortRef.current = null;
    if (!isVisible || gatewayStartupError) {
      setStreamState(gatewayStartupError ? "offline" : "connecting");
      return;
    }
    const controller = new AbortController();
    abortRef.current = controller;
    subscribeDashboardEvents(
      {
        onSnapshot: (next) => setSnap(next),
        onState: (st) => setStreamState(st),
      },
      controller.signal,
    );
    return () => {
      controller.abort();
      if (abortRef.current === controller) abortRef.current = null;
    };
  }, [isVisible, gatewayStartupError]);

  // Chỉ chạy interval 1s đếm thời gian live khi thực sự có turn đang sống.
  const hasLiveTurns = (snap?.liveTurns.length ?? 0) > 0;
  useEffect(() => {
    if (!isVisible || !hasLiveTurns) return;
    setNowTick(Date.now());
    const id = window.setInterval(() => setNowTick(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [isVisible, hasLiveTurns]);

  const manualRefresh = useCallback(async () => {
    setBusyKey("refresh");
    try {
      setSnap(await hubApi.getDashboardSnapshot());
    } catch (e) {
      notify(`Lỗi tải Dashboard: ${(e as Error).message}`);
    } finally {
      setBusyKey(null);
    }
  }, [notify]);

  const alerts = useMemo<DashboardAlert[]>(() => {
    const base = snap?.alerts ? [...snap.alerts] : [];
    if (gatewayStartupError && !base.some((a) => a.code === "port_conflict")) {
      base.unshift({
        code: "port_conflict",
        severity: "error",
        message: gatewayStartupError,
        provider: null,
        profileId: null,
        action: "open_setup",
      });
    }
    return base;
  }, [snap?.alerts, gatewayStartupError]);

  const handleAlertAction = async (alert: DashboardAlert) => {
    setBusyKey(`alert:${alert.code}:${alert.provider ?? ""}:${alert.profileId ?? ""}`);
    try {
      if (alert.action === "show_browser" && alert.provider && alert.profileId) {
        const res = await hubApi.setWindowMode(alert.provider, alert.profileId, "headed");
        notify(res.message);
        await manualRefresh();
      } else if (alert.action === "sign_in" && alert.provider && alert.profileId) {
        const res = await hubApi.loginProfile(alert.provider, alert.profileId);
        notify(res.message);
        await manualRefresh();
      } else if (alert.action === "clear_cache") {
        const res = await hubApi.clearStorageCaches();
        notify(`Đã dọn ${formatBytes(res.freedBytes)} cache (giữ nguyên cookie).`);
        await manualRefresh();
      } else if (alert.action === "connect_codex") {
        await hubApi.connectCodex(false, "compatibility-v1");
        notify(t("setup.codexConnectOk"));
        await manualRefresh();
      } else if (alert.action === "install_browser") {
        notify("Đang tải Chrome for Testing...");
        await hubApi.installBrowser();
        notify(t("setup.installCftOk"));
        await manualRefresh();
      } else if (alert.action === "refresh_limits" && alert.provider && alert.profileId) {
        await hubApi.refreshLimits(alert.provider, alert.profileId, true);
        notify(`Đã kiểm tra lại hạn mức ${alert.provider}/${alert.profileId}.`);
        await manualRefresh();
      } else {
        if (onOpenSettings) onOpenSettings("profiles");
        else onNavigate("settings");
      }
    } catch (e) {
      notify(`Lỗi thao tác nhanh: ${(e as Error).message}`);
    } finally {
      setBusyKey(null);
    }
  };

  const alertActionLabel = (action: string) => {
    switch (action) {
      case "show_browser":
        return t("dash.action.showBrowser");
      case "sign_in":
        return t("dash.action.signIn");
      case "clear_cache":
        return t("dash.action.clearCache");
      case "connect_codex":
        return t("dash.action.connectCodex");
      case "install_browser":
        return t("dash.action.installBrowser");
      case "refresh_limits":
        return t("dash.action.refreshLimits");
      default:
        return t("dash.action.openSetup");
    }
  };

  const handleCancelTurn = async (turnId: string) => {
    setBusyKey(`cancel:${turnId}`);
    try {
      const res = await hubApi.cancelTurn(turnId);
      notify(res.message);
    } catch (e) {
      notify(`Lỗi hủy turn: ${(e as Error).message}`);
    } finally {
      setBusyKey(null);
    }
  };

  const handleCancelAll = async () => {
    setBusyKey("cancel-all");
    try {
      const res = await hubApi.cancelAllTurns();
      notify(res.message);
    } catch (e) {
      notify(`Lỗi hủy tất cả: ${(e as Error).message}`);
    } finally {
      setBusyKey(null);
    }
  };

  const handleToggleBrowserProfile = async (p: DashboardProfileHealth) => {
    const isHeaded = p.windowMode === "headed";
    const nextMode = isHeaded ? "headless-new" : "headed";
    setBusyKey(`mode:${p.provider}/${p.id}`);
    try {
      const res = await hubApi.setWindowMode(p.provider, p.id, nextMode);
      notify(res.message);
      await manualRefresh();
    } catch (e) {
      notify(
        `${isHeaded ? "Lỗi ẩn trình duyệt" : "Lỗi mở trình duyệt"}: ${(e as Error).message}`,
      );
    } finally {
      setBusyKey(null);
    }
  };

  const handleRefreshProfile = async (p: DashboardProfileHealth) => {
    setBusyKey(`lim:${p.provider}/${p.id}`);
    try {
      await hubApi.refreshLimits(p.provider, p.id, false);
      notify(`Đã làm mới hạn mức ${p.provider}/${p.id}.`);
      await manualRefresh();
    } catch (e) {
      notify(`Lỗi làm mới ${p.provider}/${p.id}: ${(e as Error).message}`);
    } finally {
      setBusyKey(null);
    }
  };

  const liveTurns: DashboardLiveTurn[] = snap?.liveTurns ?? [];
  const runningCount = liveTurns.filter((x) => x.state !== "queued").length;
  const queuedCount = liveTurns.filter((x) => x.state === "queued").length;
  const webviewRssMb = snap?.resources.webviewRssMb ?? 0;
  const webviewCpuPct = snap?.resources.webviewCpuPct ?? 0;
  const webviewProcs = snap?.resources.webviewProcs ?? 0;
  const webviewTabs = snap?.resources.webviewTabs ?? 0;
  const totalRamMb =
    (snap?.resources.rustRssMb ?? 0) + webviewRssMb + (snap?.resources.chromeRssMb ?? 0);
  const totalCpuPct =
    (snap?.resources.rustCpuPct ?? 0) + webviewCpuPct + (snap?.resources.chromeCpuPct ?? 0);

  const streamBadgeClass =
    streamState === "live"
      ? "ready"
      : streamState === "polling" || streamState === "connecting"
        ? "cooldown"
        : "error";
  const streamBadgeText =
    streamState === "live"
      ? t("dash.streamLive")
      : streamState === "polling"
        ? t("dash.streamPolling")
        : streamState === "connecting"
          ? t("dash.streamConnecting")
          : t("dash.streamOffline");

  return (
    <div className={embedded ? "monitor-embedded-body" : "page-container"}>
      <div className="between">
        {embedded ? (
          <div />
        ) : (
          <div>
            <h1 className="page-title">{t("dash.title")}</h1>
            <p className="page-desc">{t("dash.desc")}</p>
          </div>
        )}
        <div className="row">
          <span className={`badge ${streamBadgeClass}`}>
            <span className="dot-live" /> {streamBadgeText}
          </span>
          <button
            className="btn"
            disabled={busyKey === "refresh" || Boolean(gatewayStartupError)}
            onClick={() => void manualRefresh()}
          >
            <RefreshCw size={14} /> {t("common.refresh")}
          </button>
        </div>
      </div>

      {/* 1. Dải Action Required (chỉ hiện khi có cảnh báo) */}
      {alerts.length > 0 && (
        <div className="alert-strip">
          {alerts.map((al, idx) => {
            const key = `${al.code}-${al.provider ?? ""}-${al.profileId ?? ""}-${idx}`;
            return (
              <div key={key} className={`alert-item ${al.severity === "error" ? "error" : ""}`}>
                <div className="row" style={{ gap: 8, flexWrap: "nowrap" }}>
                  <AlertTriangle size={15} style={{ flexShrink: 0 }} />
                  <span>{al.message}</span>
                </div>
                <button
                  className="btn"
                  style={{ flexShrink: 0 }}
                  disabled={busyKey !== null}
                  onClick={() => void handleAlertAction(al)}
                >
                  {al.action === "sign_in" && <LogIn size={13} />}
                  {al.action === "show_browser" && <Eye size={13} />}
                  {al.action === "clear_cache" && <Trash2 size={13} />}
                  {alertActionLabel(al.action)}
                </button>
              </div>
            );
          })}
        </div>
      )}

      {/* 2. 4 KPI Cards */}
      <div className="dash-kpis">
        <div className="dash-kpi">
          <div className="stat-label">{t("dash.kpi.gateway")}</div>
          <div className="dash-kpi-value">
            {snap
              ? `${snap.gateway.draining ? "Draining" : "Online"} · :${snap.gateway.port}`
              : gatewayStartupError
                ? t("gateway.portConflict")
                : "—"}
          </div>
          <div className="dash-kpi-sub">
            {snap
              ? `${snap.gateway.codexConnected ? t("dash.kpi.codexConnected") : t("dash.kpi.codexDisconnected")} · ↑ ${formatUptime(snap.gateway.uptimeSec)}`
              : "—"}
          </div>
        </div>

        <div className="dash-kpi">
          <div className="stat-label">{t("dash.kpi.liveTurns")}</div>
          <div className="dash-kpi-value">
            {runningCount} {t("dash.kpi.running")} · {queuedCount} {t("dash.kpi.queued")}
          </div>
          <div className="dash-kpi-sub">
            {`${t("dash.kpi.queueCap")}: ${snap?.gateway.maxConcurrentTurnsPerProfile ?? 1}/profile`}
          </div>
        </div>

        <div className="dash-kpi">
          <div className="stat-label">{t("dash.kpi.resources")}</div>
          <div className="dash-kpi-value">
            {snap ? `${totalRamMb.toFixed(0)} MB` : "—"}
          </div>
          <div className="dash-kpi-sub">
            {snap
              ? webviewProcs > 0
                ? `CPU ${totalCpuPct.toFixed(1)}% (Rust ${snap.resources.rustCpuPct.toFixed(1)}% · WebView ${webviewCpuPct.toFixed(1)}% · Chrome ${snap.resources.chromeCpuPct.toFixed(1)}%)`
                : `CPU ${totalCpuPct.toFixed(1)}% (Rust ${snap.resources.rustCpuPct.toFixed(1)}% · Chrome ${snap.resources.chromeCpuPct.toFixed(1)}%)`
              : "—"}
          </div>
        </div>

        <div className="dash-kpi">
          <div className="stat-label">{t("dash.kpi.today")}</div>
          <div className="dash-kpi-value">
            {snap
              ? `${snap.todayStats.totalTurns} ${t("dash.kpi.turns")} · ${snap.todayStats.successRatePct.toFixed(1)}%`
              : "—"}
          </div>
          <div className="dash-kpi-sub">
            {snap
              ? `avg ${formatDurationMs(snap.todayStats.avgTotalTurnMs)} · ${snap.todayStats.errorCount} ${t("dash.kpi.errors")} · ${snap.todayStats.blockedCount} ${t("dash.kpi.blocked")}`
              : "—"}
          </div>
        </div>
      </div>

      {/* 3. Live Turns & Queue */}
      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between">
          <div className="row" style={{ gap: 8 }}>
            <Activity size={16} />
            <strong>{t("dash.live.title")}</strong>
            <span className="badge neutral">{liveTurns.length}</span>
          </div>
          {liveTurns.length > 0 && (
            <button
              className="btn danger"
              disabled={busyKey === "cancel-all"}
              onClick={() => void handleCancelAll()}
            >
              <Square size={12} /> {t("dash.live.cancelAll")}
            </button>
          )}
        </div>

        {liveTurns.length === 0 ? (
          <div style={{ color: "var(--color-text-tertiary)", fontSize: 13 }}>
            {t("dash.live.empty")}
          </div>
        ) : (
          <div className="turn-list">
            {liveTurns.map((turn) => {
              const activeIdx = Math.max(
                0,
                TURN_PHASES.indexOf(turn.state as (typeof TURN_PHASES)[number]),
              );
              const liveElapsed = Math.max(turn.elapsedMs, nowTick - turn.startedAtMs);
              return (
                <div key={turn.turnId} className="turn-item">
                  <div className="between">
                    <div className="row" style={{ gap: 8 }}>
                      <span className="mono" style={{ color: "var(--color-text-primary)" }}>
                        {turn.provider}/{turn.profileId}
                      </span>
                      <span className="badge neutral">{turn.modelSlug}</span>
                      <span className="badge neutral">{turn.clientType}</span>
                      {turn.queuePosition != null && (
                        <span className="badge cooldown">
                          {t("dash.live.queuePos")} #{turn.queuePosition}
                        </span>
                      )}
                    </div>
                    <div className="row" style={{ gap: 8 }}>
                      <span className="mono">{formatDurationMs(liveElapsed)}</span>
                      <button
                        className="btn danger"
                        style={{ height: 26, padding: "0 8px", fontSize: 11 }}
                        disabled={busyKey === `cancel:${turn.turnId}`}
                        onClick={() => void handleCancelTurn(turn.turnId)}
                      >
                        {t("dash.live.cancel")}
                      </button>
                    </div>
                  </div>
                  <div className="phase-track">
                    {TURN_PHASES.map((phase, idx) => {
                      const cls =
                        idx < activeIdx ? "done" : idx === activeIdx ? "active" : "";
                      return (
                        <div key={phase} className={`phase-seg ${cls}`}>
                          <div className="phase-bar" />
                          <span className="phase-label">{t(phaseLabelKey(phase))}</span>
                        </div>
                      );
                    })}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* 4. 2 cột song song: Profiles Health & Tài nguyên */}
      <div className="dash-split">
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between">
            <strong>{t("dash.profiles.title")}</strong>
            <button
              className="btn"
              style={{ height: 26, padding: "0 8px", fontSize: 12 }}
              onClick={() =>
                onOpenSettings ? onOpenSettings("profiles") : onNavigate("settings")
              }
            >
              {t("dash.profiles.openSetup")} <ArrowRight size={12} />
            </button>
          </div>
          {!snap || snap.profiles.length === 0 ? (
            <div style={{ color: "var(--color-text-tertiary)", fontSize: 13 }}>
              {t("dash.profiles.empty")}
            </div>
          ) : (
            <div className="metric-list">
              {snap.profiles.map((p) => (
                <div key={`${p.provider}/${p.id}`} className="metric-row" style={{ gap: 10 }}>
                  <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 3 }}>
                    <div className="row" style={{ gap: 6 }}>
                      <span className="mono" style={{ color: "var(--color-text-primary)" }}>
                        {p.provider}/{p.id}
                      </span>
                      <span className={`badge ${profileBadgeClass(p.status)}`}>{p.status}</span>
                      {p.sessionRefreshDue && (
                        <span className="badge cooldown">48h</span>
                      )}
                    </div>
                    <div className="dash-kpi-sub">
                      {`${p.activeTabs} ${t("dash.profiles.tabs")}`}
                      {p.resetAtMs ? ` · ${t("dash.profiles.resetAt")} ${formatClock(p.resetAtMs)}` : ""}
                    </div>
                  </div>
                  <div className="row" style={{ gap: 6, flexShrink: 0 }}>
                    <button
                      className={p.windowMode === "headed" ? "btn primary" : "btn"}
                      style={{ height: 26, padding: "0 8px", fontSize: 11 }}
                      disabled={busyKey !== null}
                      onClick={() => void handleToggleBrowserProfile(p)}
                    >
                      {p.windowMode === "headed" ? (
                        <>
                          <EyeOff size={12} /> {t("dash.action.hideBrowser")}
                        </>
                      ) : (
                        <>
                          <Eye size={12} /> {t("dash.action.showBrowser")}
                        </>
                      )}
                    </button>
                    <button
                      className="btn"
                      style={{ height: 26, padding: "0 8px", fontSize: 11 }}
                      disabled={busyKey !== null}
                      onClick={() => void handleRefreshProfile(p)}
                    >
                      <RefreshCw size={12} />
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between">
            <div className="row" style={{ gap: 8 }}>
              <Cpu size={15} />
              <strong>{t("dash.res.title")}</strong>
            </div>
          </div>
          <div className="metric-list">
            <div className="metric-row">
              <span style={{ color: "var(--color-text-secondary)" }}>{t("dash.res.rust")}</span>
              <span className="mono">
                {snap ? `${snap.resources.rustRssMb.toFixed(1)} MB · ${snap.resources.rustCpuPct.toFixed(1)}% CPU` : "—"}
              </span>
            </div>
            <div className="metric-row">
              <span
                style={{ color: "var(--color-text-secondary)", cursor: "help" }}
                title={t("dash.res.webviewHint")}
              >
                {t("dash.res.webview")} ⓘ
              </span>
              <span className="mono">
                {snap
                  ? `${webviewRssMb.toFixed(1)} MB · ${webviewCpuPct.toFixed(1)}% · ${webviewTabs} tab (${webviewProcs} proc)`
                  : "—"}
              </span>
            </div>
            <div className="metric-row">
              <span style={{ color: "var(--color-text-secondary)" }}>{t("dash.res.chrome")}</span>
              <span className="mono">
                {snap
                  ? `${snap.resources.chromeRssMb.toFixed(1)} MB · ${snap.resources.chromeCpuPct.toFixed(1)}% · ${snap.resources.chromeProcs} proc`
                  : "—"}
              </span>
            </div>
            <div className="metric-row">
              <span style={{ color: "var(--color-text-secondary)" }}>{t("dash.res.renderers")}</span>
              <span className="mono">
                {snap
                  ? `${snap.resources.renderers} / ${snap.resources.heavyRenderers} / ${snap.resources.extensionProcs}`
                  : "—"}
              </span>
            </div>
            <div className="metric-row">
              <span style={{ color: "var(--color-text-secondary)" }}>{t("dash.res.defunct")}</span>
              {snap && snap.resources.defunctCount > 0 ? (
                <span className="badge cooldown">{snap.resources.defunctCount}</span>
              ) : (
                <span className="mono">{snap?.resources.defunctCount ?? 0}</span>
              )}
            </div>
            <div className="metric-row">
              <span style={{ color: "var(--color-text-secondary)" }}>{t("dash.res.cache")}</span>
              <div className="row" style={{ gap: 8 }}>
                <span className="mono">{formatBytes(snap?.resources.cacheBytes ?? 0)}</span>
                <button
                  className="btn"
                  style={{ height: 26, padding: "0 8px", fontSize: 11 }}
                  disabled={busyKey !== null}
                  onClick={() =>
                    void handleAlertAction({
                      code: "high_cache",
                      severity: "warning",
                      message: "",
                      provider: null,
                      profileId: null,
                      action: "clear_cache",
                    })
                  }
                >
                  <Trash2 size={12} /> {t("dash.res.clearCache")}
                </button>
              </div>
            </div>
            <div className="metric-row">
              <div className="row" style={{ gap: 6, color: "var(--color-text-secondary)" }}>
                <Bot size={14} />
                <span>{t("dash.res.assistant")}</span>
              </div>
              <div className="row" style={{ gap: 6 }}>
                {snap && (
                  <>
                    <span className={`badge ${snap.assistant.enabled ? "ready" : "paused"}`}>
                      {snap.assistant.enabled ? t("dash.res.on") : t("dash.res.off")}
                    </span>
                    <span className={`badge ${snap.assistant.telegramRunning ? "ready" : "neutral"}`}>
                      {snap.assistant.telegramRunning ? t("dash.res.tgRunning") : t("dash.res.tgStopped")}
                    </span>
                    <span className="mono">
                      {snap.assistant.threadsCount} {t("dash.res.threads")}
                    </span>
                  </>
                )}
                <button
                  className="btn"
                  style={{ height: 26, padding: "0 8px", fontSize: 11 }}
                  onClick={() =>
                    onOpenSettings ? onOpenSettings("assistant") : onNavigate("assistant")
                  }
                >
                  {t("dash.res.openAssistant")}
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>

      {/* 5. Sự kiện gần nhất (8 dòng) */}
      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="between">
          <strong>{t("dash.events.title")}</strong>
          <button
            className="btn"
            style={{ height: 26, padding: "0 8px", fontSize: 12 }}
            onClick={() =>
              onOpenMonitoringTab ? onOpenMonitoringTab("diagnostics") : onNavigate("monitor")
            }
          >
            {t("dash.events.openDiag")} <ArrowRight size={12} />
          </button>
        </div>

        {!snap || snap.recentEvents.length === 0 ? (
          <div style={{ color: "var(--color-text-tertiary)", fontSize: 13 }}>
            {t("dash.events.empty")}
          </div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t("dash.events.colTime")}</th>
                  <th>{t("dash.events.colStatus")}</th>
                  <th>{t("dash.events.colProfile")}</th>
                  <th>{t("dash.events.colModel")}</th>
                  <th>{t("dash.events.colDuration")}</th>
                  <th>{t("dash.events.colSource")}</th>
                </tr>
              </thead>
              <tbody>
                {snap.recentEvents.map((ev) => {
                  const meta = eventStatusMeta(ev, t);
                  return (
                    <tr
                      key={ev.rpId}
                      className="event-row"
                      onClick={() => onOpenDiagnostic(ev.rpId)}
                    >
                      <td className="mono">{formatClock(ev.timestampMs)}</td>
                      <td>
                        <span className={`badge ${meta.cls}`}>{meta.label}</span>
                      </td>
                      <td className="mono">
                        {ev.provider}/{ev.profileId}
                      </td>
                      <td className="mono">{ev.modelSlug}</td>
                      <td className="mono">{formatDurationMs(ev.totalMs)}</td>
                      <td className="mono">{ev.extractionSource ?? ev.category}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
