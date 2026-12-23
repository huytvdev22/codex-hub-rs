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

function computeTickWidth(idx: number, hoveredIdx: number): number {
  if (hoveredIdx < 0) return 6;
  const dist = Math.abs(idx - hoveredIdx);
  if (dist === 0) return 26;
  if (dist === 1) return 19;
  if (dist === 2) return 13;
  if (dist === 3) return 9;
  return 6;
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
  const hoveredIdx =
    hoveredId !== null ? visibleTurns.findIndex((x) => x.userMsgId === hoveredId) : -1;
  const hoveredTurn = hoveredIdx >= 0 ? visibleTurns[hoveredIdx] : null;
  const previewParagraphs = hoveredTurn ? hoveredTurn.assistantPreviewLines.slice(0, 2) : [];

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
          const dist = hoveredIdx >= 0 ? Math.abs(idx - hoveredIdx) : -1;
          const isNear = dist > 0 && dist <= 2;
          const w = computeTickWidth(idx, hoveredIdx);
          return (
            <button
              key={turn.userMsgId}
              type="button"
              className={`chat-msg-nav-tick${isActive ? " is-active" : ""}${isHovered ? " is-hovered" : ""}${isNear ? " is-near" : ""}${isBookmarked ? " is-bookmarked" : ""}`}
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
          {previewParagraphs.length > 0 && (
            <button
              type="button"
              className="chat-nav-preview-body"
              onClick={() => {
                onJumpTo(hoveredTurn.userMsgId);
                setHoveredId(null);
              }}
            >
              {previewParagraphs.map((line, i) => (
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
