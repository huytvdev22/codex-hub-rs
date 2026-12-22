import { useEffect, useMemo, useRef, useState } from "react";
import { Brain, Check, ChevronDown, Search } from "lucide-react";
import { ModelItem } from "../lib/api";
import { useI18n } from "../lib/i18n";

export interface ThinkingOption {
  value: string;
  labelVi: string;
  labelEn: string;
  descVi: string;
  descEn: string;
}

export const THINKING_OPTIONS: ThinkingOption[] = [
  {
    value: "",
    labelVi: "Mặc định",
    labelEn: "Default",
    descVi: "Theo cấu hình gốc của model",
    descEn: "Use model default reasoning",
  },
  {
    value: "low",
    labelVi: "Low",
    labelEn: "Low",
    descVi: "Nhanh, trả lời ngắn gọn",
    descEn: "Fast, concise response",
  },
  {
    value: "medium",
    labelVi: "Medium",
    labelEn: "Medium",
    descVi: "Cân bằng tốc độ và độ sâu",
    descEn: "Balanced speed and depth",
  },
  {
    value: "high",
    labelVi: "High",
    labelEn: "High",
    descVi: "Suy luận sâu, phân tích kỹ",
    descEn: "Deep step-by-step reasoning",
  },
  {
    value: "xhigh",
    labelVi: "XHigh",
    labelEn: "XHigh",
    descVi: "Suy luận tối đa cho bài khó",
    descEn: "Maximum depth for hard tasks",
  },
];

function formatProviderTitle(raw: string): string {
  const k = raw.trim().toLowerCase();
  if (k.includes("gemini")) return "Gemini";
  if (k.includes("chatgpt") || k.includes("openai")) return "ChatGPT";
  if (k.includes("claude") || k.includes("anthropic")) return "Claude";
  if (k.includes("ai-studio") || k.includes("aistudio")) return "AI Studio";
  if (k.includes("duck")) return "Duck.ai";
  if (k.includes("m365") || k.includes("copilot")) return "M365 Copilot";
  return raw || "Other";
}

function providerOfModel(m: ModelItem): string {
  if (m.owned_by && m.owned_by.trim()) return formatProviderTitle(m.owned_by);
  const slash = m.id.indexOf("/");
  if (slash > 0) return formatProviderTitle(m.id.slice(0, slash));
  return "Other";
}

function shortModelLabel(selectedModel: string, current?: ModelItem): string {
  if (current?.display_name) return current.display_name;
  return selectedModel || "gemini/auto";
}

