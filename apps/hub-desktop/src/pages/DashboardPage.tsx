import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  Bot,
  Eye,
  LogIn,
  RefreshCw,
  Square,
  Trash2,
} from "lucide-react";
import {
  HourlyActivityChart,
  LiveResourceSparkline,
  MiniKpiSparkline,
  OutcomeDonutChart,
  PhaseBreakdownBar,
  RecentLatencyChart,
  ResourceHistoryPoint,
} from "../components/MonitorCharts";
import {
  DashboardAlert,
  DashboardLiveTurn,
  DashboardSnapshot,
  DashboardStreamState,
  DiagnosticEntry,
  hubApi,
  PerformanceEntry,
  subscribeDashboardEvents,
} from "../lib/api";
import { MessageKey, useI18n } from "../lib/i18n";

export type AppRoute = "chat" | "agents" | "cron" | "monitor" | "settings";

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

export function DashboardPage({
  notify,
  gatewayStartupError,
  embedded = false,
  onStreamStateChange,
  onNavigate,
  onOpenSettings,
  onOpenMonitoringTab,
}: {
  notify: (msg: string) => void;
  gatewayStartupError?: string | null;
  embedded?: boolean;
  onStreamStateChange?: (st: DashboardStreamState) => void;
  onNavigate: (route: AppRoute) => void;
  onOpenSettings?: (section: "providers" | "profiles" | "models" | "assistant") => void;
  onOpenMonitoringTab?: (tab: "profiles" | "usage" | "performance" | "diagnostics") => void;
  onOpenDiagnostic?: (rpId: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [snap, setSnap] = useState<DashboardSnapshot | null>(null);
  const [streamState, setStreamState] = useState<DashboardStreamState>("connecting");
  const [isVisible, setIsVisible] = useState(() => document.visibilityState === "visible");
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [nowTick, setNowTick] = useState(() => Date.now());
  const [activityChartMode, setActivityChartMode] = useState<"traffic" | "latency">("traffic");
  const [resourceChartMode, setResourceChartMode] = useState<"ram" | "cpu">("ram");
  const [diagHistory, setDiagHistory] = useState<DiagnosticEntry[]>([]);
  const [perfHistory, setPerfHistory] = useState<PerformanceEntry[]>([]);
  const [resHistory, setResHistory] = useState<ResourceHistoryPoint[]>([]);
  const lastActivityKeyRef = useRef<string>("");
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    onStreamStateChange?.(streamState);
  }, [streamState, onStreamStateChange]);

  const loadChartHistory = useCallback(async () => {
    if (gatewayStartupError) return;
    try {
      const [dRes, pRes] = await Promise.all([
        hubApi.getDiagnostics("all", "all").catch(() => ({ data: [] })),
        hubApi.getPerformance().catch(() => ({ data: [] })),
      ]);
      setDiagHistory(dRes.data);
      setPerfHistory(pRes.data);
    } catch {
      // Giữ nguyên dữ liệu biểu đồ cũ nếu gọi tạm lỗi.
    }
  }, [gatewayStartupError]);

  useEffect(() => {
    void loadChartHistory();
  }, [loadChartHistory]);

  // Tự làm mới snapshot tức thì (throttle 400ms) và biểu đồ (throttle 5s) khi cửa sổ lấy lại focus.
  const lastFocusRefreshRef = useRef<number>(0);
  const lastSnapFocusRefreshRef = useRef<number>(0);
  useEffect(() => {
    const onFocus = () => {
      const now = Date.now();
      if (!gatewayStartupError && now - lastSnapFocusRefreshRef.current >= 400) {
        lastSnapFocusRefreshRef.current = now;
        void hubApi
          .getDashboardSnapshot()
          .then((next) => setSnap(next))
          .catch(() => {});
      }
      if (now - lastFocusRefreshRef.current < 5000) return;
      lastFocusRefreshRef.current = now;
      void loadChartHistory();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [gatewayStartupError, loadChartHistory]);

  // Ghi nhận chuỗi RAM/CPU live (ring buffer 45 mẫu gần nhất) mỗi khi nhận SSE snapshot.
  useEffect(() => {
    if (!snap) return;
    const ramMb =
      (snap.resources.rustRssMb ?? 0) +
      (snap.resources.webviewRssMb ?? 0) +
      (snap.resources.chromeRssMb ?? 0);
    const cpuPct =
      (snap.resources.rustCpuPct ?? 0) +
      (snap.resources.webviewCpuPct ?? 0) +
      (snap.resources.chromeCpuPct ?? 0);
    setResHistory((prev) => {
      const pt: ResourceHistoryPoint = { ts: Date.now(), ramMb, cpuPct };
      if (prev.length === 0) return [pt, pt];
      const next = [...prev, pt];
      return next.length > 45 ? next.slice(next.length - 45) : next;
    });
    const activityKey = `${snap.todayStats.totalTurns}|${snap.todayStats.okCount}|${snap.todayStats.errorCount}|${snap.todayStats.blockedCount}|${snap.todayStats.imageRequests}|${snap.todayStats.ttsRequests}|${snap.recentEvents[0]?.rpId ?? ""}`;
    if (lastActivityKeyRef.current !== "" && activityKey !== lastActivityKeyRef.current) {
      void loadChartHistory();
    }
    lastActivityKeyRef.current = activityKey;
  }, [snap, loadChartHistory]);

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
      const [nextSnap] = await Promise.all([
        hubApi.getDashboardSnapshot(),
        loadChartHistory(),
      ]);
      setSnap(nextSnap);
    } catch (e) {
      notify(`Lỗi tải Dashboard: ${(e as Error).message}`);
    } finally {
      setBusyKey(null);
    }
  }, [notify, loadChartHistory]);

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
        if (onOpenSettings) onOpenSettings("providers");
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

  const miniRamSeries = useMemo(() => resHistory.slice(-18).map((p) => p.ramMb), [resHistory]);

  return (
    <div className={embedded ? "monitor-embedded-body" : "page-container"}>
      {!embedded && (
        <div className="between">
          <div>
            <h1 className="page-title">{t("dash.title")}</h1>
            <p className="page-desc">{t("dash.desc")}</p>
          </div>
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
      )}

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
            {snap && (
              <span
                className={`dash-status-dot ${snap.gateway.draining ? "warn" : ""}`}
                aria-hidden="true"
              />
            )}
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

        <div className={`dash-kpi ${liveTurns.length > 0 ? "is-live" : ""}`}>
          <div className="dash-kpi-head">
            <span className="stat-label">
              {isVi ? "Luồng trực tiếp" : t("dash.kpi.liveTurns")}
            </span>
            {liveTurns.length > 0 && <span className="mon-live-dot" aria-hidden="true" />}
          </div>
          <div className="dash-kpi-value">
            {runningCount} {t("dash.kpi.running")} · {queuedCount} {t("dash.kpi.queued")}
          </div>
          <div className="dash-kpi-sub">
            {`${t("dash.kpi.queueCap")}: ${snap?.gateway.maxConcurrentTurnsPerProfile ?? 1}/profile`}
            {liveTurns.length === 0
              ? isVi
                ? " · Đang rảnh"
                : " · Idle"
              : isVi
                ? " · Đang xử lý"
                : " · Processing"}
          </div>
        </div>

        <div className="dash-kpi">
          <div className="stat-label">{t("dash.kpi.resources")}</div>
          <div className="dash-kpi-body">
            <div className="dash-kpi-value">{snap ? `${totalRamMb.toFixed(0)} MB` : "—"}</div>
            <MiniKpiSparkline values={miniRamSeries} />
          </div>
          <div className="dash-kpi-sub">
            {snap
              ? `CPU ${totalCpuPct.toFixed(1)}% · ${snap.resources.defunctCount} zombie`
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

      {/* 3. Live Turns & Queue — Chỉ bung card khi thực sự có turn đang chạy/chờ */}
      {liveTurns.length > 0 && (
        <div className="card mon-live-card">
          <div className="between mon-live-head">
            <div className="row" style={{ gap: 8 }}>
              <span className="mon-live-dot" aria-hidden="true" />
              <Activity size={15} />
              <strong>
                {isVi ? "Luồng đang xử lý & Hàng đợi" : t("dash.live.title")}
              </strong>
              <span className="badge mon-badge-primary">{liveTurns.length}</span>
            </div>
            <button
              type="button"
              className="btn danger"
              disabled={busyKey === "cancel-all"}
              onClick={() => void handleCancelAll()}
            >
              <Square size={12} /> {t("dash.live.cancelAll")}
            </button>
          </div>

          <div className="turn-list">
            {liveTurns.map((turn) => {
              const activeIdx = Math.max(
                0,
                TURN_PHASES.indexOf(turn.state as (typeof TURN_PHASES)[number]),
              );
              const liveElapsed = Math.max(turn.elapsedMs, nowTick - turn.startedAtMs);
              return (
                <div key={turn.turnId} className="turn-item">
                  <div className="between" style={{ gap: 8, flexWrap: "wrap" }}>
                    <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
                      <span className="mono" style={{ fontWeight: 600, color: "var(--text-primary)" }}>
                        {turn.provider}/{turn.profileId}
                      </span>
                      <span className="badge neutral mono">{turn.modelSlug}</span>
                      <span className="badge neutral mono">{turn.clientType}</span>
                      {turn.queuePosition != null ? (
                        <span className="badge warning">
                          {t("dash.live.queuePos")} #{turn.queuePosition}
                        </span>
                      ) : (
                        <span className="badge mon-badge-primary">
                          {isVi
                            ? `Pha ${activeIdx + 1}/7 · ${t(phaseLabelKey(TURN_PHASES[activeIdx]))}`
                            : `Phase ${activeIdx + 1}/7 · ${t(phaseLabelKey(TURN_PHASES[activeIdx]))}`}
                        </span>
                      )}
                    </div>
                    <div className="row" style={{ gap: 8 }}>
                      <span className="mono" style={{ fontVariantNumeric: "tabular-nums" }}>
                        {formatDurationMs(liveElapsed)}
                      </span>
                      <button
                        type="button"
                        className="btn danger"
                        style={{ height: 26, padding: "0 10px", fontSize: 11.5 }}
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
        </div>
      )}

      {/* 4. Lưới biểu đồ trực quan */}
      <div className="monitor-charts-grid">
        <div className="chart-card">
          <div className="chart-card-header">
            <span className="chart-card-title">
              {isVi ? "Hoạt động & Độ trễ (24h)" : "Activity & Latency (24h)"}
            </span>
            <div className="chart-seg" role="tablist">
              <button
                type="button"
                role="tab"
                aria-selected={activityChartMode === "traffic"}
                className={`chart-seg-btn ${activityChartMode === "traffic" ? "active" : ""}`}
                onClick={() => setActivityChartMode("traffic")}
              >
                {isVi ? "Lưu lượng 24h" : "Traffic 24h"}
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={activityChartMode === "latency"}
                className={`chart-seg-btn ${activityChartMode === "latency" ? "active" : ""}`}
                onClick={() => setActivityChartMode("latency")}
              >
                {isVi ? "Độ trễ 20 lượt" : "Latency (20)"}
              </button>
            </div>
          </div>
          {activityChartMode === "traffic" ? (
            <HourlyActivityChart entries={diagHistory} isVi={isVi} />
          ) : (
            <RecentLatencyChart entries={perfHistory} isVi={isVi} />
          )}
        </div>

        <div className="monitor-charts-right">
          <div className="chart-card">
            <div className="chart-card-header">
              <span className="chart-card-title">
                {isVi ? "Tỉ lệ kết quả 24h" : "24h outcome ratio"}
              </span>
            </div>
            <OutcomeDonutChart
              okCount={snap?.todayStats.okCount ?? 0}
              errorCount={snap?.todayStats.errorCount ?? 0}
              blockedCount={snap?.todayStats.blockedCount ?? 0}
              successRatePct={snap?.todayStats.successRatePct ?? 0}
              isVi={isVi}
            />
          </div>

          <div className="chart-card" style={{ flex: 1 }}>
            <div className="chart-card-header">
              <span className="chart-card-title">
                {isVi ? "RAM & CPU trực tiếp" : "Live RAM & CPU"}
              </span>
              <div className="row" style={{ gap: 8 }}>
                <div className="chart-seg" role="tablist">
                  <button
                    type="button"
                    role="tab"
                    aria-selected={resourceChartMode === "ram"}
                    className={`chart-seg-btn ${resourceChartMode === "ram" ? "active" : ""}`}
                    onClick={() => setResourceChartMode("ram")}
                  >
                    RAM
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={resourceChartMode === "cpu"}
                    className={`chart-seg-btn ${resourceChartMode === "cpu" ? "active" : ""}`}
                    onClick={() => setResourceChartMode("cpu")}
                  >
                    CPU
                  </button>
                </div>
                <span className="chart-card-value">
                  {snap
                    ? resourceChartMode === "ram"
                      ? `${totalRamMb.toFixed(1)} MB`
                      : `${totalCpuPct.toFixed(1)}%`
                    : "—"}
                </span>
              </div>
            </div>
            <LiveResourceSparkline
              history={resHistory}
              rustMb={snap?.resources.rustRssMb ?? 0}
              webviewMb={webviewRssMb}
              chromeMb={snap?.resources.chromeRssMb ?? 0}
              mode={resourceChartMode}
            />
            <div className="res-meta-strip">
              <div className="res-meta-items">
                <span>
                  {isVi ? "Render" : "Rend"}:{" "}
                  {snap
                    ? `${snap.resources.renderers}/${snap.resources.heavyRenderers}/${snap.resources.extensionProcs}`
                    : "—"}
                </span>
                <span title={t("dash.res.webviewHint")}>
                  WV: {webviewTabs} tab ({webviewProcs})
                </span>
                <span>Zombie: {snap?.resources.defunctCount ?? 0}</span>
                <span>Cache: {formatBytes(snap?.resources.cacheBytes ?? 0)}</span>
              </div>
              <button
                type="button"
                className="btn"
                style={{ height: 24, padding: "0 8px", fontSize: 11 }}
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
                <Trash2 size={11} /> {t("dash.res.clearCache")}
              </button>
            </div>
          </div>
        </div>
      </div>

      {/* 5. Hàng cuối cân đối: Phân rã độ trễ & Trợ lý / Telegram */}
      <div className="mon-overview-bottom">
        <div className="card mon-bottom-card">
          <div className="between">
            <strong>{isVi ? "Phân rã độ trễ trung bình" : "Average latency breakdown"}</strong>
            <button
              type="button"
              className="btn eco-compact-btn"
              onClick={() =>
                onOpenMonitoringTab ? onOpenMonitoringTab("performance") : onNavigate("monitor")
              }
            >
              {isVi ? "Mở Hiệu năng" : "Open Performance"} <ArrowRight size={12} />
            </button>
          </div>
          <PhaseBreakdownBar entries={perfHistory} isVi={isVi} />
        </div>

        <div className="card mon-bottom-card">
          <div className="between">
            <div className="row" style={{ gap: 7 }}>
              <Bot size={15} />
              <strong>{isVi ? "Trợ lý & Telegram" : t("dash.res.assistant")}</strong>
            </div>
            <button
              type="button"
              className="btn eco-compact-btn"
              onClick={() =>
                onOpenSettings ? onOpenSettings("assistant") : onNavigate("agents")
              }
            >
              {isVi ? "Mở Trợ lý" : t("dash.res.openAssistant")} <ArrowRight size={12} />
            </button>
          </div>
          <div className="row" style={{ gap: 6, flexWrap: "wrap" }}>
            {snap ? (
              <>
                <span className={`badge ${snap.assistant.enabled ? "ready" : "neutral"}`}>
                  {isVi
                    ? `Trợ lý: ${snap.assistant.enabled ? "Bật" : "Tắt"}`
                    : snap.assistant.enabled
                      ? t("dash.res.on")
                      : t("dash.res.off")}
                </span>
                <span className={`badge ${snap.assistant.telegramRunning ? "ready" : "neutral"}`}>
                  {snap.assistant.telegramRunning
                    ? t("dash.res.tgRunning")
                    : t("dash.res.tgStopped")}
                </span>
                <span className="badge neutral mono">
                  {snap.assistant.threadsCount} {t("dash.res.threads")}
                </span>
              </>
            ) : (
              <span className="badge neutral">—</span>
            )}
          </div>
          <div className="dash-kpi-sub">
            {isVi
              ? "Theo dõi phiên trò chuyện, lịch Cron và đồng bộ Telegram Bridge."
              : "Monitor conversations, scheduled Cron jobs, and Telegram Bridge status."}
          </div>
        </div>
      </div>
    </div>
  );
}
