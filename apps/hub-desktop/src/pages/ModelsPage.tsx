import { useEffect, useMemo, useState } from "react";
import { RefreshCw, RotateCcw, Search, X } from "lucide-react";
import { PaginationBar } from "../components/PaginationBar";
import { hubApi, ModelItem } from "../lib/api";
import { useI18n } from "../lib/i18n";

const ALL_PROVIDERS = "all";

const PROVIDER_OPTIONS = [
  { id: "gemini", label: "Gemini" },
  { id: "chatgpt", label: "ChatGPT" },
  { id: "claude", label: "Claude" },
  { id: "ai-studio", label: "AI Studio" },
  { id: "duck-ai", label: "Duck.ai" },
  { id: "m365-copilot", label: "M365" },
];

const PROVIDER_FULL_LABEL: Record<string, string> = {
  gemini: "Google Gemini",
  chatgpt: "ChatGPT Web",
  claude: "Claude Web",
  "ai-studio": "Google AI Studio",
  "duck-ai": "Duck.ai",
  "m365-copilot": "M365 Copilot",
};

function getModelProvider(model: ModelItem): string {
  const owned = model.owned_by?.trim().toLowerCase();
  if (owned) return owned;
  const slashIdx = model.id.indexOf("/");
  return slashIdx > 0 ? model.id.slice(0, slashIdx).toLowerCase() : "";
}

