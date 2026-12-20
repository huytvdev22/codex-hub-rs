import { useEffect, useState } from "react";
import { ExternalLink, Play, RefreshCw, Square, Trash2 } from "lucide-react";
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
  deepLink,
  onConsumeDeepLink,
}: {
  notify: (msg: string) => void;
  deepLink?: { tab: Tab; diagId?: string } | null;
  onConsumeDeepLink?: () => void;
}) {
  const { t } = useI18n();
  const [tab, setTab] = useState<Tab>("performance");
  const [limits, setLimits] = useState<LimitItem[]>([]);
  const [usage, setUsage] = useState<UsageResponse | null>(null);
  const [perf, setPerf] = useState<PerformanceEntry[]>([]);
  const [perfStatus, setPerfStatus] = useState<PerformanceStatusResponse | null>(null);
  const [sessions, setSessions] = useState<PerformanceSession[]>([]);
  const [sessionName, setSessionName] = useState("");
  const [diag, setDiag] = useState<DiagnosticEntry[]>([]);
  const [diagFilter, setDiagFilter] = useState("all");
  const [diagCategory, setDiagCategory] = useState("all");
  const [diagSettings, setDiagSettings] = useState<DiagnosticsRetentionSettings>({
    maxEntries: 500,
    retentionDays: 14,
  });
  const [selectedDiag, setSelectedDiag] = useState<DiagnosticDetail | null>(null);
  const [busy, setBusy] = useState(false);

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
  }, []);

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

  const refreshLimits = async () => {
    setBusy(true);
    try {
      const res = await hubApi.refreshLimits("gemini", undefined, true);
      setLimits(res.data);
      notify("Đã ép kiểm tra lại hạn mức Gemini (Force).");
    } catch (e) {
      notify(`Lỗi kiểm tra hạn mức: ${(e as Error).message}`);
    } finally {
      setBusy(false);
    }
  };

  const openDiagDetail = async (entryId: string) => {
    try {
      const detail = await hubApi.getDiagnosticDetail(entryId);
      setSelectedDiag(detail);
    } catch (e) {
      notify(`Lỗi xem chi tiết diagnostic: ${(e as Error).message}`);
    }
  };

  return (
    <div className="page-container">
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
                  <div style={{ fontSize: 11, color: "var(--color-text-tertiary)" }}>
                    {usage.tts.itemsOrChars} ký tự
                  </div>
                </div>
              </div>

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
            <div className="between">
              <strong>Hạn mức các profile</strong>
              <button className="btn primary" disabled={busy} onClick={() => void refreshLimits()}>
                <RefreshCw size={13} /> {busy ? "Đang kiểm tra..." : "Kiểm tra lại Gemini (Force)"}
              </button>
            </div>
            <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
              Tự cache tối thiểu 15 phút (backoff 30 phút nếu gặp cảnh báo unusual traffic từ Google).
            </div>
            {limits.length === 0 ? (
              <div style={{ color: "var(--color-text-secondary)", fontSize: 13 }}>
                Chưa có dữ liệu hạn mức. Bấm "Kiểm tra lại Gemini" để quét trang `/usage`.
              </div>
            ) : (
              <table className="table">
                <thead>
                  <tr>
                    <th>Profile</th>
                    <th>Gói</th>
                    <th>Trạng thái</th>
                    <th>Chi tiết</th>
                  </tr>
                </thead>
                <tbody>
                  {limits.map((l) => (
                    <tr key={`${l.provider}/${l.profileId}`}>
                      <td className="mono">{`${l.provider}/${l.profileId}`}</td>
                      <td>{l.planName ?? "—"}</td>
                      <td>
                        <span
                          className={`badge ${
                            l.status === "ok"
                              ? "ready"
                              : l.status === "blocked" ||
                                  l.status === "exhausted" ||
                                  l.status === "error"
                                ? "error"
                                : "cooldown"
                          }`}
                        >
                          {l.status}
                        </span>
                      </td>
                      <td>{l.summary}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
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
              <div className="stat-label">Avg acquireMs</div>
              <div className="stat-value">{avg((x) => x.acquireMs)}ms</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">Avg cdpConnectMs</div>
              <div className="stat-value">{avg((x) => x.cdpConnectMs)}ms</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">Avg modelSelectMs</div>
              <div className="stat-value">{avg((x) => x.modelSelectMs)}ms</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">Avg timeToSubmitMs</div>
              <div className="stat-value">{avg((x) => x.timeToSubmitMs)}ms</div>
            </div>
            <div className="stat-card">
              <div className="stat-label">Avg totalTurnMs</div>
              <div className="stat-value">{avg((x) => x.totalTurnMs)}ms</div>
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
                {perf.map((item) => (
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
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}

      {tab === "diagnostics" && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
            <strong>Bản ghi parse gần đây (bấm 1 dòng để xem Raw vs Extracted)</strong>
            <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
              <select
                className="select"
                value={diagFilter}
                onChange={(e) => {
                  const next = e.target.value;
                  setDiagFilter(next);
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
              className="card"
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
                  <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 4 }}>Raw Response</div>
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
                {diag.map((d) => (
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
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  );
}
