import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Check, ChevronDown, Search, Sparkles, X } from "lucide-react";
import { ModelItem } from "../lib/api";
import { useI18n } from "../lib/i18n";

export interface ThinkingOption {
  value: string;
  labelVi: string;
  labelEn: string;
  shortLabelVi: string;
  shortLabelEn: string;
  descVi: string;
  descEn: string;
}

export const THINKING_OPTIONS: ThinkingOption[] = [
  {
    value: "",
    labelVi: "Mặc định",
    labelEn: "Default",
    shortLabelVi: "Auto",
    shortLabelEn: "Auto",
    descVi: "Mặc định — Theo cấu hình gốc của model",
    descEn: "Default — Use model default reasoning",
  },
  {
    value: "low",
    labelVi: "Low",
    labelEn: "Low",
    shortLabelVi: "Low",
    shortLabelEn: "Low",
    descVi: "Nhanh, trả lời ngắn gọn",
    descEn: "Fast, concise response",
  },
  {
    value: "medium",
    labelVi: "Medium",
    labelEn: "Medium",
    shortLabelVi: "Med",
    shortLabelEn: "Med",
    descVi: "Cân bằng tốc độ và độ sâu",
    descEn: "Balanced speed and depth",
  },
  {
    value: "high",
    labelVi: "High",
    labelEn: "High",
    shortLabelVi: "High",
    shortLabelEn: "High",
    descVi: "Suy luận sâu, phân tích kỹ",
    descEn: "Deep step-by-step reasoning",
  },
  {
    value: "xhigh",
    labelVi: "XHigh",
    labelEn: "XHigh",
    shortLabelVi: "XHigh",
    shortLabelEn: "XHigh",
    descVi: "Suy luận tối đa cho bài khó",
    descEn: "Maximum depth for hard tasks",
  },
];

type ProviderKey =
  | "gemini"
  | "ai-studio"
  | "claude"
  | "chatgpt"
  | "duck-ai"
  | "m365"
  | "other";

function resolveProviderKey(raw: string): ProviderKey {
  const k = raw.trim().toLowerCase();
  if (k.includes("ai-studio") || k.includes("aistudio")) return "ai-studio";
  if (k.includes("gemini")) return "gemini";
  if (k.includes("claude") || k.includes("anthropic")) return "claude";
  if (k.includes("chatgpt") || k.includes("openai")) return "chatgpt";
  if (k.includes("duck")) return "duck-ai";
  if (k.includes("m365") || k.includes("copilot")) return "m365";
  return "other";
}

function providerKeyOfModel(m: ModelItem): ProviderKey {
  if (m.owned_by && m.owned_by.trim()) {
    const key = resolveProviderKey(m.owned_by);
    if (key !== "other") return key;
  }
  const slash = m.id.indexOf("/");
  if (slash > 0) {
    const key = resolveProviderKey(m.id.slice(0, slash));
    if (key !== "other") return key;
  }
  return resolveProviderKey(m.id);
}

