import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  ArrowRight,
  Copy,
  Database,
  ExternalLink,
  Eye,
  EyeOff,
  LogIn,
  Play,
  RefreshCw,
  Search,
  SlidersHorizontal,
  Square,
  Trash2,
  X,
} from "lucide-react";
import {
  PhaseBreakdownBar,
  RecentLatencyChart,
  RecentThroughputChart,
  UsageDistributionBars,
} from "../components/MonitorCharts";
import { PaginationBar } from "../components/PaginationBar";
import {
  DashboardProfileHealth,
  DiagnosticDetail,
  DiagnosticEntry,
  DiagnosticsRetentionSettings,
  hubApi,
  LimitItem,
  PerformanceEntry,
  PerformanceSession,
  PerformanceStatusResponse,
  UsageResponse,
} from "../lib/api";
import { useI18n } from "../lib/i18n";
import { ProfileAlertSummary, summarizeProfileAlerts } from "./DashboardPage";

type Tab = "profiles" | "usage" | "performance" | "diagnostics";
type ProfileFilter = "all" | "warn" | "active";

function formatDurationMs(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) return "—";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  const m = Math.floor(ms / 60_000);
  const s = Math.round((ms % 60_000) / 1000);
  return `${m}m ${String(s).padStart(2, "0")}s`;
}

function formatTimeShort(ms: number): string {
  try {
    return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  } catch {
    return "";
  }
}

function formatDiagTimestamp(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return "—";
  try {
    const d = new Date(ms);
    if (Number.isNaN(d.getTime())) return "—";
    const pad = (n: number) => String(n).padStart(2, "0");
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())} ${pad(d.getDate())}/${pad(d.getMonth() + 1)}`;
  } catch {
    return "—";
  }
}

function cleanDiagPreview(raw: string): string {
  const lines = raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(
      (line) =>
        line.length > 0 &&
        line !== "[[RESP]]" &&
        line !== "[[/RESP]]" &&
        !line.startsWith("````") &&
        !line.startsWith("```"),
    );
  return lines.join(" · ") || raw.trim() || "—";
}

function limitProviderLabel(p: string): string {
  switch (p) {
    case "gemini":
      return "Gemini";
    case "chatgpt":
      return "ChatGPT";
    case "claude":
      return "Claude";
    case "ai-studio":
      return "AI Studio";
    case "duck-ai":
      return "Duck.ai";
    case "m365-copilot":
      return "M365 Copilot";
    default:
      return p;
  }
}

