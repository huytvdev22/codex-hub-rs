import { useEffect, useRef, useState } from "react";
import {
  ArrowUpToLine,
  CornerDownRight,
  Image as ImageIcon,
  ListEnd,
  MoreHorizontal,
  Pencil,
  Quote,
  Trash2,
} from "lucide-react";

export interface QueuedChatMessageItem {
  id: string;
  text: string;
  imageCount: number;
  quoteCount?: number;
  createdAtMs: number;
}

interface ChatQueueBarProps {
  items: QueuedChatMessageItem[];
  isVi: boolean;
  onSteer: (id: string) => void;
  onDelete: (id: string) => void;
  onEdit: (id: string) => void;
  onMoveTop: (id: string) => void;
  onClearAll: () => void;
}

export function ChatQueueBar({
  items,
  isVi,
  onSteer,
  onDelete,
  onEdit,
  onMoveTop,
  onClearAll,
}: ChatQueueBarProps) {
  const [openMenuId, setOpenMenuId] = useState<string | null>(null);
  const wrapRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!openMenuId) return;
    const onDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpenMenuId(null);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpenMenuId(null);
    };
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [openMenuId]);

  if (items.length === 0) return null;

  return (
    <div
      ref={wrapRef}
      className="chat-queue-bar"
      role="region"
      aria-label={isVi ? "Hàng đợi tin nhắn" : "Queued messages"}
    >
      {items.map((item, idx) => {
        const preview = item.text.trim().replace(/\s+/g, " ") || (isVi ? "(Chỉ ảnh đính kèm)" : "(Image only)");
        const menuOpen = openMenuId === item.id;
        return (
          <div key={item.id} className="chat-queue-row">
            <div className="chat-queue-left" title={item.text}>
              <ListEnd size={14} className="chat-queue-icon" />
              <span className="chat-queue-text">{preview}</span>
              {item.imageCount > 0 && (
                <span className="chat-queue-img-badge">
                  <ImageIcon size={11} />
                  <span>{item.imageCount}</span>
                </span>
              )}
              {(item.quoteCount ?? 0) > 0 && (
                <span className="chat-queue-img-badge">
                  <Quote size={10} />
                  <span>{item.quoteCount}</span>
                </span>
              )}
            </div>

            <div className="chat-queue-actions">
              <button
                type="button"
                className="chat-queue-steer-btn"
                title={
                  isVi
                    ? "Dừng lượt đang chạy và gửi ngay tin nhắn này"
                    : "Stop current turn and send this now"
                }
                onClick={() => onSteer(item.id)}
              >
                <CornerDownRight size={12} />
                <span>Steer</span>
              </button>
              <button
                type="button"
                className="chat-queue-icon-btn"
                title={isVi ? "Xóa khỏi hàng đợi" : "Remove from queue"}
                aria-label={isVi ? "Xóa khỏi hàng đợi" : "Remove from queue"}
                onClick={() => onDelete(item.id)}
              >
                <Trash2 size={13} />
              </button>
              <div className="chat-queue-more-wrap">
                <button
                  type="button"
                  className="chat-queue-icon-btn"
                  title={isVi ? "Tùy chọn khác" : "More options"}
                  aria-label={isVi ? "Tùy chọn khác" : "More options"}
                  aria-expanded={menuOpen}
                  onClick={() => setOpenMenuId((cur) => (cur === item.id ? null : item.id))}
                >
                  <MoreHorizontal size={14} />
                </button>
                {menuOpen && (
                  <div className="chat-queue-popover" role="menu">
                    <button
                      type="button"
                      role="menuitem"
                      className="chat-queue-pop-item"
                      onClick={() => {
                        setOpenMenuId(null);
                        onEdit(item.id);
                      }}
                    >
                      <Pencil size={12} />
                      <span>{isVi ? "Sửa tin nhắn" : "Edit message"}</span>
                    </button>
                    {idx > 0 && (
                      <button
                        type="button"
                        role="menuitem"
                        className="chat-queue-pop-item"
                        onClick={() => {
                          setOpenMenuId(null);
                          onMoveTop(item.id);
                        }}
                      >
                        <ArrowUpToLine size={12} />
                        <span>{isVi ? "Đưa lên đầu hàng đợi" : "Move to top"}</span>
                      </button>
                    )}
                    {items.length > 1 && (
                      <button
                        type="button"
                        role="menuitem"
                        className="chat-queue-pop-item is-danger"
                        onClick={() => {
                          setOpenMenuId(null);
                          onClearAll();
                        }}
                      >
                        <Trash2 size={12} />
                        <span>{isVi ? "Xóa toàn bộ hàng đợi" : "Clear queue"}</span>
                      </button>
                    )}
                  </div>
                )}
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}
