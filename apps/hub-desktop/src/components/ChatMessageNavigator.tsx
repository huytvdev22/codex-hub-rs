import { useEffect, useRef, useState } from "react";
import { Bookmark } from "lucide-react";

export interface ChatTurnAnchor {
  userMsgId: number;
  userText: string;
  assistantPreviewLines: string[];
  createdAtMs: number;
}

interface ChatMessageNavigatorProps {
  turns: ChatTurnAnchor[];
  activeTurnId: number | null;
  bookmarkedIds: Set<number>;
  isVi: boolean;
  onJumpTo: (userMsgId: number) => void;
  onToggleBookmark: (userMsgId: number) => void;
}

function tickWidth(isActive: boolean, isHovered: boolean, index: number, total: number): number {
  if (isActive || isHovered) return 24;
  if (total <= 1) return 14;
  // Tạo nhịp độ dài tinh tế giống minimap mẫu của ChatGPT/Codex.
  const pattern = [10, 14, 18, 13, 16];
  return pattern[index % pattern.length];
}

export function ChatMessageNavigator({
  turns,
  activeTurnId,
  bookmarkedIds,
  isVi,
  onJumpTo,
  onToggleBookmark,
}: ChatMessageNavigatorProps) {
  const [hoveredId, setHoveredId] = useState<number | null>(null);
  const closeTimerRef = useRef<number | null>(null);

  const clearCloseTimer = () => {
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
  };

  const scheduleClose = () => {
    clearCloseTimer();
    closeTimerRef.current = window.setTimeout(() => {
      setHoveredId(null);
      closeTimerRef.current = null;
    }, 120);
  };

  useEffect(() => () => clearCloseTimer(), []);

  if (turns.length < 2) return null;

  // Giới hạn tối đa 28 vạch mới nhất để không tràn chiều cao màn hình.
  const visibleTurns = turns.length > 28 ? turns.slice(turns.length - 28) : turns;
  const hoveredTurn =
    hoveredId !== null ? visibleTurns.find((x) => x.userMsgId === hoveredId) ?? null : null;

  return (
    <nav
      className="chat-msg-nav"
      aria-label={isVi ? "Chỉ mục tin nhắn" : "Message quick navigator"}
      onMouseLeave={scheduleClose}
      onMouseEnter={clearCloseTimer}
    >
      <div className="chat-msg-nav-ticks">
        {visibleTurns.map((turn, idx) => {
          const isActive = turn.userMsgId === activeTurnId;
          const isHovered = turn.userMsgId === hoveredId;
          const isBookmarked = bookmarkedIds.has(turn.userMsgId);
          const w = tickWidth(isActive, isHovered, idx, visibleTurns.length);
          return (
            <button
              key={turn.userMsgId}
              type="button"
              className={`chat-msg-nav-tick${isActive ? " is-active" : ""}${isHovered ? " is-hovered" : ""}${isBookmarked ? " is-bookmarked" : ""}`}
              aria-label={turn.userText}
              onMouseEnter={() => {
                clearCloseTimer();
                setHoveredId(turn.userMsgId);
              }}
              onFocus={() => {
                clearCloseTimer();
                setHoveredId(turn.userMsgId);
              }}
              onClick={() => onJumpTo(turn.userMsgId)}
            >
              <span className="chat-msg-nav-bar" style={{ width: w }} />
            </button>
          );
        })}
      </div>

      {hoveredTurn && (
        <div
          className="chat-nav-preview-card"
          role="dialog"
          aria-label={isVi ? "Xem nhanh tin nhắn" : "Message preview"}
          onMouseEnter={clearCloseTimer}
          onMouseLeave={scheduleClose}
        >
          <div className="chat-nav-preview-head">
            <button
              type="button"
              className="chat-nav-preview-title"
              onClick={() => {
                onJumpTo(hoveredTurn.userMsgId);
                setHoveredId(null);
              }}
            >
              {hoveredTurn.userText}
            </button>
            <button
              type="button"
              className={`chat-nav-bookmark-btn${bookmarkedIds.has(hoveredTurn.userMsgId) ? " is-active" : ""}`}
              title={
                bookmarkedIds.has(hoveredTurn.userMsgId)
                  ? isVi
                    ? "Bỏ đánh dấu"
                    : "Remove bookmark"
                  : isVi
                    ? "Đánh dấu tin nhắn"
                    : "Bookmark message"
              }
              aria-label={isVi ? "Đánh dấu tin nhắn" : "Bookmark message"}
              onClick={(e) => {
                e.stopPropagation();
                onToggleBookmark(hoveredTurn.userMsgId);
              }}
            >
              <Bookmark
                size={15}
                fill={bookmarkedIds.has(hoveredTurn.userMsgId) ? "currentColor" : "none"}
              />
            </button>
          </div>
          {hoveredTurn.assistantPreviewLines.length > 0 && (
            <button
              type="button"
              className="chat-nav-preview-body"
              onClick={() => {
                onJumpTo(hoveredTurn.userMsgId);
                setHoveredId(null);
              }}
            >
              {hoveredTurn.assistantPreviewLines.map((line, i) => (
                <div key={i} className="chat-nav-preview-line">
                  {line}
                </div>
              ))}
            </button>
          )}
        </div>
      )}
    </nav>
  );
}
