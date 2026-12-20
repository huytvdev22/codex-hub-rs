import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { DiagnosticEntry, hubApi, LimitItem, PerformanceEntry } from "../lib/api";

type Tab = "usage" | "performance" | "diagnostics";

export function MonitoringPage({ notify }: { notify: (msg: string) => void }) {
  const [tab, setTab] = useState<Tab>("performance");
  const [limits, setLimits] = useState<LimitItem[]>([]);
  const [perf, setPerf] = useState<PerformanceEntry[]>([]);
  const [diag, setDiag] = useState<DiagnosticEntry[]>([]);
  const [diagFilter, setDiagFilter] = useState("all");
  const [busy, setBusy] = useState(false);

  const load = async (statusFilter = diagFilter) => {
    try {
      const [lRes, pRes, dRes] = await Promise.all([
        hubApi.listLimits(),
        hubApi.getPerformance(),
        hubApi.getDiagnostics(statusFilter),
      ]);
      setLimits(lRes.data);
      setPerf(pRes.data);
      setDiag(dRes.data);
    } catch (e) {
      notify(`Lỗi tải monitoring: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const avg = (fn: (x: PerformanceEntry) => number) => {
    if (perf.length === 0) return 0;
    return Math.round(perf.reduce((acc, item) => acc + fn(item), 0) / perf.length);
  };

  const refreshLimits = async () => {
    setBusy(true);
    try {
      const res = await hubApi.refreshLimits("gemini");
      setLimits(res.data);
      notify("Đã cập nhật hạn mức Gemini.");
    } catch (e) {
      notify(`Lỗi kiểm tra hạn mức: ${(e as Error).message}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="page-container">
      <div className="between">
        <div>
          <h1 className="page-title">Monitoring</h1>
          <p className="page-desc">
            Theo dõi hạn mức, phân rã độ trễ thực tế (`performance.jsonl`) và bản ghi chẩn đoán parse
            (`rp_...`).
          </p>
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
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between">
            <strong>Hạn mức các profile</strong>
            <button className="btn primary" disabled={busy} onClick={() => void refreshLimits()}>
              <RefreshCw size={13} /> {busy ? "Đang kiểm tra..." : "Kiểm tra lại Gemini"}
            </button>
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
                      <span className={`badge ${l.status === "ok" ? "ready" : "cooldown"}`}>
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
      )}

      {tab === "performance" && (
        <>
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
          <div className="between">
            <strong>Bản ghi parse gần đây</strong>
            <select
              className="select"
              value={diagFilter}
              onChange={(e) => {
                const next = e.target.value;
                setDiagFilter(next);
                void load(next);
              }}
            >
              <option value="all">Tất cả trạng thái</option>
              <option value="ok">OK</option>
              <option value="protocol_error">Protocol Error</option>
            </select>
          </div>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>ID</th>
                  <th>Trạng thái</th>
                  <th>Error Code</th>
                  <th>Preview</th>
                </tr>
              </thead>
              <tbody>
                {diag.map((d) => (
                  <tr key={d.id}>
                    <td className="mono">{d.id.slice(0, 14)}</td>
                    <td>
                      <span className={`badge ${d.status === "ok" ? "ready" : "error"}`}>
                        {d.status}
                      </span>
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
