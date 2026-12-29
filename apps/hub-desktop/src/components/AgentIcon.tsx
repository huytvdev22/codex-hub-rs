import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  BookOpen,
  Bot,
  Briefcase,
  Bug,
  Clapperboard,
  Code2,
  Compass,
  Cpu,
  Database,
  Feather,
  Globe,
  Layers,
  Mic,
  PenTool,
  Search,
  Shield,
  Sparkles,
  Terminal,
  Wrench,
  Zap,
  type LucideIcon,
} from "lucide-react";

export interface AgentIconPreset {
  id: string;
  labelVi: string;
  labelEn: string;
  Icon: LucideIcon;
}

export const AGENT_ICON_PRESETS: AgentIconPreset[] = [
  { id: "layers", labelVi: "Điều phối", labelEn: "Layers", Icon: Layers },
  { id: "sparkles", labelVi: "Trợ lý", labelEn: "Sparkles", Icon: Sparkles },
  { id: "bot", labelVi: "Agent", labelEn: "Bot", Icon: Bot },
  { id: "terminal", labelVi: "Terminal", labelEn: "Terminal", Icon: Terminal },
  { id: "code", labelVi: "Lập trình", labelEn: "Code", Icon: Code2 },
  { id: "cpu", labelVi: "Hệ thống", labelEn: "System", Icon: Cpu },
  { id: "bug", labelVi: "Gỡ lỗi", labelEn: "Debug", Icon: Bug },
  { id: "database", labelVi: "Dữ liệu", labelEn: "Database", Icon: Database },
  { id: "wrench", labelVi: "Vận hành", labelEn: "Ops", Icon: Wrench },
  { id: "shield", labelVi: "Bảo mật", labelEn: "Security", Icon: Shield },
  { id: "mic", labelVi: "Podcast / TTS", labelEn: "Mic", Icon: Mic },
  { id: "clapperboard", labelVi: "Media", labelEn: "Media", Icon: Clapperboard },
  { id: "pen-tool", labelVi: "Thiết kế", labelEn: "Design", Icon: PenTool },
  { id: "book-open", labelVi: "Tài liệu", labelEn: "Docs", Icon: BookOpen },
  { id: "compass", labelVi: "Nghiên cứu", labelEn: "Research", Icon: Compass },
  { id: "search", labelVi: "Tìm kiếm", labelEn: "Search", Icon: Search },
  { id: "globe", labelVi: "Web", labelEn: "Web", Icon: Globe },
  { id: "briefcase", labelVi: "Công việc", labelEn: "Work", Icon: Briefcase },
  { id: "zap", labelVi: "Nhanh", labelEn: "Fast", Icon: Zap },
  { id: "feather", labelVi: "Biên tập", labelEn: "Write", Icon: Feather },
];

const ICON_MAP: Record<string, LucideIcon> = Object.fromEntries(
  AGENT_ICON_PRESETS.map((p) => [p.id, p.Icon]),
);

const LEGACY_EMOJI_TO_ID: Record<string, string> = {
  "⚡": "layers",
  "🦀": "terminal",
  "🎙️": "mic",
  "🎙": "mic",
  "🔎": "compass",
  "🔍": "compass",
  "🤖": "bot",
  "🧩": "bot",
};

export function resolveAgentIconId(icon?: string | null): string | null {
  const raw = (icon ?? "").trim();
  if (!raw) return "bot";
  if (ICON_MAP[raw]) return raw;
  return LEGACY_EMOJI_TO_ID[raw] ?? null;
}

export function AgentIcon({
  icon,
  size = 14,
  className,
}: {
  icon?: string | null;
  size?: number;
  className?: string;
}) {
  const resolvedId = resolveAgentIconId(icon);
  if (resolvedId) {
    const LucideComp = ICON_MAP[resolvedId] ?? Bot;
    return (
      <LucideComp
        size={size}
        strokeWidth={1.8}
        className={className}
        style={{ flexShrink: 0 }}
        aria-hidden="true"
      />
    );
  }
  const text = (icon ?? "").trim().slice(0, 2).toUpperCase();
  const box = Math.max(size + 2, 16);
  return (
    <span
      className={`agent-monogram${className ? ` ${className}` : ""}`}
      style={{
        width: box,
        height: box,
        fontSize: Math.max(8.5, Math.round(size * 0.68)),
      }}
      aria-hidden="true"
    >
      {text || "AG"}
    </span>
  );
}

export function AgentIconPicker({
  value,
  onChange,
  isVi,
}: {
  value: string;
  onChange: (next: string) => void;
  isVi: boolean;
}) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: 0, top: 0 });
  const resolvedId = resolveAgentIconId(value);
  const monogramValue = resolvedId ? "" : value.slice(0, 2).toUpperCase();

  useLayoutEffect(() => {
    if (!open || !triggerRef.current) return;
    const rect = triggerRef.current.getBoundingClientRect();
    const popW = 220;
    const popH = 250;
    const left = Math.max(8, Math.min(rect.left, window.innerWidth - popW - 8));
    const spaceBelow = window.innerHeight - rect.bottom;
    const top =
      spaceBelow >= popH + 8
        ? rect.bottom + 6
        : Math.max(8, rect.top - popH - 6);
    setPos({ left, top });
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (
        menuRef.current &&
        !menuRef.current.contains(target) &&
        triggerRef.current &&
        !triggerRef.current.contains(target)
      ) {
        setOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={`agent-icon-picker-trigger ${open ? "active" : ""}`}
        title={isVi ? "Chọn biểu tượng" : "Choose icon"}
        aria-label={isVi ? "Chọn biểu tượng chuyên gia" : "Choose specialist icon"}
        aria-expanded={open}
        onClick={() => setOpen((prev) => !prev)}
      >
        <AgentIcon icon={value} size={17} />
      </button>

      {open &&
        createPortal(
          <div
            ref={menuRef}
            className="thread-ctx-menu agent-icon-popover"
            role="dialog"
            aria-label={isVi ? "Chọn biểu tượng" : "Select icon"}
            style={{ left: pos.left, top: pos.top }}
            onContextMenu={(e) => e.preventDefault()}
          >
            <div className="agent-icon-popover-title">
              {isVi ? "Biểu tượng đơn sắc" : "Monochrome icon"}
            </div>
            <div className="agent-icon-grid">
              {AGENT_ICON_PRESETS.map((preset) => {
                const isSelected = resolvedId === preset.id;
                const IconComp = preset.Icon;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    className={`agent-icon-cell ${isSelected ? "active" : ""}`}
                    title={isVi ? preset.labelVi : preset.labelEn}
                    aria-label={isVi ? preset.labelVi : preset.labelEn}
                    onClick={() => {
                      onChange(preset.id);
                      setOpen(false);
                    }}
                  >
                    <IconComp size={15} strokeWidth={1.8} />
                  </button>
                );
              })}
            </div>
            <div className="agent-icon-monogram-row">
              <label className="agent-icon-monogram-label">
                <span>{isVi ? "Hoặc chữ tắt (1–2 ký tự)" : "Or monogram (1–2 chars)"}</span>
                <input
                  className="input mono"
                  style={{ height: 28, fontSize: 12, textAlign: "center", width: 58 }}
                  maxLength={2}
                  placeholder="TQ"
                  value={monogramValue}
                  onChange={(e) => {
                    const next = e.target.value.toUpperCase().slice(0, 2);
                    onChange(next || "bot");
                  }}
                />
              </label>
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
