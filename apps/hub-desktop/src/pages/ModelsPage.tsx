import { useEffect, useMemo, useState } from "react";
import { RefreshCw, RotateCcw, Search } from "lucide-react";
import { PaginationBar } from "../components/PaginationBar";
import { hubApi, ModelItem } from "../lib/api";
import { useI18n } from "../lib/i18n";

const ALL_PROVIDERS = "all";

const PROVIDER_OPTIONS = [
  { id: "gemini", label: "Google Gemini" },
  { id: "chatgpt", label: "ChatGPT Web" },
  { id: "claude", label: "Claude Web" },
  { id: "ai-studio", label: "Google AI Studio" },
  { id: "duck-ai", label: "Duck.ai" },
  { id: "m365-copilot", label: "M365 Copilot" },
];

function getModelProvider(model: ModelItem): string {
  const owned = model.owned_by?.trim().toLowerCase();
  if (owned) return owned;
  const slashIdx = model.id.indexOf("/");
  return slashIdx > 0 ? model.id.slice(0, slashIdx).toLowerCase() : "";
}

export function ModelsPage({ notify }: { notify: (msg: string) => void }) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [models, setModels] = useState<ModelItem[]>([]);
  const [selectedProvider, setSelectedProvider] = useState(ALL_PROVIDERS);
  const [searchQuery, setSearchQuery] = useState("");
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(15);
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

  const isAllProviders = selectedProvider === ALL_PROVIDERS;

  const modelCountByProvider = useMemo(() => {
    const counts: Record<string, number> = {};
    for (const m of models) {
      const p = getModelProvider(m);
      counts[p] = (counts[p] ?? 0) + 1;
    }
    return counts;
  }, [models]);

  const filteredModels = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return models.filter((m) => {
      if (!isAllProviders && getModelProvider(m) !== selectedProvider) return false;
      if (!q) return true;
      return m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q);
    });
  }, [isAllProviders, models, selectedProvider, searchQuery]);

  const pagedModels = useMemo(() => {
    const start = (page - 1) * pageSize;
    return filteredModels.slice(start, start + pageSize);
  }, [filteredModels, page, pageSize]);

  const handleRefresh = async () => {
    if (isAllProviders) return;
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
    if (isAllProviders) return;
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
  const selectedProviderLabel =
    PROVIDER_OPTIONS.find((p) => p.id === selectedProvider)?.label ?? selectedProvider;
  const enabledProviderCount = PROVIDER_OPTIONS.filter(
    (p) => providerEnabled[p.id] ?? true,
  ).length;

  return (
    <div className="page-container">
      <div className="between">
        <div style={{ minInlineSize: 0 }}>
          <h1 id="models-page-title" className="page-title">
            {t("models.title")}
          </h1>
          <p className="page-desc">{t("models.desc")}</p>
        </div>
        <div className="row" style={{ gap: 8 }}>
          <button className="btn" onClick={() => void handleReset()}>
            <RotateCcw size={14} /> {t("models.reset")}
          </button>
        </div>
      </div>

      <div className="card models-toolbar" style={{ padding: "10px 14px" }}>
        <div className="models-toolbar-left">
          <select
            className="select models-provider-select"
            value={selectedProvider}
            onChange={(e) => {
              setSelectedProvider(e.target.value);
              setPage(1);
            }}
          >
            <option value={ALL_PROVIDERS}>
              {t("models.allProviders")} ({models.length})
            </option>
            {PROVIDER_OPTIONS.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label} ({modelCountByProvider[p.id] ?? 0})
              </option>
            ))}
          </select>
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
              style={{ paddingLeft: 28, width: 210 }}
              placeholder={isVi ? "Tìm model..." : "Search models..."}
              value={searchQuery}
              onChange={(e) => {
                setSearchQuery(e.target.value);
                setPage(1);
              }}
            />
          </div>
          <span
            className={`badge ${
              isAllProviders ? "neutral" : isSelectedOn ? "ready" : "paused"
            }`}
            style={{ minInlineSize: 120, justifyContent: "center" }}
          >
            {isAllProviders
              ? t("models.providersActiveCount")
                  .replace("{on}", String(enabledProviderCount))
                  .replace("{total}", String(PROVIDER_OPTIONS.length))
              : isSelectedOn
                ? t("models.providerOn")
                : t("models.providerOff")}
          </span>
        </div>

        <div className="models-toolbar-actions">
          <button
            className="btn"
            style={{ minInlineSize: 112, justifyContent: "center" }}
            disabled={isAllProviders}
            title={isAllProviders ? t("models.selectProviderHint") : undefined}
            onClick={() => void handleToggleProvider()}
          >
            {!isAllProviders && !isSelectedOn
              ? t("models.enableProvider")
              : t("models.disableProvider")}
          </button>
          <button
            className="btn primary"
            style={{ minInlineSize: 140, justifyContent: "center" }}
            disabled={isAllProviders || busy}
            title={
              isAllProviders
                ? t("models.selectProviderHint")
                : `${t("models.fetch")} (${selectedProviderLabel})`
            }
            onClick={() => void handleRefresh()}
          >
            <RefreshCw size={14} /> {busy ? t("models.scanning") : t("models.fetch")}
          </button>
        </div>
      </div>

      <div
        className="card table-wrap"
        tabIndex={0}
        role="region"
        aria-labelledby="models-page-title"
      >
        <table className="table models-table">
          <colgroup>
            <col style={{ width: "28%" }} />
            <col />
            <col style={{ width: "96px" }} />
            <col style={{ width: "180px" }} />
            <col style={{ width: "110px" }} />
          </colgroup>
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
            {filteredModels.length === 0 ? (
              <tr>
                <td
                  colSpan={5}
                  style={{
                    textAlign: "center",
                    padding: "24px 12px",
                    color: "var(--color-text-tertiary)",
                  }}
                >
                  {isAllProviders
                    ? t("models.emptyAll")
                    : t("models.emptyProvider").replace(/\{p\}/g, selectedProviderLabel)}
                </td>
              </tr>
            ) : (
              pagedModels.map((m) => {
                const provOn = providerEnabled[getModelProvider(m)] ?? true;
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
                        className="select models-effort-select"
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
                        className={`btn models-status-btn ${m.enabled ? "primary" : ""}`}
                        onClick={() =>
                          void handleOverride(m.id, !m.enabled, m.reasoning_override ?? "")
                        }
                      >
                        {m.enabled ? t("models.on") : t("models.off")}
                      </button>
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
        <PaginationBar
          totalItems={filteredModels.length}
          page={page}
          pageSize={pageSize}
          pageSizeOptions={[15, 30, 50]}
          onPageChange={setPage}
          onPageSizeChange={(nextSize) => {
            setPageSize(nextSize);
            setPage(1);
          }}
          isVi={isVi}
        />
      </div>
    </div>
  );
}
