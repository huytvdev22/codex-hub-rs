import { useEffect, useMemo, useRef, useState } from "react";
import { Copy, ExternalLink, Play, RefreshCw, Search, Square, Trash2 } from "lucide-react";
import {
  PhaseBreakdownBar,
  RecentLatencyChart,
  UsageDistributionBars,
} from "../components/MonitorCharts";
import { PaginationBar } from "../components/PaginationBar";
import {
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

type Tab = "usage" | "performance" | "diagnostics";

export function MonitoringPage({
  notify,
  embedded = false,
  activeTabOverride,
  deepLink,
  onConsumeDeepLink,
}: {
  notify: (msg: string) => void;
  embedded?: boolean;
  activeTabOverride?: Tab;
  deepLink?: { tab: Tab; diagId?: string } | null;
  onConsumeDeepLink?: () => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [tab, setTab] = useState<Tab>("performance");
  const [limits, setLimits] = useState<LimitItem[]>([]);
  const [usage, setUsage] = useState<UsageResponse | null>(null);
  const [perf, setPerf] = useState<PerformanceEntry[]>([]);
  const [perfPage, setPerfPage] = useState(1);
  const [perfPageSize, setPerfPageSize] = useState(15);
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
  const [selectedDiag, setSelectedDiag] = useState<DiagnosticDetail | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const busy = busyKey !== null;

  const load = async (statusFilter = diagFilter, categoryFilter = diagCategory) => {
    try {
      const [lRes, uRes, pRes, psRes, sessRes, dRes, dsRes] = await Promise.all([
        hubApi.listLimits(),
        hubApi.getUsage().catch(() => null),
        hubApi.getPerformance(),
        hubApi.getPerformanceStatus().catch(() => null),
        hubApi.listPerformanceSessions().catch(() => ({ data: [] })),
        hubApi.getDiagnostics(statusFilter, categoryFilter),
        hubApi.getDiagnosticsSettings().catch(() => null),
      ]);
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
    if (!deepLink) return;
    setTab(deepLink.tab);
    if (deepLink.diagId) {
      void openDiagDetail(deepLink.diagId);
    }
    onConsumeDeepLink?.();
  }, [deepLink, onConsumeDeepLink]);

  const avg = (fn: (x: PerformanceEntry) => number) => {
    if (perf.length === 0) return 0;
    return Math.round(perf.reduce((acc, item) => acc + fn(item), 0) / perf.length);
  };

  const pagedPerf = useMemo(() => {
    const start = (perfPage - 1) * perfPageSize;
    return perf.slice(start, start + perfPageSize);
  }, [perf, perfPage, perfPageSize]);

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

  const refreshLimits = async (provider?: string, profileId?: string) => {
    const key = provider && profileId ? `${provider}::${profileId}` : provider ? `${provider}::*` : "__all__";
    setBusyKey(key);
    try {
      const res = await hubApi.refreshLimits(provider, profileId, true);
      setLimits(res.data);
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

  const limitProviderLabel = (p: string) =>
    p === "gemini"
      ? "Google Gemini"
      : p === "chatgpt"
        ? "ChatGPT Web"
        : p === "claude"
          ? "Claude Web"
          : p === "ai-studio"
            ? "AI Studio"
            : p === "duck-ai"
              ? "Duck.ai"
              : p === "m365-copilot"
                ? "M365 Copilot"
                : p;

  const groupedLimits = useMemo(() => {
    const supported: Record<string, LimitItem[]> = {};
    const unsupportedProviders = new Set<string>();
    for (const item of limits) {
      const hasBucketsOrCooldown = Boolean(item.buckets && item.buckets.length > 0);
      if (item.support === "unsupported" && !hasBucketsOrCooldown && item.status === "unsupported") {
        unsupportedProviders.add(item.provider);
        continue;
      }
      if (!supported[item.provider]) supported[item.provider] = [];
      supported[item.provider].push(item);
    }
    return {
      supportedGroups: Object.entries(supported),
      unsupportedProviders: Array.from(unsupportedProviders),
    };
  }, [limits]);

  const openDiagDetail = async (entryId: string) => {
    try {
      const detail = await hubApi.getDiagnosticDetail(entryId);
      setSelectedDiag(detail);
    } catch (e) {
      notify(`Lỗi xem chi tiết diagnostic: ${(e as Error).message}`);
    }
  };

  return (
    <div className={embedded ? "monitor-embedded-body" : "page-container"}>
      {!embedded && (
        <div className="between">
          <div>
            <h1 className="page-title">{t("monitoring.title")}</h1>
            <p className="page-desc">{t("monitoring.desc")}</p>
          </div>
          <div className="row">
            <div className="tabs">
              {(["usage", "performance", "diagnostics"] as Tab[]).map((t) => (
                <button
                  key={t}
                  className={`tab-btn ${tab === t ? "active" : ""}`}
                  onClick={() => setTab(t)}
                >
                  {t === "usage" ? "Usage" : t === "performance" ? "Performance" : "Diagnostics"}
                </button>
              ))}
            </div>
            <button className="btn" onClick={() => void load()}>
              <RefreshCw size={14} /> Làm mới
            </button>
          </div>
        </div>
      )}

      {tab === "usage" && (
        <>
          {usage && (
            <>
              <div className="stats-grid">
                <div className="stat-card">
                  <div className="stat-label">Chat Requests</div>
                  <div className="stat-value">{usage.chat.requests}</div>
                  <div style={{ fontSize: 11, color: "var(--color-text-tertiary)" }}>
                    {usage.chat.totalTokens} tokens ({usage.chat.inputTokens} in /{" "}
                    {usage.chat.outputTokens} out)
                  </div>
                </div>
                <div className="stat-card">
                  <div className="stat-label">Image Requests</div>
                  <div className="stat-value">{usage.image.requests}</div>
                  <div style={{ fontSize: 11, color: "var(--color-text-tertiary)" }}>
                    {usage.image.itemsOrChars} ảnh
                  </div>
                </div>
                <div className="stat-card">
                  <div className="stat-label">TTS Requests</div>
                  <div className="stat-value">{usage.tts.requests}</div>
                  <div style={{ fontSize: 11, color: "var(--text-tertiary)" }}>
                    {usage.tts.itemsOrChars} ký tự
                  </div>
                </div>
              </div>

              <UsageDistributionBars usage={usage} isVi={isVi} />

              <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <div className="between">
                  <strong>Usage Footer Settings</strong>
                  <div className="row" style={{ gap: 8 }}>
                    <button
                      className="btn danger"
                      onClick={async () => {
                        await hubApi.clearUsage();
                        notify("Đã xóa thống kê Usage.");
                        await load();
                      }}
                    >
                      <Trash2 size={13} /> Xóa thống kê Usage
                    </button>
                  </div>
                </div>
                <div className="row" style={{ gap: 16, flexWrap: "wrap", fontSize: 13 }}>
                  <label className="row" style={{ gap: 6 }}>
                    <input
                      type="checkbox"
                      checked={usage.settings.showUsageFooter}
                      onChange={async (e) => {
                        const next = { ...usage.settings, showUsageFooter: e.target.checked };
                        await hubApi.saveUsageSettings(next);
                        setUsage({ ...usage, settings: next });
                      }}
                    />
                    Hiện footer usage
                  </label>
                  <label className="row" style={{ gap: 6 }}>
                    <input
                      type="checkbox"
                      checked={usage.settings.showProvider}
                      onChange={async (e) => {
                        const next = { ...usage.settings, showProvider: e.target.checked };
                        await hubApi.saveUsageSettings(next);
                        setUsage({ ...usage, settings: next });
                      }}
                    />
                    Hiện provider
                  </label>
                  <label className="row" style={{ gap: 6 }}>
                    <input
                      type="checkbox"
                      checked={usage.settings.showTokens}
                      onChange={async (e) => {
                        const next = { ...usage.settings, showTokens: e.target.checked };
                        await hubApi.saveUsageSettings(next);
                        setUsage({ ...usage, settings: next });
                      }}
                    />
                    Hiện số token
                  </label>
                </div>
              </div>
            </>
          )}

          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
              <strong>Hạn mức các profile</strong>
              <button
                className="btn primary"
                disabled={busy}
                onClick={() => void refreshLimits()}
              >
                <RefreshCw size={13} />{" "}
                {busyKey === "__all__" ? "Đang kiểm tra..." : "Kiểm tra tất cả"}
              </button>
            </div>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Tự cache tối thiểu 15 phút (backoff 30 phút nếu gặp cảnh báo unusual traffic). Có thể kiểm tra riêng từng profile hoặc từng nhà cung cấp.
            </div>

            {groupedLimits.supportedGroups.length === 0 ? (
              <div style={{ color: "var(--color-text-secondary)", fontSize: 13 }}>
                Chưa có profile nào hỗ trợ kiểm tra hạn mức hoặc chưa tải xong dữ liệu.
              </div>
            ) : (
              <div className="limits-groups">
                {groupedLimits.supportedGroups.map(([providerId, entries]) => {
                  const scopeNote = entries.find((e) => e.scopeNote)?.scopeNote;
                  return (
                    <div className="limits-provider-group" key={providerId}>
                      <div className="between" style={{ flexWrap: "wrap", gap: 6 }}>
                        <div className="limits-provider-heading">
                          <strong>{limitProviderLabel(providerId)}</strong>
                          {scopeNote && <span className="limits-scope-note">{scopeNote}</span>}
                        </div>
                        <button
                          className="btn"
                          style={{ padding: "4px 9px", fontSize: 12 }}
                          disabled={busy}
                          onClick={() => void refreshLimits(providerId)}
                        >
                          <RefreshCw size={12} />{" "}
                          {busyKey === `${providerId}::*`
                            ? "Đang quét..."
                            : `Quét ${limitProviderLabel(providerId)}`}
                        </button>
                      </div>

                      <div className="limits-card-grid">
                        {entries.map((l) => {
                          const entryKey = `${l.provider}::${l.profileId}`;
                          const isRefreshing = busyKey === entryKey || busyKey === "__all__" || busyKey === `${l.provider}::*`;
                          const badgeCls =
                            l.status === "ok"
                              ? "ready"
                              : l.status === "blocked" ||
                                  l.status === "exhausted" ||
                                  l.status === "error"
                                ? "error"
                                : l.status === "unchecked"
                                  ? "neutral"
                                  : "cooldown";
                          return (
                            <article className={`limit-card is-${l.status}`} key={entryKey}>
                              <div className="between" style={{ gap: 8 }}>
                                <div className="row" style={{ gap: 6, flexWrap: "wrap" }}>
                                  <strong className="mono" style={{ fontSize: 13 }}>
                                    {l.profileName && l.profileName !== l.profileId
                                      ? `${l.profileName} (${l.profileId})`
                                      : l.profileId}
                                  </strong>
                                  {l.planName && <span className="badge neutral">{l.planName}</span>}
                                  <span className={`badge ${badgeCls}`}>{l.status}</span>
                                </div>
                                <button
                                  className="btn"
                                  style={{ padding: "3px 8px", fontSize: 11.5 }}
                                  disabled={busy}
                                  onClick={() => void refreshLimits(l.provider, l.profileId)}
                                >
                                  <RefreshCw size={11} /> {isRefreshing ? "..." : "Kiểm tra"}
                                </button>
                              </div>

                              {l.buckets && l.buckets.length > 0 ? (
                                <ul className="limit-bucket-list">
                                  {l.buckets.map((b) => (
                                    <li className="limit-bucket-item" key={b.id}>
                                      <div className="between" style={{ fontSize: 12 }}>
                                        <span>{b.label}</span>
                                        <span className="mono">
                                          {b.percentUsed !== null
                                            ? b.remainingText || `${Math.max(0, 100 - b.percentUsed)}% left`
                                            : b.remainingText || "—"}
                                        </span>
                                      </div>
                                      {b.percentUsed !== null && (
                                        <progress
                                          className={`limit-progress is-${b.severity}`}
                                          max={100}
                                          value={b.percentUsed}
                                          aria-label={`${l.profileId} ${b.label}`}
                                        />
                                      )}
                                      {(b.usedText || b.resetText) && (
                                        <div className="limit-bucket-meta">
                                          <span>{b.usedText || ""}</span>
                                          <span>{b.resetText || ""}</span>
                                        </div>
                                      )}
                                    </li>
                                  ))}
                                </ul>
                              ) : (
                                <div className="limit-summary-note">
                                  {l.lastError || l.summary || (l.authenticated === false ? "Chưa đăng nhập." : "Chưa có dữ liệu hạn mức.")}
                                </div>
                              )}

                              {l.cycleUsage && l.cycleUsage.length > 0 && (
                                <div className="limit-cycle-box">
                                  <div className="limit-cycle-title">Lịch sử chạm quota (chu kỳ)</div>
                                  {l.cycleUsage.map((c) => (
                                    <div className="limit-cycle-row" key={c.modelSlug}>
                                      <span className="mono">{c.modelSlug}</span>
                                      <span>{c.hitCount} lần</span>
                                    </div>
                                  ))}
                                </div>
                              )}

                              <div className="limit-card-foot">
                                <span>
                                  {l.checkedAtMs > 0
                                    ? `Kiểm tra: ${new Date(l.checkedAtMs).toLocaleString()}`
                                    : "Chưa kiểm tra"}
                                </span>
                                {l.providerUpdatedText && <span>{l.providerUpdatedText}</span>}
                              </div>
                            </article>
                          );
                        })}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            {groupedLimits.unsupportedProviders.length > 0 && (
              <div className="limits-unsupported-row">
                <span>Provider chưa hỗ trợ kiểm tra trực tiếp:</span>{" "}
                <strong>
                  {groupedLimits.unsupportedProviders.map(limitProviderLabel).join(" · ")}
                </strong>
              </div>
            )}
          </div>
        </>
      )}

      {tab === "performance" && (
        <>
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
              <div className="row" style={{ gap: 8 }}>
                <strong>Performance Session</strong>
                {perfStatus?.activeSession ? (
                  <span className="badge ready">Đang ghi: {perfStatus.activeSession.name}</span>
                ) : (
                  <span className="badge neutral">Rỗi</span>
                )}
                {perfStatus?.currentSample && (
                  <span className="badge neutral">
                    RAM: {perfStatus.currentSample.processRssMb.toFixed(1)} MB ·{" "}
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
                  className="input"
                  placeholder="Tên session (vd: bench-7b)"
                  value={sessionName}
                  onChange={(e) => setSessionName(e.target.value)}
                  style={{ width: 200 }}
                />
                {perfStatus?.activeSession ? (
                  <button
                    className="btn danger"
                    onClick={async () => {
                      const res = await hubApi.stopPerformanceSession();
                      notify(res.message);
                      await load();
                    }}
                  >
                    <Square size={13} /> Stop Session
                  </button>
                ) : (
                  <button
                    className="btn primary"
                    onClick={async () => {
                      const s = await hubApi.startPerformanceSession(sessionName.trim());
                      setSessionName("");
                      notify(`Đã bắt đầu session '${s.name}'.`);
                      await load();
                    }}
                  >
                    <Play size={13} /> Start Session
                  </button>
                )}
              </div>
            </div>
            {sessions.length > 0 && (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>Session</th>
                      <th>Trạng thái</th>
                      <th>Turns</th>
                      <th>Avg Total</th>
                      <th>RAM đầu / cuối</th>
                    </tr>
                  </thead>
                  <tbody>
                    {sessions.map((s) => (
                      <tr key={s.id}>
                        <td className="mono">{s.name}</td>
                        <td>
                          <span className={`badge ${s.active ? "ready" : "neutral"}`}>
                            {s.active ? "active" : "done"}
                          </span>
                        </td>
                        <td className="mono">{s.turnCount}</td>
                        <td className="mono">{s.avgTotalTurnMs}ms</td>
                        <td className="mono">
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

          <div className="stats-grid">
            <div className="stat-card">
              <div className="stat-label">{isVi ? "TB Acquire" : "Avg Acquire"}</div>
              <div className="stat-value">{avg((x) => x.acquireMs)}ms</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">{isVi ? "TB Kết nối CDP" : "Avg CDP Connect"}</div>
              <div className="stat-value">{avg((x) => x.cdpConnectMs)}ms</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">{isVi ? "TB Chọn Model" : "Avg Model Select"}</div>
              <div className="stat-value">{avg((x) => x.modelSelectMs)}ms</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">{isVi ? "TB Gửi Prompt" : "Avg Time to Submit"}</div>
              <div className="stat-value">{avg((x) => x.timeToSubmitMs)}ms</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">{isVi ? "TB Tổng lượt" : "Avg Total Turn"}</div>
              <div className="stat-value">{avg((x) => x.totalTurnMs)}ms</div>
            </div>
          </div>

          <div className="perf-charts-grid">
            <div className="chart-card">
              <div className="chart-card-header">
                <span className="chart-card-title">
                  {isVi ? "Phân rã độ trễ trung bình" : "Average latency breakdown"}
                </span>
              </div>
              <PhaseBreakdownBar entries={perf} isVi={isVi} />
            </div>
            <div className="chart-card">
              <div className="chart-card-header">
                <span className="chart-card-title">
                  {isVi ? "Độ trễ 20 lượt gần nhất" : "Recent 20 turns latency"}
                </span>
              </div>
              <RecentLatencyChart entries={perf} isVi={isVi} />
            </div>
          </div>

          <div className="card table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Trace ID</th>
                  <th>Profile</th>
                  <th>Model</th>
                  <th>Acquire</th>
                  <th>CDP</th>
                  <th>Picker</th>
                  <th>Submit</th>
                  <th>Total</th>
                  <th>Source</th>
                </tr>
              </thead>
              <tbody>
                {pagedPerf.length === 0 ? (
                  <tr>
                    <td colSpan={9} className="table-empty-cell">
                      {isVi
                        ? "Chưa có dữ liệu trace hiệu năng. Chạy một lượt chat hoặc bấm Start Session để bắt đầu đo."
                        : "No performance traces yet. Run a turn or start a session to record metrics."}
                    </td>
                  </tr>
                ) : (
                  pagedPerf.map((item) => (
                    <tr key={item.traceId}>
                      <td className="mono">{item.traceId.slice(0, 18)}</td>
                      <td className="mono">{`${item.provider}/${item.profileId}`}</td>
                      <td className="mono">{item.modelSlug}</td>
                      <td className="mono">{item.acquireMs}ms</td>
                      <td className="mono">{item.cdpConnectMs}ms</td>
                      <td className="mono">{item.modelSelectMs}ms</td>
                      <td className="mono">{item.timeToSubmitMs}ms</td>
                      <td className="mono">{item.totalTurnMs}ms</td>
                      <td>
                        <span className="badge neutral">{item.extractionSource ?? "—"}</span>
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
            <PaginationBar
              totalItems={perf.length}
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
        </>
      )}

      {tab === "diagnostics" && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
            <strong>Bản ghi parse gần đây (bấm 1 dòng để xem Raw vs Extracted)</strong>
            <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
              <div style={{ position: "relative", display: "inline-flex", alignItems: "center" }}>
                <Search
                  size={13}
                  style={{
                    position: "absolute",
                    left: 9,
                    color: "var(--text-tertiary)",
                    pointerEvents: "none",
                  }}
                />
                <input
                  className="input"
                  style={{ paddingLeft: 28, width: 200 }}
                  placeholder={isVi ? "Tìm ID, mã lỗi, preview..." : "Search ID, code, preview..."}
                  value={diagQuery}
                  onChange={(e) => {
                    setDiagQuery(e.target.value);
                    setDiagPage(1);
                  }}
                />
              </div>
              <select
                className="select"
                value={diagFilter}
                onChange={(e) => {
                  const next = e.target.value;
                  setDiagFilter(next);
                  setDiagPage(1);
                  void load(next, diagCategory);
                }}
              >
                <option value="all">Tất cả trạng thái</option>
                <option value="ok">OK</option>
                <option value="protocol_error">Protocol Error</option>
              </select>
              <select
                className="select"
                value={diagCategory}
                onChange={(e) => {
                  const next = e.target.value;
                  setDiagCategory(next);
                  setDiagPage(1);
                  void load(diagFilter, next);
                }}
              >
                <option value="all">Mọi category</option>
                <option value="response">response</option>
                <option value="protocol">protocol</option>
                <option value="canned_refusal">canned_refusal</option>
                <option value="auth_error">auth_error</option>
                <option value="quota_error">quota_error</option>
              </select>
              <button
                className="btn danger"
                onClick={async () => {
                  await hubApi.clearDiagnostics();
                  setSelectedDiag(null);
                  notify("Đã xóa lịch sử Diagnostics.");
                  await load();
                }}
              >
                <Trash2 size={13} /> Xóa Diagnostics
              </button>
            </div>
          </div>

          <div className="row" style={{ gap: 8, flexWrap: "wrap", fontSize: 12 }}>
            <span>Retention:</span>
            <input
              className="input"
              type="number"
              min={10}
              max={5000}
              value={diagSettings.maxEntries}
              onChange={(e) =>
                setDiagSettings({ ...diagSettings, maxEntries: Number(e.target.value) || 500 })
              }
              style={{ width: 90 }}
            />
            <span>entries ·</span>
            <input
              className="input"
              type="number"
              min={1}
              max={365}
              value={diagSettings.retentionDays}
              onChange={(e) =>
                setDiagSettings({ ...diagSettings, retentionDays: Number(e.target.value) || 14 })
              }
              style={{ width: 70 }}
            />
            <span>ngày</span>
            <button
              className="btn"
              onClick={async () => {
                const saved = await hubApi.saveDiagnosticsSettings(diagSettings);
                setDiagSettings(saved);
                notify("Đã lưu cấu hình Retention Diagnostics.");
              }}
            >
              Lưu Retention
            </button>
          </div>

          {selectedDiag && (
            <div
              className="card diag-detail"
              style={{
                background: "var(--color-bg-elevated)",
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <div className="between">
                <div className="row" style={{ gap: 8 }}>
                  <strong className="mono">{selectedDiag.id}</strong>
                  <span className="badge neutral">{selectedDiag.category ?? "response"}</span>
                  <button
                    className="btn"
                    title="Copy ID"
                    onClick={async () => {
                      try {
                        await navigator.clipboard.writeText(selectedDiag.id);
                        notify(`Đã sao chép ID: ${selectedDiag.id}`);
                      } catch (e) {
                        notify(`Không sao chép được ID: ${(e as Error).message}`);
                      }
                    }}
                  >
                    <Copy size={13} /> Copy ID
                  </button>
                </div>
                <div className="row" style={{ gap: 8 }}>
                  {selectedDiag.traceFilePath && (
                    <button
                      className="btn"
                      onClick={async () => {
                        try {
                          const res = await hubApi.openDiagnosticTrace(selectedDiag.id);
                          notify(res.message);
                        } catch (e) {
                          notify(`Lỗi mở trace: ${(e as Error).message}`);
                        }
                      }}
                    >
                      <ExternalLink size={13} /> {t("monitoring.openTrace")}
                    </button>
                  )}
                  <button className="btn" onClick={() => setSelectedDiag(null)}>
                    Đóng chi tiết
                  </button>
                </div>
              </div>
              {selectedDiag.traceFilePath && (
                <div className="mono" style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                  Trace: {selectedDiag.traceFilePath}
                </div>
              )}
              <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
                <div>
                  <div className="between" style={{ marginBottom: 4 }}>
                    <div style={{ fontSize: 12, fontWeight: 600 }}>Raw Response</div>
                    <button
                      className="btn"
                      title="Copy Raw Response"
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
                  </div>
                  <pre
                    className="mono"
                    style={{
                      fontSize: 11,
                      whiteSpace: "pre-wrap",
                      maxHeight: 240,
                      overflow: "auto",
                    }}
                  >
                    {selectedDiag.rawResponse ?? selectedDiag.rawResponsePreview}
                  </pre>
                </div>
                <div>
                  <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 4 }}>Extracted</div>
                  <pre
                    className="mono"
                    style={{
                      fontSize: 11,
                      whiteSpace: "pre-wrap",
                      maxHeight: 240,
                      overflow: "auto",
                    }}
                  >
                    {selectedDiag.extractedPreview ?? "—"}
                  </pre>
                </div>
              </div>
            </div>
          )}

          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>ID</th>
                  <th>Trạng thái</th>
                  <th>Category</th>
                  <th>Error Code</th>
                  <th>Preview</th>
                </tr>
              </thead>
              <tbody>
                {pagedDiag.length === 0 ? (
                  <tr>
                    <td colSpan={5} className="table-empty-cell">
                      {isVi ? "Không tìm thấy bản ghi chẩn đoán nào." : "No diagnostic records found."}
                    </td>
                  </tr>
                ) : (
                  pagedDiag.map((d) => (
                    <tr
                      key={d.id}
                      style={{ cursor: "pointer" }}
                      onClick={() => void openDiagDetail(d.id)}
                    >
                      <td className="mono">{d.id.slice(0, 14)}</td>
                      <td>
                        <span className={`badge ${d.status === "ok" ? "ready" : "error"}`}>
                          {d.status}
                        </span>
                      </td>
                      <td>
                        <span className="badge neutral">{d.category ?? "response"}</span>
                      </td>
                      <td className="mono">{d.errorCode ?? "—"}</td>
                      <td className="mono" style={{ maxWidth: 480, whiteSpace: "pre-wrap" }}>
                        {d.rawResponsePreview}
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
            <PaginationBar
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
      )}
    </div>
  );
}
