import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowRight,
  Bot,
  Eye,
  EyeOff,
  LogIn,
  RefreshCw,
  Square,
  Trash2,
  X,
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

export interface ProfileAlertSummary {
  signedOut: number;
  blocked: number;
  exhausted: number;
  total: number;
}

const PROFILE_ALERT_CODES = new Set([
  "profile_signed_out",
  "profile_blocked_captcha",
  "profile_quota_exhausted",
]);

export function summarizeProfileAlerts(alerts: DashboardAlert[]): ProfileAlertSummary {
  let signedOut = 0;
  let blocked = 0;
  let exhausted = 0;
  for (const al of alerts) {
    if (al.code === "profile_signed_out") signedOut += 1;
    else if (al.code === "profile_blocked_captcha") blocked += 1;
    else if (al.code === "profile_quota_exhausted") exhausted += 1;
  }
  return { signedOut, blocked, exhausted, total: signedOut + blocked + exhausted };
}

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

function shortModelSlug(modelSlug: string, provider: string): string {
  const prefix = `${provider}/`;
  return modelSlug.startsWith(prefix) ? modelSlug.slice(prefix.length) : modelSlug;
}

function formatRelativeTime(tsMs: number, isVi: boolean): string {
  if (!Number.isFinite(tsMs) || tsMs <= 0) return "—";
  const diffSec = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diffSec < 60) return isVi ? "Vừa xong" : "Just now";
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return isVi ? `${diffMin} phút trước` : `${diffMin}m ago`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return isVi ? `${diffHr} giờ trước` : `${diffHr}h ago`;
  const diffDay = Math.floor(diffHr / 24);
  return isVi ? `${diffDay} ngày trước` : `${diffDay}d ago`;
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
  onOpenDiagnostic,
  onProfileAlertsChange,
}: {
  notify: (msg: string) => void;
  gatewayStartupError?: string | null;
  embedded?: boolean;
  onStreamStateChange?: (st: DashboardStreamState) => void;
  onNavigate: (route: AppRoute) => void;
  onOpenSettings?: (section: "providers" | "profiles" | "models" | "assistant") => void;
  onOpenMonitoringTab?: (tab: "profiles" | "usage" | "performance" | "diagnostics") => void;
  onOpenDiagnostic?: (rpId: string) => void;
  onProfileAlertsChange?: (summary: ProfileAlertSummary) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [snap, setSnap] = useState<DashboardSnapshot | null>(null);
  const [streamState, setStreamState] = useState<DashboardStreamState>("connecting");
  const [isVisible, setIsVisible] = useState(() => document.visibilityState === "visible");
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [nowTick, setNowTick] = useState(() => Date.now());
  const [activityChartMode, setActivityChartMode] = useState<"live" | "traffic" | "latency">("live");
  const [liveFilter, setLiveFilter] = useState<"all" | "running" | "queued">("all");
  const [resourceChartMode, setResourceChartMode] = useState<"ram" | "cpu">("ram");
  const [diagHistory, setDiagHistory] = useState<DiagnosticEntry[]>([]);
  const [perfHistory, setPerfHistory] = useState<PerformanceEntry[]>([]);
  const [resHistory, setResHistory] = useState<ResourceHistoryPoint[]>([]);
  const lastActivityKeyRef = useRef<string>("");
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    onStreamStateChange?.(streamState);
  }, [streamState, onStreamStateChange]);

  useEffect(() => {
    if (!snap) return;
    onProfileAlertsChange?.(summarizeProfileAlerts(snap.alerts));
  }, [snap, onProfileAlertsChange]);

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
    // Gom các cảnh báo theo từng profile lên badge số ở tab Profiles; giữ lại cảnh báo hệ thống toàn cục trên Tổng quan.
    const base = (snap?.alerts ?? []).filter((a) => !PROFILE_ALERT_CODES.has(a.code));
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

  const liveTurns: DashboardLiveTurn[] = useMemo(() => snap?.liveTurns ?? [], [snap?.liveTurns]);
  const runningCount = liveTurns.filter((x) => x.state !== "queued").length;
  const queuedCount = liveTurns.filter((x) => x.state === "queued").length;

  const profileWindowModeMap = useMemo(() => {
    const map = new Map<string, boolean>();
    for (const p of snap?.profiles ?? []) {
      map.set(`${p.provider}/${p.id}`, p.windowMode === "headed");
    }
    return map;
  }, [snap?.profiles]);

  const filteredLiveTurns = useMemo(() => {
    if (liveFilter === "running") return liveTurns.filter((t) => t.state !== "queued");
    if (liveFilter === "queued") return liveTurns.filter((t) => t.state === "queued");
    return liveTurns;
  }, [liveTurns, liveFilter]);

  const handleToggleBrowser = async (provider: string, profileId: string) => {
    const profileKey = `${provider}/${profileId}`;
    const isHeaded = Boolean(profileWindowModeMap.get(profileKey));
    const nextMode = isHeaded ? "headless-new" : "headed";
    setBusyKey(`mode:${profileKey}`);
    try {
      const res = await hubApi.setWindowMode(provider, profileId, nextMode);
      notify(res.message);
      const nextSnap = await hubApi.getDashboardSnapshot().catch(() => null);
      if (nextSnap) setSnap(nextSnap);
    } catch (e) {
      notify(
        `${isHeaded ? (isVi ? "Lỗi ẩn trình duyệt" : "Failed to hide browser") : isVi ? "Lỗi mở trình duyệt" : "Failed to show browser"}: ${(e as Error).message}`,
      );
    } finally {
      setBusyKey(null);
    }
  };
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

        <button
          type="button"
          className={`dash-kpi dash-kpi-clickable ${liveTurns.length > 0 ? "is-live" : ""}`}
          onClick={() => setActivityChartMode("live")}
          title={
            isVi
              ? "Nhấn để mở tab Đang xử lý & Hàng đợi"
              : "Click to open Live Turns & Queue tab"
          }
        >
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
              : activityChartMode === "live"
                ? isVi
                  ? " · Đang xem trực tiếp"
                  : " · Viewing live"
                : isVi
                  ? " · Nhấn để xem"
                  : " · Click to view"}
          </div>
        </button>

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

      {/* 3. Lưới biểu đồ trực quan — gộp Luồng đang xử lý & Hàng đợi vào Tab 1 (Option A) */}
      <div className="monitor-charts-grid">
        <div className="chart-card">
          <div className="chart-card-header">
            <div className="mon-card-title-wrap">
              {activityChartMode === "live" && (
                <span
                  className={`mon-live-dot ${liveTurns.length === 0 ? "is-idle" : ""}`}
                  aria-hidden="true"
                />
              )}
              <span className="chart-card-title">
                {activityChartMode === "live"
                  ? isVi
                    ? "Luồng đang xử lý & Hàng đợi"
                    : t("dash.live.title")
                  : activityChartMode === "traffic"
                    ? isVi
                      ? "Hoạt động (24h)"
                      : "Activity (24h)"
                    : isVi
                      ? "Độ trễ 20 lượt gần nhất"
                      : "Recent latency (20)"}
              </span>
            </div>
            <div className="chart-seg" role="tablist">
              <button
                type="button"
                role="tab"
                aria-selected={activityChartMode === "live"}
                className={`chart-seg-btn ${activityChartMode === "live" ? "active" : ""}`}
                onClick={() => setActivityChartMode("live")}
              >
                <span>{isVi ? "Đang xử lý" : "Live"}</span>
                <span className={`mon-tab-count ${liveTurns.length === 0 ? "is-zero" : ""}`}>
                  {liveTurns.length}
                </span>
              </button>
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

          {activityChartMode === "live" ? (
            liveTurns.length > 0 ? (
              <>
                <div className="mon-live-subbar">
                  <div className="mon-filter-pills">
                    <button
                      type="button"
                      className={`mon-filter-pill ${liveFilter === "all" ? "active" : ""}`}
                      onClick={() => setLiveFilter("all")}
                    >
                      {isVi ? "Tất cả" : "All"} <span className="mono">{liveTurns.length}</span>
                    </button>
                    <button
                      type="button"
                      className={`mon-filter-pill ${liveFilter === "running" ? "active" : ""}`}
                      onClick={() => setLiveFilter("running")}
                    >
                      {isVi ? "Đang chạy" : "Running"} <span className="mono">{runningCount}</span>
                    </button>
                    <button
                      type="button"
                      className={`mon-filter-pill ${liveFilter === "queued" ? "active" : ""}`}
                      onClick={() => setLiveFilter("queued")}
                    >
                      {isVi ? "Hàng đợi" : "Queued"} <span className="mono">{queuedCount}</span>
                    </button>
                  </div>
                  <button
                    type="button"
                    className="btn danger mon-live-cancel-all"
                    disabled={busyKey === "cancel-all"}
                    onClick={() => void handleCancelAll()}
                  >
                    <Square size={11} /> {t("dash.live.cancelAll")}
                  </button>
                </div>

                <div className="mon-live-scroll">
                  <div className="mon-flat-table">
                    {filteredLiveTurns.length === 0 ? (
                      <div className="mon-idle-empty">
                        {isVi
                          ? "Không có luồng trong bộ lọc này."
                          : "No turns match this filter."}
                      </div>
                    ) : (
                      filteredLiveTurns.map((turn) => {
                        const profileKey = `${turn.provider}/${turn.profileId}`;
                        const isHeaded = Boolean(profileWindowModeMap.get(profileKey));
                        const isQueued = turn.queuePosition != null;
                        const activeIdx = Math.max(
                          0,
                          TURN_PHASES.indexOf(turn.state as (typeof TURN_PHASES)[number]),
                        );
                        const liveElapsed = Math.max(turn.elapsedMs, nowTick - turn.startedAtMs);
                        const phaseTooltip = isQueued
                          ? isVi
                            ? `Đang xếp hàng vị trí #${turn.queuePosition}`
                            : `Queued at position #${turn.queuePosition}`
                          : TURN_PHASES.map(
                              (p, idx) =>
                                `${idx + 1}. ${t(phaseLabelKey(p))}${idx === activeIdx ? " ←" : ""}`,
                            ).join(" · ");
                        const browserLabel = isHeaded
                          ? isVi
                            ? `Ẩn trình duyệt (${profileKey})`
                            : `Hide browser (${profileKey})`
                          : isVi
                            ? `Mở trình duyệt (${profileKey})`
                            : `Open browser (${profileKey})`;

                        return (
                          <div
                            key={turn.turnId}
                            className={`mon-flat-row ${isQueued ? "is-queued" : ""}`}
                          >
                            <div className="mon-flat-id-cell">
                              <span
                                className={isQueued ? "mon-status-dot warn" : "mon-live-dot"}
                                aria-hidden="true"
                              />
                              <div
                                className="mon-flat-profile-model mono"
                                title={`${profileKey} · ${turn.modelSlug}`}
                              >
                                <strong>{profileKey}</strong>{" "}
                                <span className="mon-flat-model-muted">
                                  / {shortModelSlug(turn.modelSlug, turn.provider)}
                                </span>
                              </div>
                              <span className="mon-tag-src">{turn.clientType}</span>
                            </div>

                            <div className="mon-mini-phase-cell" title={phaseTooltip}>
                              {isQueued ? (
                                <span className="badge warning mon-flat-q-badge">
                                  {t("dash.live.queuePos")} #{turn.queuePosition}
                                </span>
                              ) : (
                                <>
                                  <div className="mon-mini-bars" aria-hidden="true">
                                    {TURN_PHASES.map((phase, idx) => {
                                      const cls =
                                        idx < activeIdx
                                          ? "done"
                                          : idx === activeIdx
                                            ? "active"
                                            : "";
                                      return (
                                        <span key={phase} className={`mon-mini-bar ${cls}`} />
                                      );
                                    })}
                                  </div>
                                  <span className="mon-mini-phase-txt">
                                    {activeIdx + 1}/7 {t(phaseLabelKey(TURN_PHASES[activeIdx]))}
                                  </span>
                                </>
                              )}
                            </div>

                            <span className="mono mon-flat-elapsed">
                              {formatDurationMs(liveElapsed)}
                            </span>

                            <div className="mon-flat-actions">
                              <button
                                key={isHeaded ? "hide-browser" : "show-browser"}
                                type="button"
                                className={`mon-row-icon-btn ${isHeaded ? "is-active" : ""}`}
                                disabled={busyKey === `mode:${profileKey}`}
                                title={browserLabel}
                                aria-label={browserLabel}
                                onClick={() =>
                                  void handleToggleBrowser(turn.provider, turn.profileId)
                                }
                              >
                                {isHeaded ? <EyeOff size={13} /> : <Eye size={13} />}
                              </button>
                              <button
                                type="button"
                                className="mon-row-icon-btn is-danger"
                                disabled={busyKey === `cancel:${turn.turnId}`}
                                title={t("dash.live.cancel")}
                                aria-label={t("dash.live.cancel")}
                                onClick={() => void handleCancelTurn(turn.turnId)}
                              >
                                <X size={13} />
                              </button>
                            </div>
                          </div>
                        );
                      })
                    )}
                  </div>
                </div>
              </>
            ) : (
              <>
                <div className="mon-idle-banner">
                  <div className="mon-idle-text">
                    <span className="dash-status-dot" aria-hidden="true" />
                    <span>
                      {isVi
                        ? `Hệ thống đang rảnh · 0 luồng đang xử lý (giới hạn ${snap?.gateway.maxConcurrentTurnsPerProfile ?? 1}/profile)`
                        : `System is idle · 0 active turns (cap ${snap?.gateway.maxConcurrentTurnsPerProfile ?? 1}/profile)`}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="btn mon-live-cancel-all"
                    onClick={() => setActivityChartMode("traffic")}
                  >
                    {isVi ? "Xem lưu lượng 24h" : "View 24h traffic"}
                  </button>
                </div>

                {(snap?.recentEvents.length ?? 0) > 0 && (
                  <>
                    <div className="mon-recent-head">
                      <span>{isVi ? "Vừa hoàn tất gần đây" : "Recently completed"}</span>
                      <span className="mon-recent-hint">
                        {isVi ? "Nhấn để mở Chẩn đoán" : "Click to inspect"}
                      </span>
                    </div>
                    <div className="mon-flat-table">
                      {snap!.recentEvents.slice(0, 7).map((ev) => {
                        const isOk = ev.status === "ok";
                        return (
                          <button
                            key={ev.rpId}
                            type="button"
                            className="mon-recent-row"
                            title={`${ev.rpId} · ${ev.provider}/${ev.profileId} · ${ev.modelSlug}`}
                            onClick={() =>
                              onOpenDiagnostic
                                ? onOpenDiagnostic(ev.rpId)
                                : onOpenMonitoringTab?.("diagnostics")
                            }
                          >
                            <span
                              className={`mon-status-dot ${isOk ? "" : ev.status === "blocked" ? "warn" : "err"}`}
                              aria-hidden="true"
                            />
                            <span className="mono mon-recent-profile">
                              {ev.provider}/{ev.profileId}
                            </span>
                            <span className="mono mon-recent-model">
                              {shortModelSlug(ev.modelSlug, ev.provider)}
                            </span>
                            <span className="mono mon-recent-dur">
                              {formatDurationMs(ev.totalMs)}
                            </span>
                            <span className="mon-recent-time">
                              {formatRelativeTime(ev.timestampMs, isVi)}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </>
                )}
              </>
            )
          ) : activityChartMode === "traffic" ? (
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
