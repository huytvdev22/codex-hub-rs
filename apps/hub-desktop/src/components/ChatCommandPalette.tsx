import { useEffect, useRef } from "react";

export type SlashCommandGroup = "chat" | "model" | "memory" | "system";

export interface SlashCommandDef {
  name: string;
  argsHint?: string;
  group: SlashCommandGroup;
  needsArgs?: boolean;
  descVi: string;
  descEn: string;
}

/**
 * Danh sách 15 lệnh gạch chéo đồng bộ 100% với `crates/hub-telegram/src/menus.rs`.
 */
export const SLASH_COMMANDS: SlashCommandDef[] = [
  {
    name: "menu",
    group: "system",
    descVi: "Mở bảng nút bấm chọn nhanh lệnh",
    descEn: "Open quick command buttons panel",
  },
  {
    name: "new",
    group: "chat",
    descVi: "Bắt đầu cuộc hội thoại mới",
    descEn: "Start a new conversation",
  },
  {
    name: "fork",
    argsHint: "[tiêu đề]",
    group: "chat",
    descVi: "Nhân bản cuộc trò chuyện hiện tại ra chat mới",
    descEn: "Fork current conversation into a new chat",
  },
  {
    name: "stop",
    group: "chat",
    descVi: "Dừng lượt xử lý đang chạy",
    descEn: "Stop the currently running turn",
  },
  {
    name: "threads",
    group: "chat",
    descVi: "Tìm & chuyển nhanh luồng hội thoại",
    descEn: "Search & switch conversation threads",
  },
  {
    name: "model",
    argsHint: "[model_id]",
    group: "model",
    descVi: "Đổi model AI cho luồng hiện tại",
    descEn: "Switch AI model for this thread",
  },
  {
    name: "thinking",
    argsHint: "[default|low|medium|high|xhigh]",
    group: "model",
    descVi: "Chọn mức độ thinking (low/medium/high/xhigh)",
    descEn: "Select thinking effort level",
  },
  {
    name: "skills",
    group: "model",
    descVi: "Xem & gắn skill cho tin nhắn kế tiếp",
    descEn: "Browse & attach skills for next turn",
  },
  {
    name: "remember",
    argsHint: "<nội dung>",
    group: "memory",
    needsArgs: true,
    descVi: "Ghi nhớ nhanh vào notes.md",
    descEn: "Quickly save a note to notes.md",
  },
  {
    name: "memory",
    group: "memory",
    descVi: "Mở trang bộ nhớ trợ lý (profile, preferences, notes)",
    descEn: "Open Assistant memory page",
  },
  {
    name: "cron",
    group: "memory",
    descVi: "Mở trang lịch chạy tự động (Cron 24/7)",
    descEn: "Open scheduled Cron tasks page",
  },
  {
    name: "status",
    group: "system",
    descVi: "Xem trạng thái trợ lý & lượt chạy",
    descEn: "View assistant & active turn status",
  },
  {
    name: "limits",
    group: "system",
    descVi: "Xem quota tài khoản AI Web",
    descEn: "View Web AI account quota limits",
  },
  {
    name: "mcp",
    group: "system",
    descVi: "Trạng thái các MCP server",
    descEn: "View configured MCP servers status",
  },
  {
    name: "approval",
    group: "system",
    descVi: "Chuyển chế độ an toàn (Safe / Full access)",
    descEn: "Toggle safety mode (Safe / Full access)",
  },
  {
    name: "help",
    group: "system",
    descVi: "Hướng dẫn sử dụng các lệnh nhanh",
    descEn: "Show quick command guide",
  },
];

function foldVi(input: string): string {
  return input
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/đ/g, "d");
}

/**
 * Lọc danh sách lệnh `/` khi người dùng đang gõ lệnh ở đầu ô nhập liệu.
 * Chỉ kích hoạt khi chuỗi bắt đầu bằng `/` và chưa có khoảng trắng (chưa sang phần tham số).
 */
export function filterSlashCommands(input: string, isVi: boolean): SlashCommandDef[] {
  if (!input.startsWith("/") || input.includes("\n") || input.includes(" ")) {
    return [];
  }
  const q = foldVi(input.slice(1).trim());
  if (!q) return SLASH_COMMANDS;
  return SLASH_COMMANDS.filter((cmd) => {
    const desc = foldVi(isVi ? cmd.descVi : cmd.descEn);
    return cmd.name.startsWith(q) || cmd.name.includes(q) || desc.includes(q);
  });
}

export function ChatCommandPalette({
  commands,
  activeIndex,
  isVi,
  onHover,
  onSelect,
}: {
  commands: SlashCommandDef[];
  activeIndex: number;
  isVi: boolean;
  onHover: (idx: number) => void;
  onSelect: (cmd: SlashCommandDef) => void;
}) {
  const activeRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    activeRef.current?.scrollIntoView({ block: "nearest" });
  }, [activeIndex]);

  if (commands.length === 0) return null;

  return (
    <div className="cmd-palette" role="listbox" aria-label="Slash commands">
      <div className="cmd-palette-head">
        <span>{isVi ? "Lệnh nhanh (/)" : "Quick commands (/)"}</span>
        <span className="mono cmd-palette-keys">
          {isVi ? "↑↓ chọn · Tab điền · Enter chạy · Esc đóng" : "↑↓ move · Tab fill · Enter run · Esc close"}
        </span>
      </div>
      <div className="cmd-palette-list">
        {commands.map((cmd, idx) => {
          const isActive = idx === activeIndex;
          return (
            <button
              key={cmd.name}
              ref={isActive ? activeRef : null}
              type="button"
              role="option"
              aria-selected={isActive}
              className={`cmd-item ${isActive ? "active" : ""}`}
              onMouseEnter={() => onHover(idx)}
              onMouseDown={(e) => {
                // Ngăn blur textarea trước khi xử lý chọn lệnh.
                e.preventDefault();
                onSelect(cmd);
              }}
            >
              <span className="cmd-left">
                <span className="mono cmd-name">/{cmd.name}</span>
                {cmd.argsHint && <span className="mono cmd-args">{cmd.argsHint}</span>}
              </span>
              <span className="cmd-desc">{isVi ? cmd.descVi : cmd.descEn}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