export function ModelsPage({
  notify,
  embedded = false,
}: {
  notify: (msg: string) => void;
  embedded?: boolean;
}) {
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
      return (
        m.id.toLowerCase().includes(q) ||
        m.display_name.toLowerCase().includes(q) ||
        getModelProvider(m).toLowerCase().includes(q)
      );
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
  const selectedProviderLabel = PROVIDER_FULL_LABEL[selectedProvider] ?? selectedProvider;
  const enabledProviderCount = PROVIDER_OPTIONS.filter(
    (p) => providerEnabled[p.id] ?? true,
  ).length;

  return (
    <div className={embedded ? "settings-embedded-body" : "page-container"}>
      {!embedded && (
        <div className="between">
          <div style={{ minInlineSize: 0 }}>
            <h1 id="models-page-title" className="page-title">
              {t("models.title")}
            </h1>
            <p className="page-desc">{t("models.desc")}</p>
          </div>
          <button type="button" className="btn" onClick={() => void handleReset()}>
            <RotateCcw size={14} /> {t("models.reset")}
          </button>
        </div>
      )}

      {/* Hàng 1: Thanh Provider Pills ngang */}
      <div className="models-provider-pills" role="tablist" aria-label="Providers">
        <button
          type="button"
          role="tab"
          aria-selected={isAllProviders}
          className={`models-pill-btn ${isAllProviders ? "active" : ""}`}
          onClick={() => {
            setSelectedProvider(ALL_PROVIDERS);
            setPage(1);
          }}
        >
          <span>{isVi ? "Tất cả" : "All"}</span>
          <span className="models-pill-count">{models.length}</span>
        </button>
        {PROVIDER_OPTIONS.map((p) => {
          const active = selectedProvider === p.id;
          const isOn = providerEnabled[p.id] ?? true;
          return (
            <button
              key={p.id}
              type="button"
              role="tab"
              aria-selected={active}
              className={`models-pill-btn ${active ? "active" : ""} ${!isOn ? "dim" : ""}`}
              onClick={() => {
                setSelectedProvider(p.id);
                setPage(1);
              }}
            >
              <span>{p.label}</span>
              <span className="models-pill-count">{modelCountByProvider[p.id] ?? 0}</span>
            </button>
          );
        })}
      </div>

      {/* Hàng 2: Tìm kiếm + điều khiển Provider + Reset */}
      <div className="models-subbar">
        <div className="models-search-wrap">
          <Search size={13} className="models-search-icon" />
          <input
            className="input models-search-input"
            placeholder={isVi ? "Tìm model theo tên hoặc ID..." : "Search model by name or ID..."}
            value={searchQuery}
            onChange={(e) => {
              setSearchQuery(e.target.value);
              setPage(1);
            }}
          />
          {searchQuery && (
            <button
              type="button"
              className="settings-search-clear"
              aria-label="Clear"
              onClick={() => {
                setSearchQuery("");
                setPage(1);
              }}
            >
              <X size={12} />
            </button>
          )}
        </div>

        <div className="models-subbar-actions">
          {isAllProviders ? (
            <span className="badge neutral">
              {t("models.providersActiveCount")
                .replace("{on}", String(enabledProviderCount))
                .replace("{total}", String(PROVIDER_OPTIONS.length))}
            </span>
          ) : (
            <>
              <label className="models-provider-toggle">
                <span>{isSelectedOn ? t("models.providerOn") : t("models.providerOff")}</span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={isSelectedOn}
                  aria-label={`${selectedProviderLabel} toggle`}
                  className={`ui-switch ${isSelectedOn ? "checked" : ""}`}
                  onClick={() => void handleToggleProvider()}
                >
                  <span className="ui-switch-thumb" />
                </button>
              </label>
              <button
                type="button"
                className="btn"
                disabled={busy}
                onClick={() => void handleRefresh()}
              >
                <RefreshCw size={13} />
                <span>{busy ? t("models.scanning") : t("models.fetch")}</span>
              </button>
            </>
          )}

          {embedded && (
            <button
              type="button"
              className="btn"
              title={t("models.reset")}
              onClick={() => void handleReset()}
            >
              <RotateCcw size={13} />
              <span>{t("models.reset")}</span>
            </button>
          )}
        </div>
      </div>

      {/* Danh sách Model dạng Flat Divider Rows */}
      <div className="model-flat-list" role="list">
        {filteredModels.length === 0 ? (
          <div className="model-flat-empty">
            {isAllProviders
              ? t("models.emptyAll")
              : t("models.emptyProvider").replace(/\{p\}/g, selectedProviderLabel)}
          </div>
        ) : (
          pagedModels.map((m) => {
            const prov = getModelProvider(m);
            const provOn = providerEnabled[prov] ?? true;
            return (
              <div
                key={m.id}
                role="listitem"
                className={`model-flat-row ${!provOn || !m.enabled ? "is-dim" : ""}`}
              >
                <div className="model-flat-info">
                  <div className="model-flat-title-line">
                    <span className="model-flat-name">{m.display_name || m.id}</span>
                    {m.supports_reasoning && (
                      <span className="picker-reasoning-badge">Thinking</span>
                    )}
                    {m.supported_profiles && m.supported_profiles.length > 0 && (
                      <span
                        className="badge neutral"
                        style={{ fontSize: 10 }}
                        title={m.supported_profiles.join(", ")}
                      >
                        {m.supported_profiles.length} profile
                      </span>
                    )}
                    {isAllProviders && (
                      <span className="badge neutral" style={{ fontSize: 10 }}>
                        {prov}
                      </span>
                    )}
                    {!provOn && <span className="badge paused">{t("models.providerOff")}</span>}
                  </div>
                  <div className="mono model-flat-id">{m.id}</div>
                </div>

                <div className="model-flat-controls">
                  <select
                    className="select model-flat-effort"
                    aria-label={`${m.id} reasoning effort`}
                    disabled={!m.supports_reasoning}
                    value={m.reasoning_override ?? ""}
                    onChange={(e) => void handleOverride(m.id, m.enabled, e.target.value)}
                  >
                    <option value="">{t("models.effortDefault")}</option>
                    {((m.supported_reasoning_levels && m.supported_reasoning_levels.length > 0
                      ? m.supported_reasoning_levels
                      : prov.toLowerCase().includes("claude")
                        ? ["low", "medium", "high", "xhigh"]
                        : prov.toLowerCase().includes("m365")
                          ? ["low", "high"]
                          : ["low", "medium", "high"]
                    )).map((lvl) => (
                      <option key={lvl} value={lvl}>
                        {lvl === "low"
                          ? t("models.effortLow")
                          : lvl === "medium"
                            ? t("models.effortMedium")
                            : lvl === "high"
                              ? t("models.effortHigh")
                              : lvl === "xhigh"
                                ? "XHigh"
                                : lvl}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={m.enabled}
                    aria-label={`${m.display_name || m.id} enabled`}
                    className={`ui-switch ${m.enabled ? "checked" : ""}`}
                    onClick={() =>
                      void handleOverride(m.id, !m.enabled, m.reasoning_override ?? "")
                    }
                  >
                    <span className="ui-switch-thumb" />
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>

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
  );
}
