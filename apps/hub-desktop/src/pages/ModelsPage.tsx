import { useEffect, useState } from "react";
import { RefreshCw, RotateCcw } from "lucide-react";
import { hubApi, ModelItem } from "../lib/api";

const PROVIDER_OPTIONS = [
  { id: "gemini", label: "Google Gemini" },
  { id: "chatgpt", label: "ChatGPT Web" },
  { id: "claude", label: "Claude Web" },
  { id: "ai-studio", label: "Google AI Studio" },
  { id: "duck-ai", label: "Duck.ai" },
  { id: "m365-copilot", label: "M365 Copilot" },
];

export function ModelsPage({ notify }: { notify: (msg: string) => void }) {
  const [models, setModels] = useState<ModelItem[]>([]);
  const [selectedProvider, setSelectedProvider] = useState("gemini");
  const [providerEnabled, setProviderEnabled] = useState<Record<string, boolean>>({
    gemini: true,
    chatgpt: true,
    claude: true,
    "ai-studio": true,
    "duck-ai": true,
    "m365-copilot": true,
  });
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
      const res = await hubApi.refreshModels(selectedProvider);
      setModels(res.data);
      notify(`Đã quét lại danh sách model thực tế từ ${selectedProvider}.`);
    } catch (e) {
      notify(`Lỗi refresh models (${selectedProvider}): ${(e as Error).message}`);
    } finally {
      setBusy(false);
    }
  };

  const handleToggleProvider = async () => {
    const next = !(providerEnabled[selectedProvider] ?? true);
    try {
      await hubApi.toggleProvider(selectedProvider, next);
      setProviderEnabled((prev) => ({ ...prev, [selectedProvider]: next }));
      await load();
      notify(`Đã ${next ? "bật" : "tắt"} provider ${selectedProvider}.`);
    } catch (e) {
      notify(`Lỗi bật/tắt provider: ${(e as Error).message}`);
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

  const isSelectedOn = providerEnabled[selectedProvider] ?? true;

  return (
    <div className="page-container">
      <div className="between">
        <div>
          <h1 className="page-title">Models</h1>
          <p className="page-desc">
            Luôn ưu tiên <code>gemini/auto</code> ở đầu danh sách (<code>priority: 0</code>) và hỗ trợ
            đủ 6 Web AI providers. Có thể bật/tắt từng provider, model hoặc override reasoning level.
          </p>
        </div>
        <div className="row">
          <select
            className="select"
            value={selectedProvider}
            onChange={(e) => setSelectedProvider(e.target.value)}
          >
            {PROVIDER_OPTIONS.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}
              </option>
            ))}
          </select>
          <button className="btn" onClick={() => void handleToggleProvider()}>
            {isSelectedOn ? "Tắt provider" : "Bật provider"}
          </button>
          <button className="btn" onClick={() => void handleReset()}>
            <RotateCcw size={14} /> Reset
          </button>
          <button className="btn primary" disabled={busy} onClick={() => void handleRefresh()}>
            <RefreshCw size={14} /> {busy ? "Đang quét..." : `Fetch ${selectedProvider}`}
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