function thinkingOptionsForModel(m: ModelItem): ThinkingOption[] {
  if (!m.supports_reasoning) return [];
  const pKey = providerKeyOfModel(m);
  const rawLevels =
    Array.isArray(m.supported_reasoning_levels) && m.supported_reasoning_levels.length > 0
      ? m.supported_reasoning_levels
      : pKey === "claude"
        ? ["low", "medium", "high", "xhigh"]
        : pKey === "m365"
          ? ["low", "high"]
          : ["low", "medium", "high"];
  const allowed = new Set(rawLevels.map((lvl) => lvl.trim().toLowerCase()));
  const filtered = THINKING_OPTIONS.filter((opt) => opt.value === "" || allowed.has(opt.value));
  if (pKey === "m365") {
    return filtered.map((opt) => {
      if (opt.value === "") {
        return {
          ...opt,
          shortLabelVi: "Auto",
          shortLabelEn: "Auto",
          descVi: "Tự động — Quyết định thời gian suy nghĩ",
          descEn: "Auto — Decides how long to think",
        };
      }
      if (opt.value === "low") {
        return {
          ...opt,
          shortLabelVi: "Nhanh",
          shortLabelEn: "Quick",
          descVi: "Phản hồi nhanh — Trả lời ngay lập tức",
          descEn: "Quick response — Answers right away",
        };
      }
      if (opt.value === "high") {
        return {
          ...opt,
          shortLabelVi: "Sâu",
          shortLabelEn: "Deeper",
          descVi: "Tư duy sâu — Suy nghĩ lâu hơn cho câu trả lời tốt hơn",
          descEn: "Think deeper — Thinks longer for better answers",
        };
      }
      return opt;
    });
  }
  if (pKey === "chatgpt") {
    const isFreeThinkToggle = allowed.size === 2 && allowed.has("low") && allowed.has("high");
    return filtered.map((opt) => {
      if (isFreeThinkToggle) {
        if (opt.value === "low") {
          return {
            ...opt,
            shortLabelVi: "Tắt Think",
            shortLabelEn: "Off",
            descVi: "Tắt Think — Trả lời nhanh",
            descEn: "Think Off — Fast response",
          };
        }
        if (opt.value === "high") {
          return {
            ...opt,
            shortLabelVi: "Bật Think",
            shortLabelEn: "On",
            descVi: "Bật Think — Suy luận sâu",
            descEn: "Think On — Deeper reasoning",
          };
        }
        return opt;
      }
      if (opt.value === "low") {
        return {
          ...opt,
          shortLabelVi: "Instant",
          shortLabelEn: "Instant",
          descVi: "Instant — Trả lời tức thì",
          descEn: "Instant — Immediate response",
        };
      }
      if (opt.value === "medium") {
        return {
          ...opt,
          shortLabelVi: "Med",
          shortLabelEn: "Med",
          descVi: "Cân bằng tốc độ và suy luận",
          descEn: "Balanced speed and reasoning",
        };
      }
      if (opt.value === "high") {
        return {
          ...opt,
          shortLabelVi: "High",
          shortLabelEn: "High",
          descVi: "Suy luận sâu, phân tích kỹ",
          descEn: "Deep step-by-step reasoning",
        };
      }
      if (opt.value === "xhigh") {
        return {
          ...opt,
          shortLabelVi: "XHigh",
          shortLabelEn: "XHigh",
          descVi: "Mức suy luận cao nhất trên ChatGPT",
          descEn: "Maximum reasoning effort on ChatGPT",
        };
      }
      return opt;
    });
  }
  return filtered;
}

function formatProviderTitle(key: ProviderKey, fallbackRaw: string): string {
  switch (key) {
    case "gemini":
      return "Gemini";
    case "ai-studio":
      return "AI Studio";
    case "claude":
      return "Claude";
    case "chatgpt":
      return "ChatGPT";
    case "duck-ai":
      return "Duck.ai";
    case "m365":
      return "M365 Copilot";
    default:
      return fallbackRaw || "Other";
  }
}

function providerLabelOfModel(m: ModelItem): string {
  const key = providerKeyOfModel(m);
  const raw = m.owned_by?.trim() || m.id.split("/")[0] || "Other";
  return formatProviderTitle(key, raw);
}

function shortModelLabel(selectedModel: string, current?: ModelItem): string {
  if (current?.display_name) return current.display_name;
  return selectedModel || "gemini/auto";
}

