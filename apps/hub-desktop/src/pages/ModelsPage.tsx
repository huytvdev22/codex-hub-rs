import { useEffect, useState } from "react";
import { RefreshCw, RotateCcw } from "lucide-react";
import { hubApi, ModelItem } from "../lib/api";

export function ModelsPage({ notify }: { notify: (msg: string) => void }) {
  const [models, setModels] = useState<ModelItem[]>([]);
  const [busy, setBusy] = useState(false);

  const load = async () => {
    try {
      const res = await hubApi.listModels();
      setModels(res.data);
    } catch (e) {
      notify(`Lỗi tải models: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const handleRefresh = async () => {
    setBusy(true);
    try {
      const res = await hubApi.refreshModels("gemini");
      setModels(res.data);
      notify("Đã quét lại danh sách model thực tế từ Gemini.");
    } catch (e) {
      notify(`Lỗi refresh models: ${(e as Error).message}`);
    } finally {
      setBusy(false);
    }
  };

  const handleReset = async () => {
    try {
      const res = await hubApi.resetModels();
      setModels(res.data);
      notify("Đã đặt lại catalog model về mặc định.");
    } catch (e) {
      notify(`Lỗi reset: ${(e as Error).message}`);
    }
  };

  const handleOverride = async (id: string, enabled: boolean, reasoningOverride?: string) => {
    try {
      await hubApi.overrideModel(id, enabled, reasoningOverride ?? "");
      await load();
      notify(`Đã cập nhật ${id}`);
    } catch (e) {
      notify(`Lỗi cập nhật model: ${(e as Error).message}`);
    }
  };

  return (
    <div className="page-container">
      <div className="between">
        <div>
          <h1 className="page-title">Models</h1>
          <p className="page-desc">
            Luôn ưu tiên <code>gemini/auto</code> ở đầu danh sách (<code>priority: 0</code>). Có thể
            bật/tắt từng model hoặc override reasoning level.
          </p>
        </div>
        <div className="row">
          <button className="btn" onClick={() => void handleReset()}>
            <RotateCcw size={14} /> Reset
          </button>
          <button className="btn primary" disabled={busy} onClick={() => void handleRefresh()}>
            <RefreshCw size={14} /> {busy ? "Đang quét..." : "Fetch từ Gemini"}
          </button>
        </div>
      </div>

      <div className="card table-wrap">
        <table className="table">
          <thead>
            <tr>
              <th>Model ID</th>
              <th>Tên hiển thị</th>
              <th>Priority</th>
              <th>Reasoning Override</th>
              <th>Trạng thái</th>
            </tr>
          </thead>
          <tbody>
            {models.map((m) => (
              <tr key={m.id}>
                <td className="mono">{m.id}</td>
                <td>{m.display_name}</td>
                <td className="mono">{m.priority}</td>
                <td>
                  <select
                    className="select"
                    value={m.reasoning_override ?? ""}
                    onChange={(e) => void handleOverride(m.id, m.enabled, e.target.value)}
                  >
                    <option value="">Mặc định</option>
                    <option value="low">Low / Fast</option>
                    <option value="medium">Medium</option>
                    <option value="high">High</option>
                  </select>
                </td>
                <td>
                  <button
                    className={`btn ${m.enabled ? "primary" : ""}`}
                    onClick={() => void handleOverride(m.id, !m.enabled, m.reasoning_override ?? "")}
                  >
                    {m.enabled ? "Bật" : "Tắt"}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
