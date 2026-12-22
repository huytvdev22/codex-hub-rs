import { memo, useState } from "react";
import { AlertCircle, CheckCircle2, ChevronDown, ChevronRight, Circle, Clock, Square } from "lucide-react";
import type { StepChecklistItem } from "../lib/api";

export function DotsGridSpinner({ className = "" }: { className?: string }) {
  return (
    <span className={`steps-dots-grid ${className}`} aria-hidden="true">
      <span className="steps-dot d1" />
      <span className="steps-dot d2" />
      <span className="steps-dot d3" />
      <span className="steps-dot d4" />
    </span>
  );
}

function StepIcon({ status }: { status: StepChecklistItem["status"] }) {
  if (status === "done") {
    return <CheckCircle2 size={15} strokeWidth={1.75} className="steps-icon done" />;
  }
  if (status === "in_progress") {
    return (
      <span className="steps-icon active">
        <DotsGridSpinner />
      </span>
    );
  }
  if (status === "failed") {
    return <AlertCircle size={15} strokeWidth={1.75} className="steps-icon failed" />;
  }
  return <Circle size={15} strokeWidth={1.6} className="steps-icon pending" />;
}

/**
 * Thẻ checklist tiến độ kiểu Antigravity (tận dụng `<step_note>` của luồng Assistant).
 * - Khi đang chạy (`live = true`) và chưa có checklist: chỉ hiện 1 dòng Focus + 4 chấm động.
 * - Khi đã có checklist: hiện card bo tròn mảnh (bước xong mờ, bước đang làm sáng đậm + 4 chấm động).
 * - Khi đã hoàn tất (`live = false`): giữ card gọn gàng trên đầu câu trả lời; nếu > 6 bước cho phép thu/mở.
 */
export const LiveStepsCard = memo(function LiveStepsCard({
  steps,
  live = false,
  focusText = "",
  elapsedSec = 0,
  stopLabel = "Stop",
  onStop,
  completedSummaryLabel,
}: {
  steps: StepChecklistItem[];
  live?: boolean;
  focusText?: string;
  elapsedSec?: number;
  stopLabel?: string;
  onStop?: () => void;
  completedSummaryLabel?: string;
}) {
  const [expanded, setExpanded] = useState(steps.length <= 6);

  // Chế độ live nhưng AI chưa lên checklist (giai đoạn khảo sát / câu hỏi ngắn).
  if (live && steps.length === 0) {
    return (
      <div className="steps-live-focus-bar">
        <div className="steps-live-focus-left">
          <DotsGridSpinner />
          <span className="steps-live-focus-text">{focusText || "Đang xử lý..."}</span>
        </div>
        <div className="steps-live-focus-right">
          <span className="mono steps-elapsed">
            <Clock size={11} /> {elapsedSec}s
          </span>
          {onStop && (
            <button type="button" className="btn danger steps-stop-btn" onClick={onStop}>
              <Square size={10} /> {stopLabel}
            </button>
          )}
        </div>
      </div>
    );
  }

  if (steps.length === 0) return null;

  const showCollapsibleHeader = !live && steps.length > 6;

  return (
    <div className="steps-card-wrap">
      <div className="steps-card" role="list">
        {showCollapsibleHeader && (
          <button
            type="button"
            className="steps-collapse-toggle"
            onClick={() => setExpanded((prev) => !prev)}
          >
            {expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
            <span>{completedSummaryLabel || `${steps.length} bước`}</span>
          </button>
        )}
        {(!showCollapsibleHeader || expanded) &&
          steps.map((step, idx) => (
            <div key={`${idx}-${step.title}`} className={`steps-row st-${step.status}`} role="listitem">
              <StepIcon status={step.status} />
              <span className="steps-title">{step.title}</span>
            </div>
          ))}
      </div>

      {live && (
        <div className="steps-live-meta">
          <span className="steps-live-focus-sub">{focusText}</span>
          <div className="steps-live-focus-right">
            <span className="mono steps-elapsed">
              <Clock size={11} /> {elapsedSec}s
            </span>
            {onStop && (
              <button type="button" className="btn danger steps-stop-btn" onClick={onStop}>
                <Square size={10} /> {stopLabel}
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
});