function ProviderMark({
  providerKey,
  size = 15,
}: {
  providerKey: ProviderKey;
  size?: number;
}) {
  const uid = useId().replace(/:/g, "");
  if (providerKey === "gemini") {
    const gradId = `gem-grad-${uid}`;
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 16 16"
        className="provider-mark-svg"
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={gradId} x1="2" y1="2" x2="14" y2="14" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#4f8cff" />
            <stop offset="52%" stopColor="#8b5cf6" />
            <stop offset="100%" stopColor="#ec4899" />
          </linearGradient>
        </defs>
        <path
          d="M8 1.2C8.35 4.95 11.05 7.65 14.8 8C11.05 8.35 8.35 11.05 8 14.8C7.65 11.05 4.95 8.35 1.2 8C4.95 7.65 7.65 4.95 8 1.2Z"
          fill={`url(#${gradId})`}
        />
      </svg>
    );
  }
  if (providerKey === "claude") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 16 16"
        className="provider-mark-svg"
        aria-hidden="true"
      >
        <g stroke="#d97757" strokeWidth="1.6" strokeLinecap="round">
          <line x1="8" y1="1.8" x2="8" y2="14.2" />
          <line x1="1.8" y1="8" x2="14.2" y2="8" />
          <line x1="3.6" y1="3.6" x2="12.4" y2="12.4" />
          <line x1="12.4" y1="3.6" x2="3.6" y2="12.4" />
        </g>
        <circle cx="8" cy="8" r="1.4" fill="#d97757" />
      </svg>
    );
  }
  if (providerKey === "chatgpt") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 16 16"
        className="provider-mark-svg"
        aria-hidden="true"
      >
        <circle cx="8" cy="8" r="5.6" fill="none" stroke="#10a37f" strokeWidth="1.4" />
        <path
          d="M5.7 9.3c.6 1.2 2.2 1.8 3.6 1.2 1-.4 1.6-1.4 1.6-2.5 0-1.5-1.2-2.7-2.8-2.7-1.1 0-2 .6-2.4 1.5"
          fill="none"
          stroke="#10a37f"
          strokeWidth="1.35"
          strokeLinecap="round"
        />
        <circle cx="8" cy="8" r="1" fill="#10a37f" />
      </svg>
    );
  }
  if (providerKey === "ai-studio") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 16 16"
        className="provider-mark-svg"
        aria-hidden="true"
      >
        <path
          d="M7.3 2.1C7.6 5.2 9.9 7.5 13 7.8C9.9 8.1 7.6 10.4 7.3 13.5C7 10.4 4.7 8.1 1.6 7.8C4.7 7.5 7 5.2 7.3 2.1Z"
          fill="#4285f4"
        />
        <circle cx="12.7" cy="3.1" r="1.45" fill="#93c5fd" />
      </svg>
    );
  }
  if (providerKey === "duck-ai") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 16 16"
        className="provider-mark-svg"
        aria-hidden="true"
      >
        <circle cx="8" cy="8" r="6.2" fill="#de5833" />
        <circle cx="7.4" cy="7.1" r="2.7" fill="#ffffff" />
        <path d="M9.6 7.8h2.6c0 .9-.7 1.5-1.6 1.5h-1z" fill="#fbbf24" />
        <circle cx="7.9" cy="6.6" r="0.7" fill="#1e293b" />
      </svg>
    );
  }
  if (providerKey === "m365") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 16 16"
        className="provider-mark-svg"
        aria-hidden="true"
      >
        <path
          d="M3.2 10.8C3.2 6.8 5.8 3.6 9.3 3.2C10.5 3.1 11.4 3.9 11.1 5.1C10.4 7.9 7.9 10.1 4.8 11.2C3.8 11.5 3.2 11.4 3.2 10.8Z"
          fill="#2563eb"
        />
        <path
          d="M12.8 5.4C12.8 9.2 10.3 12.2 6.9 12.7C5.8 12.8 4.9 12.1 5.2 10.9C5.9 8.2 8.2 6.1 11.2 5C12.1 4.7 12.8 4.9 12.8 5.4Z"
          fill="#38bdf8"
          fillOpacity="0.88"
        />
      </svg>
    );
  }
  return <Sparkles size={size - 1} className="provider-mark-fallback" aria-hidden="true" />;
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
  const [showSearch, setShowSearch] = useState(false);
  const [dragPct, setDragPct] = useState<number | null>(null);
  const [dragIdx, setDragIdx] = useState<number | null>(null);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);

  const containerRef = useRef<HTMLDivElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const searchRef = useRef<HTMLInputElement | null>(null);
  const sliderTrackRef = useRef<HTMLDivElement | null>(null);
  const activePointerIdRef = useRef<number | null>(null);
  const dragIdxRef = useRef<number | null>(null);
  const showSearchRef = useRef(showSearch);
  const queryRef = useRef(query);

  showSearchRef.current = showSearch;
  queryRef.current = query;

  useEffect(() => {
    setDragPct(null);
    setDragIdx(null);
    setHoveredIdx(null);
    dragIdxRef.current = null;
    activePointerIdRef.current = null;
    if (openPopover !== "model" && openPopover !== "thinking") {
      return;
    }
    setQuery("");
    setShowSearch(false);

    const onDocDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        onOpenChange(null);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (showSearchRef.current && queryRef.current) {
          setQuery("");
          return;
        }
        onOpenChange(null);
        return;
      }
      // Tự bật ô tìm kiếm khi người dùng gõ chữ trực tiếp lúc popover đang mở
      const target = e.target as HTMLElement | null;
      const inInput =
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.isContentEditable);
      if (
        !inInput &&
        e.key.length === 1 &&
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey &&
        /\S/.test(e.key)
      ) {
        setShowSearch(true);
        setQuery((prev) => prev + e.key);
        window.setTimeout(() => searchRef.current?.focus(), 0);
        e.preventDefault();
      }
    };
    document.addEventListener("mousedown", onDocDown);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDocDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [openPopover, onOpenChange]);

  useEffect(() => {
    setDragPct(null);
    setDragIdx(null);
    setHoveredIdx(null);
    dragIdxRef.current = null;
    activePointerIdRef.current = null;
  }, [selectedModel]);

  useEffect(() => {
    if (showSearch && (openPopover === "model" || openPopover === "thinking")) {
      window.setTimeout(() => searchRef.current?.focus(), 16);
    }
  }, [showSearch, openPopover]);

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
  const currentProviderKey = currentModel
    ? providerKeyOfModel(currentModel)
    : resolveProviderKey(selectedModel.split("/")[0] || selectedModel);
  const reasoningUnsupported =
    Boolean(currentModel) && currentModel?.supports_reasoning === false;

  const grouped = useMemo(() => {
    const q = query.trim().toLowerCase();
    const map = new Map<string, ModelItem[]>();
    for (const m of enabledModels) {
      const label = providerLabelOfModel(m);
      if (
        q &&
        !m.id.toLowerCase().includes(q) &&
        !m.display_name.toLowerCase().includes(q) &&
        !label.toLowerCase().includes(q)
      ) {
        continue;
      }
      const bucket = map.get(label) ?? [];
      bucket.push(m);
      map.set(label, bucket);
    }
    return Array.from(map.entries());
  }, [enabledModels, query]);

  const currentOptions = useMemo(() => {
    if (currentModel) return thinkingOptionsForModel(currentModel);
    return thinkingOptionsForModel({
      id: selectedModel,
      owned_by: selectedModel.split("/")[0] || "Other",
      display_name: selectedModel,
      priority: 0,
      supports_reasoning: true,
      enabled: true,
    });
  }, [currentModel, selectedModel]);

  const activeEffortIdx = useMemo(() => {
    const found = currentOptions.findIndex((opt) => opt.value === selectedEffort);
    return found >= 0 ? found : 0;
  }, [currentOptions, selectedEffort]);

  const currentEffort =
    THINKING_OPTIONS.find((opt) => opt.value === selectedEffort) ?? THINKING_OPTIONS[0];
  const isOpen = openPopover === "model" || openPopover === "thinking";
  const showEffortTag = Boolean(selectedEffort) && !reasoningUnsupported;

  const optionCount = currentOptions.length;
  const isDragging = dragPct !== null;
  const displayIdx = dragIdx ?? activeEffortIdx;
  const previewIdx = dragIdx ?? hoveredIdx ?? activeEffortIdx;
  const previewOption = currentOptions[previewIdx] ?? currentOptions[0];
  const thumbPct =
    dragPct !== null
      ? dragPct
      : optionCount > 1
        ? (activeEffortIdx / (optionCount - 1)) * 100
        : 0;

  const ratioFromClientX = (clientX: number): number => {
    const el = sliderTrackRef.current;
    if (!el) return 0;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return 0;
    return Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
  };

  const handleSliderPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || optionCount <= 1) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    activePointerIdRef.current = e.pointerId;
    const ratio = ratioFromClientX(e.clientX);
    const nextIdx = Math.round(ratio * (optionCount - 1));
    dragIdxRef.current = nextIdx;
    setDragPct(ratio * 100);
    setDragIdx(nextIdx);
  };

  const handleSliderPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (activePointerIdRef.current !== e.pointerId || optionCount <= 1) return;
    const ratio = ratioFromClientX(e.clientX);
    const nextIdx = Math.round(ratio * (optionCount - 1));
    dragIdxRef.current = nextIdx;
    setDragPct(ratio * 100);
    setDragIdx(nextIdx);
  };

  const handleSliderPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (activePointerIdRef.current !== e.pointerId) return;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    const finalRatio = ratioFromClientX(e.clientX);
    const finalIdx =
      optionCount > 1
        ? (dragIdxRef.current ?? Math.round(finalRatio * (optionCount - 1)))
        : 0;
    activePointerIdRef.current = null;
    dragIdxRef.current = null;
    setDragPct(null);
    setDragIdx(null);
    const targetOpt = currentOptions[finalIdx];
    if (targetOpt && targetOpt.value !== selectedEffort) {
      onSelectEffort(targetOpt.value);
    }
  };

  const handleSliderPointerCancel = (e: React.PointerEvent<HTMLDivElement>) => {
    if (activePointerIdRef.current !== e.pointerId) return;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    activePointerIdRef.current = null;
    dragIdxRef.current = null;
    setDragPct(null);
    setDragIdx(null);
  };

  const handleSliderKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (optionCount <= 1) return;
    let nextIdx: number | null = null;
    if (e.key === "ArrowLeft" || e.key === "ArrowDown") {
      nextIdx = Math.max(0, activeEffortIdx - 1);
    } else if (e.key === "ArrowRight" || e.key === "ArrowUp") {
      nextIdx = Math.min(optionCount - 1, activeEffortIdx + 1);
    } else if (e.key === "Home") {
      nextIdx = 0;
    } else if (e.key === "End") {
      nextIdx = optionCount - 1;
    }
    if (nextIdx === null) return;
    e.preventDefault();
    const targetOpt = currentOptions[nextIdx];
    if (targetOpt && targetOpt.value !== selectedEffort) {
      onSelectEffort(targetOpt.value);
    }
  };

  return (
    <div ref={containerRef} className="picker-wrap">
      <div className="picker-anchor model-anchor">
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
          <ProviderMark providerKey={currentProviderKey} size={14} />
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
            ref={popoverRef}
            className="picker-popover model-sleek"
            role="dialog"
            aria-label={isVi ? "Chọn model và mức độ suy luận" : "Select model and thinking effort"}
            onContextMenu={(e) => e.preventDefault()}
          >
            <div className="picker-sleek-header">
              <span className="picker-sleek-title">Model</span>
              <button
                type="button"
                className={`picker-sleek-icon-btn ${showSearch ? "active" : ""}`}
                title={isVi ? "Tìm model" : "Search models"}
                aria-label={isVi ? "Tìm model" : "Search models"}
                onClick={() => {
                  setShowSearch((prev) => {
                    const next = !prev;
                    if (!next) setQuery("");
                    return next;
                  });
                }}
              >
                {showSearch ? <X size={13} /> : <Search size={13} />}
              </button>
            </div>

            {showSearch && (
              <div className="picker-sleek-search">
                <Search size={12} className="picker-search-icon" />
                <input
                  ref={searchRef}
                  className="input picker-sleek-search-input"
                  placeholder={t("assistant.chat.modelSearch")}
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                />
              </div>
            )}

            <div className="picker-sleek-list">
              {grouped.length === 0 ? (
                <div className="chat-empty-hint">{t("assistant.chat.modelEmpty")}</div>
              ) : (
                grouped.map(([group, list], groupIdx) => {
                  const prevList = groupIdx > 0 ? grouped[groupIdx - 1][1] : null;
                  const showSep =
                    groupIdx > 0 && (list.length >= 2 || (prevList !== null && prevList.length >= 2));
                  return (
                    <div key={group} className="picker-sleek-group">
                      {showSep && <div className="picker-sleek-sep" />}
                      {list.map((m) => {
                        const active = m.id === selectedModel;
                        const effortLabel =
                          active && m.supports_reasoning && selectedEffort
                            ? isVi
                              ? currentEffort.labelVi
                              : currentEffort.labelEn
                            : "";
                        return (
                          <button
                            key={m.id}
                            type="button"
                            className={`picker-sleek-row ${active ? "active" : ""}`}
                            title={m.id}
                            onClick={() => {
                              if (active) {
                                onOpenChange(null);
                                return;
                              }
                              onSelectModel(m.id);
                              if (!m.supports_reasoning) {
                                onSelectEffort("");
                                onOpenChange(null);
                                return;
                              }
                              if (selectedEffort) {
                                const allowedOpts = thinkingOptionsForModel(m);
                                const stillValid = allowedOpts.some(
                                  (o) => o.value === selectedEffort,
                                );
                                if (!stillValid) {
                                  const canFallbackHigh =
                                    selectedEffort === "xhigh" &&
                                    allowedOpts.some((o) => o.value === "high");
                                  onSelectEffort(canFallbackHigh ? "high" : "");
                                }
                              }
                            }}
                          >
                            <ProviderMark providerKey={providerKeyOfModel(m)} size={15} />
                            <span className="picker-sleek-name">{m.display_name || m.id}</span>
                            {effortLabel && (
                              <span className="picker-sleek-effort">{effortLabel}</span>
                            )}
                            <span className="picker-sleek-right">
                              {active && <Check size={13} className="picker-check" />}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  );
                })
              )}
            </div>

            {reasoningUnsupported ? (
              <div className="picker-thinking-dock unsupported">
                {isVi
                  ? "Model này không hỗ trợ điều chỉnh Thinking"
                  : "Thinking is fixed for this model"}
              </div>
            ) : (
              optionCount > 1 && (
                <div
                  className="picker-thinking-dock"
                  onMouseLeave={() => setHoveredIdx(null)}
                >
                  <div
                    className={`picker-slider-hit ${isDragging ? "dragging" : ""}`}
                    role="slider"
                    tabIndex={0}
                    aria-label={isVi ? "Mức độ suy luận" : "Thinking effort"}
                    aria-valuemin={0}
                    aria-valuemax={optionCount - 1}
                    aria-valuenow={displayIdx}
                    aria-valuetext={
                      previewOption
                        ? isVi
                          ? previewOption.labelVi
                          : previewOption.labelEn
                        : undefined
                    }
                    onPointerDown={handleSliderPointerDown}
                    onPointerMove={handleSliderPointerMove}
                    onPointerUp={handleSliderPointerUp}
                    onPointerCancel={handleSliderPointerCancel}
                    onKeyDown={handleSliderKeyDown}
                  >
                    <div ref={sliderTrackRef} className="picker-slider-track">
                      <div
                        className={`picker-slider-fill ${isDragging ? "dragging" : ""}`}
                        style={{ width: `${thumbPct}%` }}
                      />
                      {currentOptions.map((opt, idx) => {
                        const leftPct = (idx / (optionCount - 1)) * 100;
                        return (
                          <span
                            key={opt.value || "default"}
                            className={`picker-slider-tick ${idx <= displayIdx ? "passed" : ""}`}
                            style={{ left: `${leftPct}%` }}
                          />
                        );
                      })}
                      <span
                        className={`picker-slider-thumb ${isDragging ? "dragging" : ""}`}
                        style={{ left: `${thumbPct}%` }}
                      />
                    </div>
                  </div>

                  <div className="picker-slider-labels">
                    {currentOptions.map((opt, idx) => {
                      const isFirst = idx === 0;
                      const isLast = idx === optionCount - 1;
                      const leftPct = (idx / (optionCount - 1)) * 100;
                      const alignCls = isFirst
                        ? "align-start"
                        : isLast
                          ? "align-end"
                          : "align-mid";
                      const posStyle =
                        isFirst || isLast ? undefined : { left: `${leftPct}%` };
                      return (
                        <button
                          key={opt.value || "default"}
                          type="button"
                          className={`picker-slider-label ${alignCls} ${
                            idx === displayIdx ? "active" : ""
                          }`}
                          style={posStyle}
                          onMouseEnter={() => setHoveredIdx(idx)}
                          onFocus={() => setHoveredIdx(idx)}
                          onClick={() => {
                            if (opt.value !== selectedEffort) {
                              onSelectEffort(opt.value);
                            }
                          }}
                        >
                          {isVi ? opt.shortLabelVi : opt.shortLabelEn}
                        </button>
                      );
                    })}
                  </div>

                  {previewOption && (
                    <div
                      className="picker-slider-desc"
                      title={isVi ? previewOption.descVi : previewOption.descEn}
                    >
                      {isVi ? previewOption.descVi : previewOption.descEn}
                    </div>
                  )}
                </div>
              )
            )}
          </div>
        )}
      </div>
    </div>
  );
}