export function ModelThinkingPicker({
  models,
  selectedModel,
  selectedEffort,
  openPopover,
  onOpenChange,
  onSelectModel,
  onSelectEffort,
}: {
  models: ModelItem[];
  selectedModel: string;
  selectedEffort: string;
  openPopover: "model" | "thinking" | null;
  onOpenChange: (next: "model" | "thinking" | null) => void;
  onSelectModel: (modelId: string) => void;
  onSelectEffort: (effort: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [query, setQuery] = useState("");
  const containerRef = useRef<HTMLDivElement | null>(null);
  const searchRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (openPopover !== "model" && openPopover !== "thinking") return;
    if (openPopover === "model") {
      setQuery("");
      window.setTimeout(() => searchRef.current?.focus(), 20);
    }
    const onDocDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        onOpenChange(null);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onOpenChange(null);
    };
    document.addEventListener("mousedown", onDocDown);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDocDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [openPopover, onOpenChange]);

  const enabledModels = useMemo(() => {
    const list = models.filter((m) => m.enabled);
    if (selectedModel && !list.some((m) => m.id === selectedModel)) {
      list.unshift({
        id: selectedModel,
        owned_by: selectedModel.split("/")[0] || "Other",
        display_name: selectedModel,
        priority: 0,
        supports_reasoning: true,
        enabled: true,
      });
    }
    return list;
  }, [models, selectedModel]);

  const currentModel = useMemo(
    () => models.find((m) => m.id === selectedModel),
    [models, selectedModel],
  );
  const reasoningUnsupported =
    Boolean(currentModel) && currentModel?.supports_reasoning === false;

  const grouped = useMemo(() => {
    const q = query.trim().toLowerCase();
    const map = new Map<string, ModelItem[]>();
    for (const m of enabledModels) {
      if (
        q &&
        !m.id.toLowerCase().includes(q) &&
        !m.display_name.toLowerCase().includes(q) &&
        !providerOfModel(m).toLowerCase().includes(q)
      ) {
        continue;
      }
      const group = providerOfModel(m);
      const bucket = map.get(group) ?? [];
      bucket.push(m);
      map.set(group, bucket);
    }
    return Array.from(map.entries());
  }, [enabledModels, query]);

  const currentEffort =
    THINKING_OPTIONS.find((opt) => opt.value === selectedEffort) ?? THINKING_OPTIONS[0];
  const isOpen = openPopover === "model" || openPopover === "thinking";
  const showEffortTag = Boolean(selectedEffort) && !reasoningUnsupported;

  return (
    <div ref={containerRef} className="picker-wrap">
      <div className="picker-anchor">
        <button
          type="button"
          className={`composer-ghost-btn model-btn ${isOpen ? "active" : ""}`}
          onClick={() => onOpenChange(isOpen ? null : "model")}
          title={
            reasoningUnsupported
              ? `${selectedModel} · ${t("assistant.chat.thinkingUnsupported")}`
              : `${selectedModel} · ${t("assistant.reasoningEffort")}: ${
                  isVi ? currentEffort.labelVi : currentEffort.labelEn
                }`
          }
          aria-expanded={isOpen}
          aria-haspopup="dialog"
        >
          <span className="composer-ghost-label">
            {shortModelLabel(selectedModel, currentModel)}
          </span>
          {showEffortTag && (
            <span className="composer-effort-tag">
              {isVi ? currentEffort.labelVi : currentEffort.labelEn}
            </span>
          )}
          <ChevronDown size={12} className="composer-chevron" />
        </button>

        {isOpen && (
          <div
            className="picker-popover model-unified"
            role="dialog"
            aria-label={isVi ? "Chọn model và mức độ suy luận" : "Select model and thinking effort"}
          >
            {/* Tầng trên: Mức độ suy luận (Thinking) */}
            <div className="picker-effort-section">
              <div className="picker-group-label picker-label-with-icon">
                <Brain size={11} />
                <span>{t("assistant.chat.thinkingTitle")}</span>
              </div>
              {reasoningUnsupported && (
                <div className="picker-warn">{t("assistant.chat.thinkingUnsupported")}</div>
              )}
              <div className="picker-effort-pills" role="group" aria-label={t("assistant.reasoningEffort")}>
                {THINKING_OPTIONS.map((opt) => {
                  const active = opt.value === selectedEffort;
                  return (
                    <button
                      key={opt.value || "default"}
                      type="button"
                      className={`picker-effort-pill ${active ? "active" : ""} ${
                        reasoningUnsupported ? "dim" : ""
                      }`}
                      title={isVi ? opt.descVi : opt.descEn}
                      onClick={() => onSelectEffort(opt.value)}
                    >
                      {isVi ? opt.labelVi : opt.labelEn}
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="picker-divider" />

            {/* Tầng dưới: Tìm kiếm và danh sách Model */}
            <div className="picker-search-wrap">
              <Search size={12} className="picker-search-icon" />
              <input
                ref={searchRef}
                className="input picker-search-input"
                placeholder={t("assistant.chat.modelSearch")}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
              />
            </div>
            <div className="picker-list">
              {grouped.length === 0 ? (
                <div className="chat-empty-hint">{t("assistant.chat.modelEmpty")}</div>
              ) : (
                grouped.map(([group, list]) => (
                  <div key={group} className="picker-group">
                    <div className="picker-group-label">{group}</div>
                    {list.map((m) => {
                      const active = m.id === selectedModel;
                      return (
                        <button
                          key={m.id}
                          type="button"
                          className={`picker-item ${active ? "active" : ""}`}
                          onClick={() => {
                            onSelectModel(m.id);
                            onOpenChange(null);
                          }}
                        >
                          <div className="picker-item-main">
                            <div className="picker-item-title">
                              <span>{m.display_name || m.id}</span>
                              {m.supports_reasoning && (
                                <span className="picker-reasoning-badge">Thinking</span>
                              )}
                            </div>
                            <div className="mono picker-item-sub">{m.id}</div>
                          </div>
                          {active && <Check size={14} className="picker-check" />}
                        </button>
                      );
                    })}
                  </div>
                ))
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