function MonToggle({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className={`ui-switch ${checked ? "checked" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span className="ui-switch-thumb" />
    </button>
  );
}

interface UnifiedProfileRow {
  key: string;
  provider: string;
  id: string;
  status: string;
  activeTabs: number;
  windowMode: "headed" | "headless-new" | null;
  sessionRefreshDue: boolean;
  limit: LimitItem | null;
}

export function MonitoringPage({
  notify,
  embedded = false,
  activeTabOverride,
  onSwitchTab,
  onOpenSettings,
  onProfileAlertsChange,
  deepLink,
  onConsumeDeepLink,
}: {
  notify: (msg: string) => void;
  embedded?: boolean;
  activeTabOverride?: Tab;
  onSwitchTab?: (tab: Tab) => void;
  onOpenSettings?: (section: "providers" | "profiles" | "models" | "assistant") => void;
  onProfileAlertsChange?: (summary: ProfileAlertSummary) => void;
  deepLink?: { tab: Tab; diagId?: string } | null;
  onConsumeDeepLink?: () => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [tab, setTab] = useState<Tab>(activeTabOverride ?? "performance");
  const [healthProfiles, setHealthProfiles] = useState<DashboardProfileHealth[]>([]);
  const [limits, setLimits] = useState<LimitItem[]>([]);
  const [profileFilter, setProfileFilter] = useState<ProfileFilter>("all");
  const [profileProviderFilter, setProfileProviderFilter] = useState<string>("all");
  const [profileQuery, setProfileQuery] = useState("");
  const [usage, setUsage] = useState<UsageResponse | null>(null);
  const [usageCfgOpen, setUsageCfgOpen] = useState(false);
  const [perf, setPerf] = useState<PerformanceEntry[]>([]);
  const [perfQuery, setPerfQuery] = useState("");
  const [perfProfileFilter, setPerfProfileFilter] = useState("all");
  const [perfModelFilter, setPerfModelFilter] = useState("all");
  const [perfPage, setPerfPage] = useState(1);
  const [perfPageSize, setPerfPageSize] = useState(15);
  const [perfChartMode, setPerfChartMode] = useState<"tps" | "latency">("tps");
  const [perfStatus, setPerfStatus] = useState<PerformanceStatusResponse | null>(null);
  const [sessions, setSessions] = useState<PerformanceSession[]>([]);
  const [sessionName, setSessionName] = useState("");
  const [diag, setDiag] = useState<DiagnosticEntry[]>([]);
  const [diagFilter, setDiagFilter] = useState("all");
  const [diagCategory, setDiagCategory] = useState("all");
  const [diagQuery, setDiagQuery] = useState("");
  const [diagPage, setDiagPage] = useState(1);
  const [diagPageSize, setDiagPageSize] = useState(15);
  const [diagSettings, setDiagSettings] = useState<DiagnosticsRetentionSettings>({
    maxEntries: 500,
    retentionDays: 14,
  });
  const [diagRetOpen, setDiagRetOpen] = useState(false);
  const [selectedDiag, setSelectedDiag] = useState<DiagnosticDetail | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const busy = busyKey !== null;

  const usagePopoverRef = useRef<HTMLDivElement | null>(null);
  const diagPopoverRef = useRef<HTMLDivElement | null>(null);

  const load = async (statusFilter = diagFilter, categoryFilter = diagCategory) => {
    try {
      const [snapRes, lRes, uRes, pRes, psRes, sessRes, dRes, dsRes] = await Promise.all([
        hubApi.getDashboardSnapshot().catch(() => null),
        hubApi.listLimits(),
        hubApi.getUsage().catch(() => null),
        hubApi.getPerformance(),
        hubApi.getPerformanceStatus().catch(() => null),
        hubApi.listPerformanceSessions().catch(() => ({ data: [] })),
        hubApi.getDiagnostics(statusFilter, categoryFilter),
        hubApi.getDiagnosticsSettings().catch(() => null),
      ]);
      if (snapRes) {
        setHealthProfiles(snapRes.profiles);
        onProfileAlertsChange?.(summarizeProfileAlerts(snapRes.alerts));
      }
      setLimits(lRes.data);
      if (uRes) setUsage(uRes);
      setPerf(pRes.data);
      if (psRes) setPerfStatus(psRes);
      setSessions(sessRes.data);
      setDiag(dRes.data);
      if (dsRes) setDiagSettings(dsRes);
    } catch (e) {
      notify(`Lỗi tải monitoring: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    void load();
  }, [tab]);

  // Tự đồng bộ âm thầm khi cửa sổ lấy lại focus (throttle 3s).
  const lastFocusLoadRef = useRef<number>(0);
  useEffect(() => {
    const onFocus = () => {
      const now = Date.now();
      if (now - lastFocusLoadRef.current < 3000) return;
      lastFocusLoadRef.current = now;
      void load();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  });

  useEffect(() => {
    if (activeTabOverride) setTab(activeTabOverride);
  }, [activeTabOverride]);

  useEffect(() => {
    setUsageCfgOpen(false);
    setDiagRetOpen(false);
  }, [tab]);

  useEffect(() => {
    if (!usageCfgOpen && !diagRetOpen) return;
    const onMouseDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (usageCfgOpen && usagePopoverRef.current && !usagePopoverRef.current.contains(target)) {
        setUsageCfgOpen(false);
      }
      if (diagRetOpen && diagPopoverRef.current && !diagPopoverRef.current.contains(target)) {
        setDiagRetOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setUsageCfgOpen(false);
        setDiagRetOpen(false);
      }
    };
    window.addEventListener("mousedown", onMouseDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onMouseDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [usageCfgOpen, diagRetOpen]);

  useEffect(() => {
    if (!selectedDiag) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setSelectedDiag(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [selectedDiag]);

  const openDiagDetail = async (entryId: string) => {
    try {
      const detail = await hubApi.getDiagnosticDetail(entryId);
      setSelectedDiag(detail);
    } catch (e) {
      notify(`Lỗi xem chi tiết diagnostic: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    if (!deepLink) return;
    setTab(deepLink.tab);
    if (deepLink.diagId) {
      void openDiagDetail(deepLink.diagId);
    }
    onConsumeDeepLink?.();
  }, [deepLink, onConsumeDeepLink]);

  const refreshLimits = async (provider?: string, profileId?: string) => {
    const key =
      provider && profileId ? `${provider}::${profileId}` : provider ? `${provider}::*` : "__all__";
    setBusyKey(key);
    try {
      const [res, snapRes] = await Promise.all([
        hubApi.refreshLimits(provider, profileId, true),
        hubApi.getDashboardSnapshot().catch(() => null),
      ]);
      setLimits(res.data);
      if (snapRes) {
        setHealthProfiles(snapRes.profiles);
        onProfileAlertsChange?.(summarizeProfileAlerts(snapRes.alerts));
      }
      notify(
        provider && profileId
          ? `Đã kiểm tra hạn mức ${provider}/${profileId}.`
          : provider
            ? `Đã kiểm tra hạn mức tất cả profile ${provider}.`
            : "Đã kiểm tra hạn mức tất cả provider hỗ trợ.",
      );
    } catch (e) {
      notify(`Lỗi kiểm tra hạn mức: ${(e as Error).message}`);
    } finally {
      setBusyKey(null);
    }
  };

  const toggleProfileBrowser = async (row: UnifiedProfileRow) => {
    const isHeaded = row.windowMode === "headed";
    const nextMode = isHeaded ? "headless-new" : "headed";
    setBusyKey(`mode:${row.key}`);
    try {
      const res = await hubApi.setWindowMode(row.provider, row.id, nextMode);
      notify(res.message);
      const snapRes = await hubApi.getDashboardSnapshot().catch(() => null);
      if (snapRes) {
        setHealthProfiles(snapRes.profiles);
        onProfileAlertsChange?.(summarizeProfileAlerts(snapRes.alerts));
      }
    } catch (e) {
      notify(
        `${isHeaded ? "Lỗi ẩn trình duyệt" : "Lỗi mở trình duyệt"}: ${(e as Error).message}`,
      );
    } finally {
      setBusyKey(null);
    }
  };

  const lastProfileFocusRefreshRef = useRef<number>(0);
  useEffect(() => {
    if (tab !== "profiles") return;
    const onFocus = () => {
      const now = Date.now();
      if (now - lastProfileFocusRefreshRef.current < 400) return;
      lastProfileFocusRefreshRef.current = now;
      void Promise.all([
        hubApi.getDashboardSnapshot().catch(() => null),
        hubApi.listLimits().catch(() => null),
      ]).then(([snapRes, lRes]) => {
        if (snapRes) {
          setHealthProfiles(snapRes.profiles);
          onProfileAlertsChange?.(summarizeProfileAlerts(snapRes.alerts));
        }
        if (lRes) setLimits(lRes.data);
      });
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [tab, onProfileAlertsChange]);

  const handleLoginProfile = async (row: UnifiedProfileRow) => {
    setBusyKey(`login:${row.key}`);
    try {
      const res = await hubApi.loginProfile(row.provider, row.id);
      notify(res.message);
      const [snapRes, lRes] = await Promise.all([
        hubApi.getDashboardSnapshot().catch(() => null),
        hubApi.listLimits().catch(() => null),
      ]);
      if (snapRes) {
        setHealthProfiles(snapRes.profiles);
        onProfileAlertsChange?.(summarizeProfileAlerts(snapRes.alerts));
      }
      if (lRes) setLimits(lRes.data);
    } catch (e) {
      notify(
        `${isVi ? "Lỗi đăng nhập" : "Sign-in failed"}: ${(e as Error).message}`,
      );
    } finally {
      setBusyKey(null);
    }
  };

  // Gộp danh sách profile health + limits theo provider/id và ưu tiên tài khoản cần xử lý lên đầu bảng
  const rowPriorityRank = (row: UnifiedProfileRow): number => {
    if (row.status === "blocked" || row.limit?.status === "blocked") return 0;
    if (row.status === "signed_out" || row.status === "needs_sign_in") return 1;
    if (row.status === "exhausted" || row.limit?.status === "exhausted") return 2;
    if (row.status === "cooldown" || row.sessionRefreshDue) return 3;
    return 4;
  };

  const unifiedProfiles = useMemo<UnifiedProfileRow[]>(() => {
    const map = new Map<string, UnifiedProfileRow>();
    for (const p of healthProfiles) {
      const key = `${p.provider}/${p.id}`;
      map.set(key, {
        key,
        provider: p.provider,
        id: p.id,
        status: p.status,
        activeTabs: p.activeTabs,
        windowMode: p.windowMode ?? null,
        sessionRefreshDue: p.sessionRefreshDue,
        limit: null,
      });
    }
    for (const l of limits) {
      const key = `${l.provider}/${l.profileId}`;
      const existing = map.get(key);
      if (existing) {
        existing.limit = l;
      } else {
        map.set(key, {
          key,
          provider: l.provider,
          id: l.profileId,
          status: l.status === "ok" ? "ready" : l.status,
          activeTabs: 0,
          windowMode: null,
          sessionRefreshDue: false,
          limit: l,
        });
      }
    }
    return Array.from(map.values()).sort((a, b) => {
      const ra = rowPriorityRank(a);
      const rb = rowPriorityRank(b);
      if (ra !== rb) return ra - rb;
      return a.key.localeCompare(b.key);
    });
  }, [healthProfiles, limits]);

  const isRowWarn = (row: UnifiedProfileRow) => {
    const ls = row.limit?.status ?? "";
    return (
      row.sessionRefreshDue ||
      row.status === "cooldown" ||
      row.status === "blocked" ||
      row.status === "signed_out" ||
      row.status === "error" ||
      ls === "exhausted" ||
      ls === "blocked" ||
      ls === "error"
    );
  };

  const isRowActive = (row: UnifiedProfileRow) =>
    row.activeTabs > 0 || row.windowMode === "headed";

  const profileStats = useMemo(() => {
    const total = unifiedProfiles.length;
    const ready = unifiedProfiles.filter((r) => r.status === "ready").length;
    const warn = unifiedProfiles.filter(isRowWarn).length;
    const active = unifiedProfiles.filter(isRowActive).length;
    const openTabs = unifiedProfiles.reduce((s, r) => s + r.activeTabs, 0);
    const headed = unifiedProfiles.filter((r) => r.windowMode === "headed").length;
    const providers = new Set(unifiedProfiles.map((r) => r.provider)).size;
    return { total, ready, warn, active, openTabs, headed, providers };
  }, [unifiedProfiles]);

  const profileProviders = useMemo(() => {
    const counts = new Map<string, number>();
    for (const row of unifiedProfiles) {
      counts.set(row.provider, (counts.get(row.provider) ?? 0) + 1);
    }
    return Array.from(counts.entries())
      .map(([provider, count]) => ({ provider, count }))
      .sort((a, b) => limitProviderLabel(a.provider).localeCompare(limitProviderLabel(b.provider)));
  }, [unifiedProfiles]);

  const filteredProfiles = useMemo(() => {
    const q = profileQuery.trim().toLowerCase();
    return unifiedProfiles.filter((row) => {
      if (profileProviderFilter !== "all" && row.provider !== profileProviderFilter) return false;
      if (profileFilter === "warn" && !isRowWarn(row)) return false;
      if (profileFilter === "active" && !isRowActive(row)) return false;
      if (!q) return true;
      return (
        row.key.toLowerCase().includes(q) ||
        limitProviderLabel(row.provider).toLowerCase().includes(q)
      );
    });
  }, [unifiedProfiles, profileProviderFilter, profileFilter, profileQuery]);

  // Performance derived state
  const avg = (fn: (x: PerformanceEntry) => number) => {
    if (perf.length === 0) return 0;
    return Math.round(perf.reduce((acc, item) => acc + fn(item), 0) / perf.length);
  };

  const perfProfiles = useMemo(
    () => Array.from(new Set(perf.map((p) => `${p.provider}/${p.profileId}`))).sort(),
    [perf],
  );
  const perfModels = useMemo(
    () => Array.from(new Set(perf.map((p) => p.modelSlug))).sort(),
    [perf],
  );

  const filteredPerf = useMemo(() => {
    const q = perfQuery.trim().toLowerCase();
    return perf.filter((item) => {
      if (perfProfileFilter !== "all" && `${item.provider}/${item.profileId}` !== perfProfileFilter) {
        return false;
      }
      if (perfModelFilter !== "all" && item.modelSlug !== perfModelFilter) return false;
      if (q && !item.traceId.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [perf, perfQuery, perfProfileFilter, perfModelFilter]);

  const pagedPerf = useMemo(() => {
    const start = (perfPage - 1) * perfPageSize;
    return filteredPerf.slice(start, start + perfPageSize);
  }, [filteredPerf, perfPage, perfPageSize]);

  // Diagnostics derived state
  const sortedFilteredDiag = useMemo(() => {
    const q = diagQuery.trim().toLowerCase();
    const sorted = [...diag].sort((a, b) => (b.timestampMs ?? 0) - (a.timestampMs ?? 0));
    if (!q) return sorted;
    return sorted.filter((d) =>
      `${d.id} ${d.status} ${d.category ?? ""} ${d.errorCode ?? ""} ${d.rawResponsePreview}`
        .toLowerCase()
        .includes(q),
    );
  }, [diag, diagQuery]);

  const pagedDiag = useMemo(() => {
    const start = (diagPage - 1) * diagPageSize;
    return sortedFilteredDiag.slice(start, start + diagPageSize);
  }, [sortedFilteredDiag, diagPage, diagPageSize]);

  const avgAcquire = avg((x) => x.acquireMs);
  const avgCdp = avg((x) => x.cdpConnectMs);
  const avgModel = avg((x) => x.modelSelectMs);
  const avgSubmit = avg((x) => x.timeToSubmitMs);
  const avgTotal = avg((x) => x.totalTurnMs);
  const entryGenMs = (item: PerformanceEntry) =>
    typeof item.generationMs === "number" && item.generationMs > 0
      ? item.generationMs
      : Math.max(0, item.totalTurnMs - item.timeToSubmitMs);
  const entryTps = (item: PerformanceEntry): number | null => {
    if (
      typeof item.outputTokensPerSec === "number" &&
      Number.isFinite(item.outputTokensPerSec) &&
      item.outputTokensPerSec > 0
    ) {
      return item.outputTokensPerSec;
    }
    const genMs = entryGenMs(item);
    if (typeof item.outputTokens === "number" && item.outputTokens > 0 && genMs > 0) {
      return Math.round((item.outputTokens / (genMs / 1000)) * 10) / 10;
    }
    return null;
  };
  const avgOutputTps = useMemo(() => {
    let sumOut = 0;
    let sumGenMs = 0;
    for (const item of perf) {
      const genMs = entryGenMs(item);
      if (typeof item.outputTokens === "number" && item.outputTokens > 0 && genMs > 0) {
        sumOut += item.outputTokens;
        sumGenMs += genMs;
      }
    }
    if (sumOut === 0 || sumGenMs === 0) return null;
    return Math.round((sumOut / (sumGenMs / 1000)) * 10) / 10;
  }, [perf]);

  return (
    <div className={embedded ? "monitor-embedded-body" : "page-container"}>
      {!embedded && (
        <div className="between">
          <div>
            <h1 className="page-title">{t("monitoring.title")}</h1>
            <p className="page-desc">{t("monitoring.desc")}</p>
          </div>
          <div className="row">
            <div className="asst-settings-tabs">
              {(["profiles", "usage", "performance", "diagnostics"] as Tab[]).map((k) => (
                <button
                  key={k}
                  type="button"
                  className={`asst-settings-tab ${tab === k ? "active" : ""}`}
                  onClick={() => setTab(k)}
                >
                  {k === "profiles"
                    ? "Profiles"
                    : k === "usage"
                      ? isVi
                        ? "Mức sử dụng"
                        : "Usage"
                      : k === "performance"
                        ? isVi
                          ? "Hiệu năng"
                          : "Performance"
                        : isVi
                          ? "Chẩn đoán"
                          : "Diagnostics"}
                </button>
              ))}
            </div>
            <button type="button" className="btn" onClick={() => void load()}>
              <RefreshCw size={14} /> {t("common.refresh")}
            </button>
          </div>
        </div>
      )}

      {/* TAB: PROFILES (Bảng 5 cột gọn, gộp Quota) */}
      {tab === "profiles" && (
        <div className="mon-tab-stack">
          <div className="mon-summary-grid-3">
            <div className="dash-kpi">
              <div className="stat-label">{isVi ? "Sẵn sàng" : "Ready"}</div>
              <div className="dash-kpi-value mon-kpi-lg">
                {profileStats.ready} / {profileStats.total}
              </div>
              <div className="dash-kpi-sub">
                {isVi
                  ? `${profileStats.providers} nhà cung cấp đang trực tuyến`
                  : `${profileStats.providers} providers configured`}
              </div>
            </div>
            <div className="dash-kpi">
              <div className="stat-label">{isVi ? "Đang hoạt động" : "Active"}</div>
              <div className="dash-kpi-value mon-kpi-lg">
                {profileStats.openTabs} tab
              </div>
              <div className="dash-kpi-sub">
                {profileStats.headed > 0
                  ? isVi
                    ? `${profileStats.headed} cửa sổ đang hiển thị`
                    : `${profileStats.headed} visible browser window(s)`
                  : isVi
                    ? "Tất cả chạy nền"
                    : "All running in background"}
              </div>
            </div>
            <div className="dash-kpi">
              <div className="stat-label">{isVi ? "Cần chú ý" : "Needs attention"}</div>
              <div
                className="dash-kpi-value mon-kpi-lg"
                style={{ color: profileStats.warn > 0 ? "var(--warning)" : "var(--text-primary)" }}
              >
                {profileStats.warn}
              </div>
              <div className="dash-kpi-sub">
                {profileStats.warn > 0
                  ? isVi
                    ? "Gồm nhắc 48h, cooldown hoặc chạm quota"
                    : "Includes 48h reminder, cooldown or quota alerts"
                  : isVi
                    ? "Không có cảnh báo nào"
                    : "All profiles look healthy"}
              </div>
            </div>
          </div>

          <div className="asst-table-surface">
            <div className="mon-table-toolbar">
              <div className="mon-toolbar-left">
                <div className="models-provider-pills">
                  <button
                    type="button"
                    className={`models-pill-btn ${profileFilter === "all" ? "active" : ""}`}
                    onClick={() => setProfileFilter("all")}
                  >
                    <span>{isVi ? "Tất cả" : "All"}</span>
                    <span className="models-pill-count">{profileStats.total}</span>
                  </button>
                  <button
                    type="button"
                    className={`models-pill-btn ${profileFilter === "warn" ? "active" : ""}`}
                    onClick={() => setProfileFilter("warn")}
                  >
                    <span>{isVi ? "Cần chú ý" : "Attention"}</span>
                    <span className="models-pill-count">{profileStats.warn}</span>
                  </button>
                  <button
                    type="button"
                    className={`models-pill-btn ${profileFilter === "active" ? "active" : ""}`}
                    onClick={() => setProfileFilter("active")}
                  >
                    <span>{isVi ? "Đang hoạt động" : "Active"}</span>
                    <span className="models-pill-count">{profileStats.active}</span>
                  </button>
                </div>
                <select
                  className="select mon-filter-select"
                  aria-label={isVi ? "Lọc theo nhà cung cấp" : "Filter by provider"}
                  value={profileProviderFilter}
                  onChange={(e) => setProfileProviderFilter(e.target.value)}
                >
                  <option value="all">{isVi ? "Mọi nhà cung cấp" : "All providers"}</option>
                  {profileProviders.map((item) => (
                    <option key={item.provider} value={item.provider}>
                      {limitProviderLabel(item.provider)} ({item.count})
                    </option>
                  ))}
                </select>
                <div className="mon-search-wrap">
                  <Search size={13} className="mon-search-icon" />
                  <input
                    className="input mon-search-input"
                    placeholder={isVi ? "Lọc tài khoản..." : "Filter account..."}
                    value={profileQuery}
                    onChange={(e) => setProfileQuery(e.target.value)}
                  />
                </div>
              </div>

              <div className="eco-toolbar-actions">
                <button
                  type="button"
                  className="btn eco-compact-btn"
                  disabled={busy}
                  onClick={() =>
                    void refreshLimits(
                      profileProviderFilter !== "all" ? profileProviderFilter : undefined,
                    )
                  }
                >
                  <RefreshCw size={12} />
                  <span>
                    {busyKey === "__all__" ||
                    (profileProviderFilter !== "all" &&
                      busyKey === `${profileProviderFilter}::*`)
                      ? isVi
                        ? "Đang quét..."
                        : "Checking..."
                      : profileProviderFilter !== "all"
                        ? isVi
                          ? `Quét ${limitProviderLabel(profileProviderFilter)}`
                          : `Check ${limitProviderLabel(profileProviderFilter)}`
                        : isVi
                          ? "Quét tất cả"
                          : "Check all"}
                  </span>
                </button>
                {onOpenSettings && (
                  <button
                    type="button"
                    className="btn primary eco-compact-btn"
                    onClick={() => onOpenSettings("providers")}
                  >
                    <span>{isVi ? "Nhà cung cấp AI" : "AI Providers"}</span>
                    <ArrowRight size={12} />
                  </button>
                )}
              </div>
            </div>

            <div className="table-wrap">
              <table className="table asst-table">
                <thead>
                  <tr>
                    <th>{isVi ? "Tài khoản" : "Account"}</th>
                    <th style={{ width: 132 }}>{isVi ? "Trạng thái" : "Status"}</th>
                    <th style={{ minWidth: 220 }}>{isVi ? "Hạn mức (Quota)" : "Quota"}</th>
                    <th style={{ width: 160 }}>{isVi ? "Phiên & Tab" : "Session & Tabs"}</th>
                    <th style={{ width: 152, textAlign: "right" }}>
                      {isVi ? "Thao tác" : "Actions"}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {filteredProfiles.length === 0 ? (
                    <tr>
                      <td colSpan={5} className="table-empty-cell">
                        {isVi ? "Không có tài khoản khớp bộ lọc." : "No matching profiles found."}
                      </td>
                    </tr>
                  ) : (
                    filteredProfiles.map((row) => {
                      const isRefreshing =
                        busyKey === `${row.provider}::${row.id}` ||
                        busyKey === `${row.provider}::*` ||
                        busyKey === "__all__";
                      const isHeaded = row.windowMode === "headed";
                      const isSignedOut =
                        row.status === "signed_out" || row.status === "needs_sign_in";
                      const isBlocked =
                        row.status === "blocked" || row.limit?.status === "blocked";
                      const isExhausted =
                        row.status === "exhausted" || row.limit?.status === "exhausted";
                      const statusBad =
                        isBlocked || isSignedOut || row.status === "error" || isExhausted;
                      const statusWarn = !statusBad && (row.sessionRefreshDue || row.status === "cooldown");
                      const dotCls = statusBad ? "err" : statusWarn ? "warn" : "ok";
                      const badgeCls = statusBad
                        ? isExhausted && !isBlocked && !isSignedOut
                          ? "warning"
                          : "error"
                        : statusWarn
                          ? "warning"
                          : row.status === "ready"
                            ? "ready"
                            : "neutral";
                      const statusLabel = isSignedOut
                        ? isVi
                          ? "Cần đăng nhập"
                          : "Sign in"
                        : isBlocked
                          ? isVi
                            ? "CAPTCHA"
                            : "Blocked"
                          : isExhausted
                            ? isVi
                              ? "Hết quota"
                              : "Exhausted"
                            : row.status === "cooldown"
                              ? "Cooldown"
                              : row.status === "ready" && row.sessionRefreshDue
                                ? isVi
                                  ? "Nhắc 48h"
                                  : "48h due"
                                : row.status === "ready"
                                  ? isVi
                                    ? "Sẵn sàng"
                                    : "Ready"
                                  : row.status;
                      const rowHighlightCls =
                        isBlocked || isSignedOut
                          ? "mon-prof-row-danger"
                          : isExhausted
                            ? "mon-prof-row-warn"
                            : "";

                      const lim = row.limit;
                      const primaryBucket = lim?.buckets?.[0] ?? null;
                      const bucketTooltip = lim?.buckets
                        ?.map((b) => `${b.label}: ${b.remainingText ?? (b.percentUsed != null ? `${Math.max(0, 100 - b.percentUsed)}%` : "—")}`)
                        .join(" | ");

                      return (
                        <tr key={row.key} className={rowHighlightCls}>
                          <td>
                            <div className="mon-profile-cell">
                              <span className={`mon-status-dot ${dotCls}`} aria-hidden="true" />
                              <span className="mon-provider-name">
                                {limitProviderLabel(row.provider)}
                              </span>
                              <span className="mono mon-account-id">{row.id}</span>
                            </div>
                          </td>
                          <td>
                            <span className={`badge ${badgeCls}`}>{statusLabel}</span>
                          </td>
                          <td title={bucketTooltip || lim?.lastError || lim?.summary || undefined}>
                            {primaryBucket ? (
                              <div className="mon-quota-cell">
                                <div className="mon-quota-head">
                                  <span className="mon-quota-label">
                                    {primaryBucket.remainingText ||
                                      (primaryBucket.percentUsed != null
                                        ? isVi
                                          ? `Còn ${Math.max(0, 100 - primaryBucket.percentUsed)}%`
                                          : `${Math.max(0, 100 - primaryBucket.percentUsed)}% left`
                                        : primaryBucket.label)}
                                  </span>
                                  {lim && lim.checkedAtMs > 0 && (
                                    <span className="mono mon-quota-time">
                                      {formatTimeShort(lim.checkedAtMs)}
                                    </span>
                                  )}
                                </div>
                                {primaryBucket.percentUsed != null && (
                                  <div className="mon-quota-track">
                                    <div
                                      className={`mon-quota-fill ${
                                        primaryBucket.percentUsed >= 95
                                          ? "is-err"
                                          : primaryBucket.percentUsed >= 75
                                            ? "is-warn"
                                            : "is-ok"
                                      }`}
                                      style={{
                                        width: `${Math.max(2, Math.min(100, primaryBucket.percentUsed))}%`,
                                      }}
                                    />
                                  </div>
                                )}
                                {primaryBucket.resetText && (
                                  <div className="mon-quota-sub">{primaryBucket.resetText}</div>
                                )}
                              </div>
                            ) : lim?.lastError ? (
                              <span className="mon-quota-err">{lim.lastError}</span>
                            ) : (
                              <span className="mon-quota-muted">
                                {lim?.support === "unsupported"
                                  ? isVi
                                    ? "Không áp dụng"
                                    : "Not supported"
                                  : lim?.summary && lim.status !== "unchecked"
                                    ? lim.summary
                                    : isVi
                                      ? "Chưa quét"
                                      : "Unchecked"}
                              </span>
                            )}
                          </td>
                          <td>
                            {row.activeTabs > 0 || isHeaded ? (
                              <div className="row" style={{ gap: 6, flexWrap: "nowrap" }}>
                                {row.activeTabs > 0 && (
                                  <span className="badge neutral mono">{row.activeTabs} tab</span>
                                )}
                                {isHeaded && (
                                  <span className="badge mon-badge-primary">
                                    {isVi ? "Đang hiện" : "Visible"}
                                  </span>
                                )}
                              </div>
                            ) : (
                              <span className="mon-quota-muted">—</span>
                            )}
                          </td>
                          <td style={{ textAlign: "right" }}>
                            <div className="row" style={{ gap: 6, justifyContent: "flex-end" }}>
                              {isSignedOut ? (
                                <button
                                  key="signin"
                                  type="button"
                                  className="btn mon-prof-act-warn"
                                  disabled={busy}
                                  onClick={() => void handleLoginProfile(row)}
                                >
                                  <LogIn size={12} />
                                  <span>Sign in</span>
                                </button>
                              ) : isBlocked ? (
                                <button
                                  key="unblock"
                                  type="button"
                                  className="btn mon-prof-act-danger"
                                  disabled={busy}
                                  onClick={() => void toggleProfileBrowser(row)}
                                >
                                  <Eye size={12} />
                                  <span>{isVi ? "Mở xử lý" : "Show"}</span>
                                </button>
                              ) : (
                                <button
                                  key={isHeaded ? "hide-browser" : "show-browser"}
                                  type="button"
                                  className={`dash-icon-btn ${isHeaded ? "active" : ""}`}
                                  title={
                                    isHeaded
                                      ? t("dash.action.hideBrowser")
                                      : t("dash.action.showBrowser")
                                  }
                                  aria-label={
                                    isHeaded
                                      ? t("dash.action.hideBrowser")
                                      : t("dash.action.showBrowser")
                                  }
                                  disabled={busy}
                                  onClick={() => void toggleProfileBrowser(row)}
                                >
                                  {isHeaded ? <EyeOff size={13} /> : <Eye size={13} />}
                                </button>
                              )}
                              <button
                                type="button"
                                className="dash-icon-btn"
                                title={
                                  isVi
                                    ? "Làm mới trạng thái & hạn mức"
                                    : "Refresh status & quota"
                                }
                                aria-label={isVi ? `Làm mới ${row.key}` : `Refresh ${row.key}`}
                                disabled={busy}
                                onClick={() => void refreshLimits(row.provider, row.id)}
                              >
                                <RefreshCw size={12} className={isRefreshing ? "mon-spin" : ""} />
                              </button>
                            </div>
                          </td>
                        </tr>
                      );
                    })
                  )}
                </tbody>
              </table>
            </div>
          </div>

          <p className="mon-footnote">
            {isVi
              ? "* Tự cache hạn mức tối thiểu 15 phút (backoff 30 phút nếu gặp cảnh báo unusual traffic)."
              : "* Quota snapshots are cached for at least 15 minutes (30-minute backoff on unusual traffic warnings)."}
          </p>
        </div>
      )}

      {/* TAB: USAGE (Mức sử dụng — gom cài đặt footer vào popover) */}
      {tab === "usage" && (
        <div className="mon-tab-stack">
          {usage && (
            <>
              <div className="mon-usage-topbar">
                <span className="mon-footnote">
                  {isVi
                    ? "Thống kê tích lũy theo loại yêu cầu (Chat / Ảnh / TTS) và tỉ trọng token."
                    : "Cumulative usage breakdown across Chat, Image, and TTS requests."}
                </span>
                <div className="mon-popover-anchor" ref={usagePopoverRef}>
                  <button
                    type="button"
                    className="btn eco-compact-btn"
                    aria-expanded={usageCfgOpen}
                    onClick={() => setUsageCfgOpen((v) => !v)}
                  >
                    <SlidersHorizontal size={13} />
                    <span>{isVi ? "Cài đặt hiển thị" : "Display settings"}</span>
                  </button>
                  <button
                    type="button"
                    className="btn danger eco-compact-btn"
                    onClick={async () => {
                      await hubApi.clearUsage();
                      notify(isVi ? "Đã xóa thống kê Usage." : "Usage statistics cleared.");
                      await load();
                    }}
                  >
                    <Trash2 size={13} />
                    <span>{isVi ? "Xóa thống kê" : "Clear usage"}</span>
                  </button>

                  {usageCfgOpen && (
                    <div className="mon-popover" role="dialog" aria-label="Usage footer settings">
                      <div className="mon-popover-title">
                        {isVi ? "Hiển thị footer Usage" : "Usage footer display"}
                      </div>
                      <div className="mon-popover-row">
                        <div>
                          <div className="mon-popover-label">
                            {isVi ? "Hiện footer usage" : "Show usage footer"}
                          </div>
                          <div className="mon-popover-desc">
                            {isVi ? "Tóm tắt dưới câu trả lời" : "Summary below responses"}
                          </div>
                        </div>
                        <MonToggle
                          checked={usage.settings.showUsageFooter}
                          label={isVi ? "Hiện footer usage" : "Show usage footer"}
                          onChange={async (checked) => {
                            const next = { ...usage.settings, showUsageFooter: checked };
                            await hubApi.saveUsageSettings(next);
                            setUsage({ ...usage, settings: next });
                            window.dispatchEvent(
                              new CustomEvent("codex-hub:usage-settings-changed", { detail: next }),
                            );
                          }}
                        />
                      </div>
                      <div className="mon-popover-row">
                        <div>
                          <div className="mon-popover-label">
                            {isVi ? "Hiện provider" : "Show provider"}
                          </div>
                          <div className="mon-popover-desc">
                            {isVi ? "Tên nền tảng AI" : "AI platform name"}
                          </div>
                        </div>
                        <MonToggle
                          checked={usage.settings.showProvider}
                          label={isVi ? "Hiện provider" : "Show provider"}
                          onChange={async (checked) => {
                            const next = { ...usage.settings, showProvider: checked };
                            await hubApi.saveUsageSettings(next);
                            setUsage({ ...usage, settings: next });
                            window.dispatchEvent(
                              new CustomEvent("codex-hub:usage-settings-changed", { detail: next }),
                            );
                          }}
                        />
                      </div>
                      <div className="mon-popover-row">
                        <div>
                          <div className="mon-popover-label">
                            {isVi ? "Hiện số token" : "Show tokens"}
                          </div>
                          <div className="mon-popover-desc">
                            {isVi ? "Ước tính input / output" : "Estimated input / output"}
                          </div>
                        </div>
                        <MonToggle
                          checked={usage.settings.showTokens}
                          label={isVi ? "Hiện số token" : "Show tokens"}
                          onChange={async (checked) => {
                            const next = { ...usage.settings, showTokens: checked };
                            await hubApi.saveUsageSettings(next);
                            setUsage({ ...usage, settings: next });
                            window.dispatchEvent(
                              new CustomEvent("codex-hub:usage-settings-changed", { detail: next }),
                            );
                          }}
                        />
                      </div>
                    </div>
                  )}
                </div>
              </div>

              <div className="mon-summary-grid-3">
                <div className="dash-kpi">
                  <div className="stat-label">{isVi ? "Yêu cầu Chat" : "Chat Requests"}</div>
                  <div className="dash-kpi-value mon-kpi-lg">
                    {usage.chat.requests.toLocaleString()}
                  </div>
                  <div className="dash-kpi-sub mono">
                    {usage.chat.totalTokens.toLocaleString()} tokens (
                    {usage.chat.inputTokens.toLocaleString()} in /{" "}
                    {usage.chat.outputTokens.toLocaleString()} out)
                  </div>
                </div>
                <div className="dash-kpi">
                  <div className="stat-label">{isVi ? "Yêu cầu Tạo ảnh" : "Image Requests"}</div>
                  <div className="dash-kpi-value mon-kpi-lg">
                    {usage.image.requests.toLocaleString()}
                  </div>
                  <div className="dash-kpi-sub">
                    {usage.image.itemsOrChars.toLocaleString()} {isVi ? "ảnh" : "images"}
                  </div>
                </div>
                <div className="dash-kpi">
                  <div className="stat-label">{isVi ? "Yêu cầu Giọng nói (TTS)" : "TTS Requests"}</div>
                  <div className="dash-kpi-value mon-kpi-lg">
                    {usage.tts.requests.toLocaleString()}
                  </div>
                  <div className="dash-kpi-sub">
                    {usage.tts.itemsOrChars.toLocaleString()} {isVi ? "ký tự" : "chars"}
                  </div>
                </div>
              </div>

              <UsageDistributionBars usage={usage} isVi={isVi} />
            </>
          )}

          <div className="card mon-link-strip">
            <span className="mon-footnote">
              {isVi ? (
                <>
                  <strong>Hạn mức chi tiết từng tài khoản</strong> (quota, thời gian reset, trạng
                  thái phiên) đã được gộp gọn sang tab <strong>Profiles</strong>.
                </>
              ) : (
                <>
                  <strong>Per-account quota details</strong> (remaining limits, reset times, session
                  health) now live in the <strong>Profiles</strong> tab.
                </>
              )}
            </span>
            <button
              type="button"
              className="btn eco-compact-btn"
              onClick={() => (onSwitchTab ? onSwitchTab("profiles") : setTab("profiles"))}
            >
              <span>{isVi ? "Mở Profiles" : "Open Profiles"}</span>
              <ArrowRight size={12} />
            </button>
          </div>
        </div>
      )}

      {/* TAB: PERFORMANCE (Gộp 5 KPI + Phân rã độ trễ, lọc Trace/Profile/Model) */}
      {tab === "performance" && (
        <div className="mon-tab-stack">
          <div className="card mon-latency-summary">
            <div className="between" style={{ gap: 8, flexWrap: "wrap" }}>
              <strong>
                {isVi ? "Phân rã độ trễ & tốc độ sinh trung bình" : "Average latency & output speed"}
              </strong>
              <span className="mono mon-footnote">
                {perf.length} {isVi ? "lượt" : "turns"} · {isVi ? "TB tổng" : "avg total"}{" "}
                {formatDurationMs(avgTotal)}
                {avgOutputTps != null
                  ? ` · ${isVi ? "TB tốc độ" : "avg speed"} ${avgOutputTps.toFixed(1)} tok/s`
                  : ""}
              </span>
            </div>
            <PhaseBreakdownBar entries={perf} isVi={isVi} />
            <div className="mon-kpi-strip-6">
              <div className="mon-kpi-accent" style={{ borderLeftColor: "var(--text-primary)" }}>
                <div className="stat-label">{isVi ? "TB Acquire" : "Avg Acquire"}</div>
                <div className="mon-kpi-num">{formatDurationMs(avgAcquire)}</div>
              </div>
              <div className="mon-kpi-accent" style={{ borderLeftColor: "var(--info)" }}>
                <div className="stat-label">{isVi ? "TB Kết nối CDP" : "Avg CDP"}</div>
                <div className="mon-kpi-num">{formatDurationMs(avgCdp)}</div>
              </div>
              <div className="mon-kpi-accent" style={{ borderLeftColor: "var(--primary)" }}>
                <div className="stat-label">{isVi ? "TB Chọn Model" : "Avg Model"}</div>
                <div className="mon-kpi-num">{formatDurationMs(avgModel)}</div>
              </div>
              <div className="mon-kpi-accent" style={{ borderLeftColor: "var(--warning)" }}>
                <div className="stat-label">{isVi ? "TB Gửi Prompt" : "Avg Submit"}</div>
                <div className="mon-kpi-num">{formatDurationMs(avgSubmit)}</div>
              </div>
              <div className="mon-kpi-accent" style={{ borderLeftColor: "var(--success)" }}>
                <div className="stat-label">{isVi ? "TB Tổng lượt" : "Avg Total"}</div>
                <div className="mon-kpi-num">{formatDurationMs(avgTotal)}</div>
              </div>
              <div className="mon-kpi-accent mon-kpi-accent-primary">
                <div className="stat-label">{isVi ? "TB Tốc độ Out" : "Avg Output Speed"}</div>
                <div className="mon-kpi-num mon-kpi-num-primary">
                  {avgOutputTps != null ? `${avgOutputTps.toFixed(1)} tok/s` : "—"}
                </div>
              </div>
            </div>
          </div>

          <div className="chart-card">
            <div className="chart-card-header">
              <span className="chart-card-title">
                {perfChartMode === "tps"
                  ? isVi
                    ? "Tốc độ sinh 20 lượt gần nhất (tok/s)"
                    : "Recent 20 turns throughput (tok/s)"
                  : isVi
                    ? "Độ trễ 20 lượt gần nhất"
                    : "Recent 20 turns latency"}
              </span>
              <div className="chart-seg" role="tablist">
                <button
                  type="button"
                  role="tab"
                  aria-selected={perfChartMode === "tps"}
                  className={`chart-seg-btn ${perfChartMode === "tps" ? "active" : ""}`}
                  onClick={() => setPerfChartMode("tps")}
                >
                  {isVi ? "Tốc độ (tok/s)" : "Speed (tok/s)"}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={perfChartMode === "latency"}
                  className={`chart-seg-btn ${perfChartMode === "latency" ? "active" : ""}`}
                  onClick={() => setPerfChartMode("latency")}
                >
                  {isVi ? "Độ trễ (s)" : "Latency (s)"}
                </button>
              </div>
            </div>
            {perfChartMode === "tps" ? (
              <RecentThroughputChart entries={perf} isVi={isVi} />
            ) : (
              <RecentLatencyChart entries={perf} isVi={isVi} />
            )}
          </div>

          <div className="card mon-section-card">
            <div className="between" style={{ flexWrap: "wrap", gap: 10 }}>
              <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
                <strong>{isVi ? "Phiên đo hiệu năng" : "Performance Sessions"}</strong>
                {perfStatus?.activeSession ? (
                  <span className="badge ready">
                    {isVi ? "Đang ghi" : "Active"}: {perfStatus.activeSession.name}
                  </span>
                ) : (
                  <span className="badge neutral">{isVi ? "Rỗi" : "Idle"}</span>
                )}
                {perfStatus?.currentSample && (
                  <span className="mono mon-footnote">
                    RAM {perfStatus.currentSample.processRssMb.toFixed(1)} MB ·{" "}
                    {t("monitoring.processCpu")}:{" "}
                    {(perfStatus.currentSample.processCpuPercent ?? 0).toFixed(1)}% ·{" "}
                    {t("monitoring.systemCpu")}:{" "}
                    {(
                      perfStatus.currentSample.systemCpuPercent ??
                      perfStatus.currentSample.cpuPercent
                    ).toFixed(1)}
                    %
                  </span>
                )}
              </div>
              <div className="row" style={{ gap: 8 }}>
                <input
                  className="input mon-session-input"
                  placeholder={isVi ? "Tên phiên (vd: bench-7b)" : "Session name (e.g. bench-7b)"}
                  value={sessionName}
                  onChange={(e) => setSessionName(e.target.value)}
                />
                {perfStatus?.activeSession ? (
                  <button
                    type="button"
                    className="btn danger eco-compact-btn"
                    onClick={async () => {
                      const res = await hubApi.stopPerformanceSession();
                      notify(res.message);
                      await load();
                    }}
                  >
                    <Square size={12} /> {isVi ? "Dừng phiên" : "Stop Session"}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn primary eco-compact-btn"
                    onClick={async () => {
                      const s = await hubApi.startPerformanceSession(sessionName.trim());
                      setSessionName("");
                      notify(`Đã bắt đầu phiên '${s.name}'.`);
                      await load();
                    }}
                  >
                    <Play size={12} /> {isVi ? "Bắt đầu phiên" : "Start Session"}
                  </button>
                )}
              </div>
            </div>
            {sessions.length > 0 && (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>{isVi ? "Tên phiên" : "Session"}</th>
                      <th>{isVi ? "Trạng thái" : "Status"}</th>
                      <th className="mon-num-col">{isVi ? "Số lượt" : "Turns"}</th>
                      <th className="mon-num-col">{isVi ? "TB Tổng" : "Avg Total"}</th>
                      <th className="mon-num-col">{isVi ? "TB Tok/s" : "Avg Tok/s"}</th>
                      <th className="mon-num-col">{isVi ? "RAM đầu → cuối" : "RAM start → end"}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {sessions.map((s) => (
                      <tr key={s.id}>
                        <td className="mono">{s.name}</td>
                        <td>
                          <span className={`badge ${s.active ? "ready" : "neutral"}`}>
                            {s.active ? (isVi ? "Đang chạy" : "active") : isVi ? "Hoàn tất" : "done"}
                          </span>
                        </td>
                        <td className="mono mon-num-col">{s.turnCount}</td>
                        <td className="mono mon-num-col" title={`${s.avgTotalTurnMs}ms`}>
                          {formatDurationMs(s.avgTotalTurnMs)}
                        </td>
                        <td className="mono mon-num-col mon-tps-val" style={{ fontWeight: 600 }}>
                          {typeof s.avgOutputTokensPerSec === "number" && s.avgOutputTokensPerSec > 0
                            ? `${s.avgOutputTokensPerSec.toFixed(1)}`
                            : "—"}
                        </td>
                        <td className="mono mon-num-col">
                          {s.startSample.processRssMb.toFixed(1)} MB →{" "}
                          {s.endSample ? `${s.endSample.processRssMb.toFixed(1)} MB` : "..."}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>

          <div className="asst-table-surface">
            <div className="mon-table-toolbar">
              <div>
                <strong style={{ fontSize: 13.5 }}>
                  {isVi ? "Chi tiết từng lượt chạy" : "Turn Latency Traces"}
                </strong>
                <div className="mon-footnote">
                  {isVi
                    ? "Cột thời gian căn phải dễ so sánh · tô nền nhẹ cho lượt > 30s."
                    : "Numeric columns right-aligned · subtle highlight for turns > 30s."}
                </div>
              </div>
              <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
                <div className="mon-search-wrap">
                  <Search size={13} className="mon-search-icon" />
                  <input
                    className="input mon-search-input"
                    placeholder={isVi ? "Tìm Trace ID..." : "Search Trace ID..."}
                    value={perfQuery}
                    onChange={(e) => {
                      setPerfQuery(e.target.value);
                      setPerfPage(1);
                    }}
                  />
                </div>
                <select
                  className="select mon-filter-select"
                  value={perfProfileFilter}
                  onChange={(e) => {
                    setPerfProfileFilter(e.target.value);
                    setPerfPage(1);
                  }}
                >
                  <option value="all">{isVi ? "Mọi profile" : "All profiles"}</option>
                  {perfProfiles.map((p) => (
                    <option key={p} value={p}>
                      {p}
                    </option>
                  ))}
                </select>
                <select
                  className="select mon-filter-select"
                  value={perfModelFilter}
                  onChange={(e) => {
                    setPerfModelFilter(e.target.value);
                    setPerfPage(1);
                  }}
                >
                  <option value="all">{isVi ? "Mọi model" : "All models"}</option>
                  {perfModels.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div className="table-wrap">
              <table className="table asst-table">
                <thead>
                  <tr>
                    <th>{isVi ? "Mã Trace" : "Trace ID"}</th>
                    <th>{isVi ? "Bắt đầu" : "Start"}</th>
                    <th>Profile</th>
                    <th>Model</th>
                    <th className="mon-num-col">Acquire</th>
                    <th className="mon-num-col">CDP</th>
                    <th className="mon-num-col">Model</th>
                    <th className="mon-num-col">{isVi ? "Gửi" : "Submit"}</th>
                    <th className="mon-num-col">{isVi ? "Sinh" : "Gen"}</th>
                    <th className="mon-num-col">{isVi ? "Tổng" : "Total"}</th>
                    <th className="mon-num-col">{isVi ? "Out tok" : "Out tok"}</th>
                    <th className="mon-num-col mon-tps-val">Tok/s</th>
                    <th className="mon-num-col">{isVi ? "Nguồn" : "Source"}</th>
                  </tr>
                </thead>
                <tbody>
                  {pagedPerf.length === 0 ? (
                    <tr>
                      <td colSpan={13} className="table-empty-cell">
                        {perf.length === 0
                          ? isVi
                            ? "Chưa có dữ liệu trace hiệu năng."
                            : "No performance traces yet."
                          : isVi
                            ? "Không có lượt chạy khớp bộ lọc."
                            : "No traces match the current filter."}
                      </td>
                    </tr>
                  ) : (
                    pagedPerf.map((item, idx) => {
                      const slow = item.totalTurnMs >= 30_000;
                      const genMs = entryGenMs(item);
                      const tps = entryTps(item);
                      const startedAtMs =
                        typeof item.startedAtMs === "number" && item.startedAtMs > 0
                          ? item.startedAtMs
                          : typeof item.timestampMs === "number" && item.timestampMs > 0
                            ? Math.max(0, item.timestampMs - item.totalTurnMs)
                            : null;
                      const startLabel =
                        startedAtMs != null
                          ? new Date(startedAtMs).toLocaleTimeString("vi-VN", {
                              hour12: false,
                              hour: "2-digit",
                              minute: "2-digit",
                              second: "2-digit",
                            })
                          : "—";
                      const e2eTps =
                        typeof item.outputTokens === "number" &&
                        item.outputTokens > 0 &&
                        item.totalTurnMs > 0
                          ? (item.outputTokens / (item.totalTurnMs / 1000)).toFixed(1)
                          : null;
                      const tpsTitle =
                        tps != null
                          ? [
                              isVi
                                ? `Tốc độ sinh: ${tps.toFixed(1)} tok/s`
                                : `Generation: ${tps.toFixed(1)} tok/s`,
                              e2eTps
                                ? isVi
                                  ? `End-to-end: ${e2eTps} tok/s`
                                  : `End-to-end: ${e2eTps} tok/s`
                                : null,
                              typeof item.inputTokens === "number"
                                ? `In: ${item.inputTokens.toLocaleString()} tok`
                                : null,
                            ]
                              .filter(Boolean)
                              .join(" · ")
                          : undefined;
                      return (
                        <tr
                          key={`${item.traceId}:${item.timestampMs ?? 0}:${idx}`}
                          className={slow ? "mon-slow-row" : undefined}
                        >
                          <td className="mono">{item.traceId.slice(0, 18)}</td>
                          <td
                            className="mono asst-cell-muted"
                            title={
                              startedAtMs != null ? new Date(startedAtMs).toLocaleString() : undefined
                            }
                          >
                            {startLabel}
                          </td>
                          <td className="mono asst-cell-muted">{`${item.provider}/${item.profileId}`}</td>
                          <td className="mono asst-cell-muted">{item.modelSlug}</td>
                          <td className="mono mon-num-col" title={`${item.acquireMs}ms`}>
                            {formatDurationMs(item.acquireMs)}
                          </td>
                          <td className="mono mon-num-col" title={`${item.cdpConnectMs}ms`}>
                            {formatDurationMs(item.cdpConnectMs)}
                          </td>
                          <td className="mono mon-num-col" title={`${item.modelSelectMs}ms`}>
                            {formatDurationMs(item.modelSelectMs)}
                          </td>
                          <td className="mono mon-num-col" title={`${item.timeToSubmitMs}ms`}>
                            {formatDurationMs(item.timeToSubmitMs)}
                          </td>
                          <td className="mono mon-num-col" title={`${genMs.toLocaleString()}ms`}>
                            {formatDurationMs(genMs)}
                          </td>
                          <td
                            className={`mono mon-num-col ${slow ? "mon-slow-val" : ""}`}
                            style={{ fontWeight: 600 }}
                            title={`${item.totalTurnMs.toLocaleString()}ms`}
                          >
                            {formatDurationMs(item.totalTurnMs)}
                          </td>
                          <td className="mono mon-num-col asst-cell-muted">
                            {typeof item.outputTokens === "number" && item.outputTokens > 0
                              ? item.outputTokens.toLocaleString()
                              : "—"}
                          </td>
                          <td
                            className="mono mon-num-col mon-tps-val"
                            style={{ fontWeight: 600 }}
                            title={tpsTitle}
                          >
                            {tps != null ? tps.toFixed(1) : "—"}
                          </td>
                          <td className="mono mon-num-col asst-cell-muted">
                            {item.extractionSource ?? "—"}
                          </td>
                        </tr>
                      );
                    })
                  )}
                </tbody>
              </table>
            </div>

            <div className="asst-table-foot">
              <PaginationBar
                compact
                totalItems={filteredPerf.length}
                page={perfPage}
                pageSize={perfPageSize}
                pageSizeOptions={[15, 30, 50]}
                onPageChange={setPerfPage}
                onPageSizeChange={(nextSize) => {
                  setPerfPageSize(nextSize);
                  setPerfPage(1);
                }}
                isVi={isVi}
              />
            </div>
          </div>
        </div>
      )}

      {/* TAB: DIAGNOSTICS (Xem trước 2 dòng, Retention popover, Modal 2 cột portal) */}
      {tab === "diagnostics" && (
        <div className="mon-tab-stack">
          <div className="asst-table-surface">
            <div className="mon-table-toolbar">
              <div>
                <strong style={{ fontSize: 13.5 }}>
                  {isVi ? "Bản ghi chẩn đoán (parse)" : "Parse Diagnostics"}
                </strong>
                <div className="mon-footnote">
                  {isVi
                    ? "Bấm 1 dòng để mở modal so sánh Raw Response & Extracted."
                    : "Click any row to compare Raw Response vs Extracted."}
                </div>
              </div>
              <div className="mon-popover-anchor" ref={diagPopoverRef}>
                <div className="mon-search-wrap">
                  <Search size={13} className="mon-search-icon" />
                  <input
                    className="input mon-search-input"
                    placeholder={isVi ? "Tìm ID, mã lỗi, nội dung..." : "Search ID, code, preview..."}
                    value={diagQuery}
                    onChange={(e) => {
                      setDiagQuery(e.target.value);
                      setDiagPage(1);
                    }}
                  />
                </div>
                <select
                  className="select mon-filter-select"
                  value={diagFilter}
                  onChange={(e) => {
                    const next = e.target.value;
                    setDiagFilter(next);
                    setDiagPage(1);
                    void load(next, diagCategory);
                  }}
                >
                  <option value="all">{isVi ? "Tất cả trạng thái" : "All statuses"}</option>
                  <option value="ok">OK</option>
                  <option value="error">error</option>
                  <option value="blocked">blocked</option>
                  <option value="protocol_error">protocol_error</option>
                </select>
                <select
                  className="select mon-filter-select"
                  value={diagCategory}
                  onChange={(e) => {
                    const next = e.target.value;
                    setDiagCategory(next);
                    setDiagPage(1);
                    void load(diagFilter, next);
                  }}
                >
                  <option value="all">{isVi ? "Mọi loại" : "All categories"}</option>
                  <option value="response">response</option>
                  <option value="protocol">protocol</option>
                  <option value="canned_refusal">canned_refusal</option>
                  <option value="image">image</option>
                  <option value="speech">speech</option>
                  <option value="bridge">bridge</option>
                  <option value="browser">browser</option>
                  <option value="blocked">blocked</option>
                  <option value="auth">auth</option>
                  <option value="quota">quota</option>
                </select>
                <button
                  type="button"
                  className="btn eco-compact-btn"
                  aria-expanded={diagRetOpen}
                  onClick={() => setDiagRetOpen((v) => !v)}
                >
                  <Database size={12} />
                  <span>{isVi ? "Lưu trữ" : "Retention"}</span>
                </button>
                <button
                  type="button"
                  className="btn danger eco-compact-btn"
                  onClick={async () => {
                    await hubApi.clearDiagnostics();
                    setSelectedDiag(null);
                    notify(isVi ? "Đã xóa lịch sử Diagnostics." : "Diagnostics cleared.");
                    await load();
                  }}
                >
                  <Trash2 size={12} />
                  <span>{isVi ? "Xóa" : "Clear"}</span>
                </button>

                {diagRetOpen && (
                  <div className="mon-popover" role="dialog" aria-label="Diagnostics retention">
                    <div className="mon-popover-title">
                      {isVi ? "Lưu trữ bản ghi (Retention)" : "Retention Policy"}
                    </div>
                    <label className="eco-field">
                      <span className="eco-field-label">
                        {isVi ? "Số bản ghi tối đa" : "Max entries"}
                      </span>
                      <input
                        className="input mono"
                        type="number"
                        min={10}
                        max={5000}
                        value={diagSettings.maxEntries}
                        onChange={(e) =>
                          setDiagSettings({
                            ...diagSettings,
                            maxEntries: Number(e.target.value) || 500,
                          })
                        }
                      />
                    </label>
                    <label className="eco-field">
                      <span className="eco-field-label">
                        {isVi ? "Số ngày giữ lại" : "Retention days"}
                      </span>
                      <input
                        className="input mono"
                        type="number"
                        min={1}
                        max={365}
                        value={diagSettings.retentionDays}
                        onChange={(e) =>
                          setDiagSettings({
                            ...diagSettings,
                            retentionDays: Number(e.target.value) || 14,
                          })
                        }
                      />
                    </label>
                    <button
                      type="button"
                      className="btn primary"
                      style={{ width: "100%" }}
                      onClick={async () => {
                        const saved = await hubApi.saveDiagnosticsSettings(diagSettings);
                        setDiagSettings(saved);
                        setDiagRetOpen(false);
                        notify(
                          isVi
                            ? "Đã lưu cấu hình Retention Diagnostics."
                            : "Diagnostics retention saved.",
                        );
                      }}
                    >
                      {isVi ? "Lưu cấu hình" : "Save settings"}
                    </button>
                  </div>
                )}
              </div>
            </div>

            <div className="table-wrap">
              <table className="table asst-table">
                <thead>
                  <tr>
                    <th style={{ width: 148 }}>{isVi ? "Thời gian" : "Time"}</th>
                    <th style={{ width: 120 }}>{isVi ? "Trạng thái" : "Status"}</th>
                    <th style={{ width: 112 }}>{isVi ? "Loại" : "Category"}</th>
                    <th style={{ width: 170 }}>{isVi ? "Mã lỗi" : "Error Code"}</th>
                    <th>{isVi ? "Xem trước" : "Preview"}</th>
                  </tr>
                </thead>
                <tbody>
                  {pagedDiag.length === 0 ? (
                    <tr>
                      <td colSpan={5} className="table-empty-cell">
                        {isVi
                          ? "Không tìm thấy bản ghi chẩn đoán nào."
                          : "No diagnostic records found."}
                      </td>
                    </tr>
                  ) : (
                    pagedDiag.map((d) => (
                      <tr
                        key={d.id}
                        className="event-row"
                        onClick={() => void openDiagDetail(d.id)}
                      >
                        <td
                          className="mono"
                          style={{ fontWeight: 500, whiteSpace: "nowrap" }}
                          title={`${d.timestampMs ? new Date(d.timestampMs).toLocaleString() : ""} · ${d.id}`}
                        >
                          {formatDiagTimestamp(d.timestampMs)}
                        </td>
                        <td>
                          <span className={`badge ${d.status === "ok" ? "ready" : "error"}`}>
                            {d.status}
                          </span>
                        </td>
                        <td>
                          <span className="badge neutral">{d.category ?? "response"}</span>
                        </td>
                        <td
                          className="mono"
                          style={{ color: d.errorCode ? "var(--danger)" : "var(--text-tertiary)" }}
                        >
                          {d.errorCode ?? "—"}
                        </td>
                        <td>
                          <div className="mon-diag-preview">{cleanDiagPreview(d.rawResponsePreview)}</div>
                        </td>
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>

            <div className="asst-table-foot">
              <PaginationBar
                compact
                totalItems={sortedFilteredDiag.length}
                page={diagPage}
                pageSize={diagPageSize}
                pageSizeOptions={[15, 30, 50]}
                onPageChange={setDiagPage}
                onPageSizeChange={(nextSize) => {
                  setDiagPageSize(nextSize);
                  setDiagPage(1);
                }}
                isVi={isVi}
              />
            </div>
          </div>
        </div>
      )}

      {/* Modal chi tiết Diagnostics (Raw vs Extracted 2 cột) */}
      {selectedDiag &&
        createPortal(
          <div className="ws-modal-backdrop" onClick={() => setSelectedDiag(null)}>
            <div
              className="mon-diag-modal"
              role="dialog"
              aria-modal="true"
              aria-label={selectedDiag.id}
              onClick={(e) => e.stopPropagation()}
            >
              <div className="mon-diag-modal-head">
                <div className="row" style={{ gap: 8, flexWrap: "wrap", minWidth: 0 }}>
                  <strong className="mono">{selectedDiag.id}</strong>
                  <span
                    className="mono"
                    style={{ fontSize: 12, color: "var(--text-tertiary)" }}
                    title={
                      selectedDiag.timestampMs
                        ? new Date(selectedDiag.timestampMs).toLocaleString()
                        : undefined
                    }
                  >
                    {formatDiagTimestamp(selectedDiag.timestampMs)}
                  </span>
                  <span className={`badge ${selectedDiag.status === "ok" ? "ready" : "error"}`}>
                    {selectedDiag.status}
                  </span>
                  <span className="badge neutral">{selectedDiag.category ?? "response"}</span>
                  {selectedDiag.errorCode && (
                    <span className="mono" style={{ fontSize: 12, color: "var(--danger)" }}>
                      {selectedDiag.errorCode}
                    </span>
                  )}
                </div>
                <div className="row" style={{ gap: 6, flexShrink: 0 }}>
                  <button
                    type="button"
                    className="btn eco-compact-btn"
                    onClick={async () => {
                      try {
                        await navigator.clipboard.writeText(selectedDiag.id);
                        notify(`Đã sao chép ID: ${selectedDiag.id}`);
                      } catch (e) {
                        notify(`Không sao chép được ID: ${(e as Error).message}`);
                      }
                    }}
                  >
                    <Copy size={12} /> Copy ID
                  </button>
                  <button
                    type="button"
                    className="btn eco-compact-btn"
                    onClick={async () => {
                      const raw = selectedDiag.rawResponse ?? selectedDiag.rawResponsePreview ?? "";
                      try {
                        await navigator.clipboard.writeText(raw);
                        notify(`Đã sao chép Raw Response (${raw.length} ký tự).`);
                      } catch (e) {
                        notify(`Không sao chép được Raw Response: ${(e as Error).message}`);
                      }
                    }}
                  >
                    <Copy size={12} /> Copy Raw
                  </button>
                  {selectedDiag.traceFilePath && (
                    <button
                      type="button"
                      className="btn eco-compact-btn"
                      onClick={async () => {
                        try {
                          const res = await hubApi.openDiagnosticTrace(selectedDiag.id);
                          notify(res.message);
                        } catch (e) {
                          notify(`Lỗi mở trace: ${(e as Error).message}`);
                        }
                      }}
                    >
                      <ExternalLink size={12} /> {t("monitoring.openTrace")}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn eco-icon-btn"
                    aria-label={isVi ? "Đóng" : "Close"}
                    onClick={() => setSelectedDiag(null)}
                  >
                    <X size={14} />
                  </button>
                </div>
              </div>
              {selectedDiag.traceFilePath && (
                <div className="mon-diag-trace mono">Trace: {selectedDiag.traceFilePath}</div>
              )}
              <div className="mon-diag-modal-grid">
                <div className="mon-diag-pane">
                  <div className="mon-diag-pane-title">Raw Response</div>
                  <pre className="mon-diag-pre mono">
                    {selectedDiag.rawResponse ?? selectedDiag.rawResponsePreview}
                  </pre>
                </div>
                <div className="mon-diag-pane">
                  <div className="mon-diag-pane-title">Extracted</div>
                  <pre className="mon-diag-pre mono">{selectedDiag.extractedPreview ?? "—"}</pre>
                </div>
              </div>
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}
