import { useEffect, useState } from "react";
import { RefreshCw, RotateCcw } from "lucide-react";
import { hubApi, ModelItem } from "../lib/api";
import { useI18n } from "../lib/i18n";

const PROVIDER_OPTIONS = [
  { id: "gemini", label: "Google Gemini" },
  { id: "chatgpt", label: "ChatGPT Web" },
  { id: "claude", label: "Claude Web" },
  { id: "ai-studio", label: "Google AI Studio" },
  { id: "duck-ai", label: "Duck.ai" },
  { id: "m365-copilot", label: "M365 Copilot" },
];

export function ModelsPage({ notify }: { notify: (msg: string) => void }) {
  const { t } = useI18n();
  const [models, setModels] = useState<ModelItem[]>([]);
  const [selectedProvider, setSelectedProvider] = useState("gemini");
  const [providerEnabled, setProviderEnabled] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState(false);

  const applyCatalogResponse = (res: {
    data: ModelItem[];
    providerEnabled?: Record<string, boolean>;
  }) => {
    setModels(res.data);
    if (res.providerEnabled) {
      setProviderEnabled(res.providerEnabled);
    }
  };

  const load = async () => {
    try {
      const res = await hubApi.listModels();
      applyCatalogResponse(res);
    } catch (e) {
      notify(t("models.loadErr").replace("{e}", (e as Error).message));
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const handleRefresh = async () => {
    setBusy(true);
    try {
      const res = await hubApi.refreshModels(selectedProvider);
      applyCatalogResponse(res);
      notify(t("models.refreshOk").replace("{p}", selectedProvider));
    } catch (e) {
      notify(
        t("models.refreshErr")
          .replace("{p}", selectedProvider)
          .replace("{e}", (e as Error).message),
      );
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
      notify(t(next ? "models.toggleOkOn" : "models.toggleOkOff").replace("{p}", selectedProvider));
    } catch (e) {
      notify(t("models.toggleErr").replace("{e}", (e as Error).message));
    }
  };

  const handleReset = async () => {
    try {
      const res = await hubApi.resetModels();
      applyCatalogResponse(res);
      notify(t("models.resetOk"));
    } catch (e) {
      notify(t("models.resetErr").replace("{e}", (e as Error).message));
    }
  };

  const handleOverride = async (id: string, enabled: boolean, reasoningOverride?: string) => {
    try {
      await hubApi.overrideModel(id, enabled, reasoningOverride ?? "");
      await load();
      notify(t("models.overrideOk").replace("{id}", id));
    } catch (e) {
      notify(t("models.overrideErr").replace("{e}", (e as Error).message));
    }
  };

  const isSelectedOn = providerEnabled[selectedProvider] ?? true;

  return (
    <div className="page-container">
      <div className="between" style={{ flexWrap: "wrap", gap: 10 }}>
        <div>
          <h1 className="page-title">{t("models.title")}</h1>
          <p className="page-desc">{t("models.desc")}</p>
        </div>
        <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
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
          <span className={`badge ${isSelectedOn ? "ready" : "paused"}`}>
            {isSelectedOn ? t("models.providerOn") : t("models.providerOff")}
          </span>
          <button className="btn" onClick={() => void handleToggleProvider()}>
            {isSelectedOn ? t("models.disableProvider") : t("models.enableProvider")}
          </button>
          <button className="btn" onClick={() => void handleReset()}>
            <RotateCcw size={14} /> {t("models.reset")}
          </button>
          <button className="btn primary" disabled={busy} onClick={() => void handleRefresh()}>
            <RefreshCw size={14} />{" "}
            {busy ? t("models.scanning") : t("models.fetch").replace("{p}", selectedProvider)}
          </button>
        </div>
      </div>

      <div className="card table-wrap">
        <table className="table">
          <thead>
            <tr>
              <th>{t("models.colId")}</th>
              <th>{t("models.colName")}</th>
              <th>{t("models.colPriority")}</th>
              <th>{t("models.colReasoning")}</th>
              <th>{t("models.colStatus")}</th>
            </tr>
          </thead>
          <tbody>
            {models.map((m) => {
              const provOn = providerEnabled[m.owned_by] ?? true;
              return (
                <tr key={m.id} style={provOn ? undefined : { opacity: 0.52 }}>
                  <td className="mono">{m.id}</td>
                  <td>
                    {m.display_name}
                    {!provOn && (
                      <span className="badge paused" style={{ marginLeft: 8 }}>
                        {t("models.providerOff")}
                      </span>
                    )}
                  </td>
                  <td className="mono">{m.priority}</td>
                  <td>
                    <select
                      className="select"
                      value={m.reasoning_override ?? ""}
                      onChange={(e) => void handleOverride(m.id, m.enabled, e.target.value)}
                    >
                      <option value="">{t("models.effortDefault")}</option>
                      <option value="low">{t("models.effortLow")}</option>
                      <option value="medium">{t("models.effortMedium")}</option>
                      <option value="high">{t("models.effortHigh")}</option>
                    </select>
                  </td>
                  <td>
                    <button
                      className={`btn ${m.enabled ? "primary" : ""}`}
                      onClick={() =>
                        void handleOverride(m.id, !m.enabled, m.reasoning_override ?? "")
                      }
                    >
                      {m.enabled ? t("models.on") : t("models.off")}
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </div>
  );
}
