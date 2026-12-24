import { Fragment, memo, useMemo, useState } from "react";
import { AlertCircle, Check, ChevronDown, ChevronRight, Clock, Plus } from "lucide-react";
import type { StepChecklistItem, ToolExecutionEventItem } from "../lib/api";
import { formatDurationHuman, formatElapsedSecHuman } from "../lib/formatDuration";
import type { FileLinkTarget } from "./MarkdownView";
import { type RunningToolInfo, ToolExecutionRows } from "./ToolActivityCard";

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
    return (
      <span className="steps-tl-dot-done" aria-hidden="true">
        <Check size={10} strokeWidth={2.5} />
      </span>
    );
  }
  if (status === "in_progress") {
    return <span className="steps-tl-spinner" aria-hidden="true" />;
  }
  if (status === "failed") {
    return <AlertCircle size={15} strokeWidth={1.9} className="steps-icon failed" />;
  }
  return <span className="steps-tl-dot-pending" aria-hidden="true" />;
}

/**
 * Chuyển các đoạn inline code `` `foo.ts` `` trong tiêu đề bước thành pill `<code>` gọn gàng,
 * không để lộ ký tự backtick thô trên giao diện.
 */
function renderStepTitle(text: string) {
  if (!text.includes("`")) return text;
  const parts = text.split(/(`[^`]+`)/g);
  return parts.map((part, idx) => {
    if (part.length >= 2 && part.startsWith("`") && part.endsWith("`")) {
      return (
        <code key={idx} className="steps-inline-code">
          {part.slice(1, -1)}
        </code>
      );
    }
    return <Fragment key={idx}>{part}</Fragment>;
  });
}

/**
 * Phân bổ danh sách `tools` vào từng bước checklist `0..steps.length - 1`.
 * - Ưu tiên `checklistStepIndex` do backend gắn chính xác.
 * - Tương thích ngược cho tin nhắn cũ (chưa có `checklistStepIndex`): gom theo lô `step`
 *   tăng dần rồi phân bổ tuần tự vào các bước checklist.
 */
function groupToolsByStep(
  steps: StepChecklistItem[],
  tools: ToolExecutionEventItem[],
): ToolExecutionEventItem[][] {
  const buckets: ToolExecutionEventItem[][] = steps.map(() => []);
  if (steps.length === 0 || tools.length === 0) return buckets;

  const hasExplicit = tools.some((t) => typeof t.checklistStepIndex === "number");
  if (hasExplicit) {
    for (const t of tools) {
      const rawIdx = typeof t.checklistStepIndex === "number" ? t.checklistStepIndex : 0;
      const idx = Math.max(0, Math.min(steps.length - 1, rawIdx));
      buckets[idx].push(t);
    }
    return buckets;
  }

  // Fallback cho dữ liệu cũ chưa có `checklistStepIndex`.
  const batches: ToolExecutionEventItem[][] = [];
  for (const t of tools) {
    const lastBatch = batches[batches.length - 1];
    if (lastBatch && lastBatch[0]?.step === t.step) {
      lastBatch.push(t);
    } else {
      batches.push([t]);
    }
  }
  for (let b = 0; b < batches.length; b++) {
    const mappedIdx =
      batches.length <= steps.length
        ? b
        : Math.min(steps.length - 1, Math.floor((b * steps.length) / batches.length));
    buckets[mappedIdx].push(...batches[b]);
  }
  return buckets;
}

/**
 * Progressive Stream Timeline (Phương án B):
 * - Nằm phẳng ngay trên nền chat (không đóng hộp viền nặng), duy nhất 1 trục dọc 1px căn đúng tâm chấm tròn.
 * - Khi đang chạy (`live = true`): chỉ hiện bước đã làm / đang chạy / lỗi; các bước `pending` gom sau nút
 *   `+ N bước tiếp theo` để bấm mở khi cần xem toàn bộ kế hoạch.
 * - Khi hoàn tất (`live = false`): tự động thu gọn toàn bộ về đúng 1 dòng summary (trừ khi có bước lỗi);
 *   bấm vào dòng summary để mở lại toàn bộ các bước và lệnh con.
 */
export const LiveStepsCard = memo(function LiveStepsCard({
  steps,
  tools = [],
  runningTool = null,
  live = false,
  isVi = true,
  focusText = "",
  elapsedSec = 0,
  workedMs = null,
  completedSummaryLabel,
  onOpenFileLink,
}: {
  steps: StepChecklistItem[];
  tools?: ToolExecutionEventItem[];
  runningTool?: RunningToolInfo | null;
  live?: boolean;
  isVi?: boolean;
  focusText?: string;
  elapsedSec?: number;
  workedMs?: number | null;
  completedSummaryLabel?: string;
  onOpenFileLink?: (target: FileLinkTarget) => void;
}) {
  const [toggledByIdx, setToggledByIdx] = useState<Record<number, boolean>>({});
  const [allExpanded, setAllExpanded] = useState(false);
  const [showPending, setShowPending] = useState(false);
  const [doneExpanded, setDoneExpanded] = useState<boolean | null>(null);

  const groupedTools = useMemo(() => groupToolsByStep(steps, tools), [steps, tools]);

  const activeStepIdx = useMemo(() => {
    const ip = steps.findIndex((s) => s.status === "in_progress");
    if (ip >= 0) return ip;
    const pend = steps.findIndex((s) => s.status === "pending");
    return pend >= 0 ? pend : Math.max(0, steps.length - 1);
  }, [steps]);

  const runningToolStepIdx = useMemo(() => {
    if (!runningTool || steps.length === 0) return -1;
    if (typeof runningTool.checklistStepIndex === "number") {
      return Math.max(0, Math.min(steps.length - 1, runningTool.checklistStepIndex));
    }
    return activeStepIdx;
  }, [runningTool, steps.length, activeStepIdx]);

  const doneCount = useMemo(
    () => steps.filter((s) => s.status === "done").length,
    [steps],
  );
  const hasFailed = useMemo(
    () => steps.some((s) => s.status === "failed"),
    [steps],
  );
  const hiddenPendingCount = useMemo(() => {
    if (!live || showPending) return 0;
    return steps.filter((s) => s.status === "pending").length;
  }, [live, showPending, steps]);

  const visibleEntries = useMemo(() => {
    const all = steps.map((step, origIdx) => ({ step, origIdx }));
    if (live && !showPending) {
      return all.filter((entry) => entry.step.status !== "pending");
    }
    return all;
  }, [steps, live, showPending]);

  // Chế độ live nhưng AI chưa lên checklist (giai đoạn khảo sát / câu hỏi ngắn).
  if (live && steps.length === 0) {
    return (
      <div className="steps-live-focus-bar">
        <div className="steps-live-focus-left">
          <DotsGridSpinner />
          <span className="steps-live-focus-text">
            {focusText || (isVi ? "Đang xử lý..." : "Working...")}
          </span>
        </div>
        <div className="steps-live-focus-right">
          <span className="mono steps-elapsed">
            <Clock size={11} /> {formatElapsedSecHuman(elapsedSec, isVi)}
          </span>
        </div>
      </div>
    );
  }

  if (steps.length === 0) return null;

  const hasAnyTools = tools.length > 0 || Boolean(runningTool);
  const isTimelineOpen = live ? true : (doneExpanded ?? hasFailed);

  const summaryTotalDur =
    typeof workedMs === "number" && workedMs > 0
      ? formatDurationHuman(workedMs, { isVi })
      : null;

  const completedPrefix = hasFailed
    ? isVi
      ? `Hoàn thành ${doneCount}/${steps.length} bước (có lỗi)`
      : `${doneCount}/${steps.length} steps (with errors)`
    : doneCount === steps.length
      ? isVi
        ? `Đã hoàn thành ${steps.length} bước`
        : `Completed ${steps.length} steps`
      : isVi
        ? `Đã hoàn thành ${doneCount}/${steps.length} bước`
        : `Completed ${doneCount}/${steps.length} steps`;

  const completedSummaryText =
    completedSummaryLabel ||
    `${completedPrefix}${
      tools.length > 0 ? (isVi ? ` · ${tools.length} lệnh` : ` · ${tools.length} tools`) : ""
    }${summaryTotalDur ? ` · ${summaryTotalDur}` : ""}`;

  const currentStepNumber = Math.min(doneCount + 1, steps.length);

  const handleToggleAll = () => {
    const nextVal = !allExpanded;
    setAllExpanded(nextVal);
    const nextMap: Record<number, boolean> = {};
    for (let i = 0; i < steps.length; i++) {
      nextMap[i] = nextVal;
    }
    setToggledByIdx(nextMap);
  };

  return (
    <div className="steps-tl-wrap">
      {!live ? (
        <div className="steps-tl-summary-row">
          <button
            type="button"
            className={`steps-tl-summary-toggle${hasFailed ? " is-failed" : ""}`}
            onClick={() => setDoneExpanded(!isTimelineOpen)}
            aria-expanded={isTimelineOpen}
          >
            <span className="steps-tl-summary-icon" aria-hidden="true">
              {hasFailed ? (
                <AlertCircle size={14} strokeWidth={1.9} />
              ) : (
                <span className="steps-tl-dot-done is-sm">
                  <Check size={9} strokeWidth={2.6} />
                </span>
              )}
            </span>
            <span className="steps-tl-summary-text">{completedSummaryText}</span>
            <span className="steps-tl-chevron" aria-hidden="true">
              {isTimelineOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
            </span>
          </button>

          {isTimelineOpen && hasAnyTools && (
            <button
              type="button"
              className="steps-tl-expand-all"
              onClick={handleToggleAll}
            >
              {allExpanded
                ? isVi
                  ? "Thu gọn"
                  : "Collapse all"
                : isVi
                  ? "Mở tất cả"
                  : "Expand all"}
            </button>
          )}
        </div>
      ) : (
        <div className="steps-tl-live-bar">
          <span className="steps-tl-live-pill">
            <span className="steps-tl-pulse-dot" aria-hidden="true" />
            <span>
              {isVi
                ? `Đang làm · bước ${currentStepNumber}/${steps.length}`
                : `Working · step ${currentStepNumber}/${steps.length}`}
            </span>
          </span>
          <span className="mono steps-elapsed">
            {formatElapsedSecHuman(elapsedSec, isVi)}
          </span>
        </div>
      )}

      {isTimelineOpen && (
        <div className={`steps-tl-stream${!live ? " is-expanded-done" : ""}`} role="list">
          {visibleEntries.map(({ step, origIdx }, visibleIdx) => {
            const stepTools = groupedTools[origIdx] ?? [];
            const stepRunningTool = runningToolStepIdx === origIdx ? runningTool : null;
            const stepErrorCount = stepTools.filter((ev) => !ev.ok).length;
            const hasChildren = stepTools.length > 0 || Boolean(stepRunningTool);
            const isLast =
              visibleIdx === visibleEntries.length - 1 && hiddenPendingCount === 0;

            const defaultOpen =
              (live && step.status === "in_progress") || step.status === "failed";
            const isOpen =
              hasChildren &&
              (Object.prototype.hasOwnProperty.call(toggledByIdx, origIdx)
                ? Boolean(toggledByIdx[origIdx])
                : defaultOpen);

            // Thời lượng bước: ưu tiên tính realtime cho bước `in_progress` đang chạy.
            let stepDurationLabel: string | null = null;
            if (live && step.status === "in_progress" && typeof step.startedAtMs === "number") {
              const liveMs = (step.elapsedMs ?? 0) + Math.max(0, Date.now() - step.startedAtMs);
              stepDurationLabel = formatDurationHuman(liveMs, { isVi, live: true });
            } else if (typeof step.elapsedMs === "number" && step.elapsedMs > 0) {
              stepDurationLabel = formatDurationHuman(step.elapsedMs, { isVi });
            }

            const metaParts: string[] = [];
            if (stepTools.length > 0) {
              metaParts.push(isVi ? `${stepTools.length} lệnh` : `${stepTools.length}`);
            }

            const toggleStep = () => {
              if (!hasChildren) return;
              setToggledByIdx((prev) => ({ ...prev, [origIdx]: !isOpen }));
            };

            return (
              <div
                key={`${origIdx}-${step.title}`}
                className={`steps-tl-item st-${step.status}${isLast ? " is-last" : ""}${isOpen ? " is-open" : ""}`}
                role="listitem"
              >
                <div className="steps-tl-rail">
                  <button
                    type="button"
                    className={`steps-tl-dot-btn${hasChildren ? " is-clickable" : ""}`}
                    onClick={toggleStep}
                    disabled={!hasChildren}
                    aria-expanded={hasChildren ? isOpen : undefined}
                    aria-label={step.title}
                  >
                    <StepIcon status={step.status} />
                  </button>
                  {!isLast && <span className="steps-tl-line" aria-hidden="true" />}
                </div>

                <div className="steps-tl-body">
                  <button
                    type="button"
                    className={`steps-tl-head${hasChildren ? " is-clickable" : ""}`}
                    onClick={toggleStep}
                    disabled={!hasChildren}
                    aria-expanded={hasChildren ? isOpen : undefined}
                  >
                    <span className="steps-title">{renderStepTitle(step.title)}</span>
                    <span className="steps-tl-meta">
                      {metaParts.length > 0 && (
                        <span className="steps-tl-count">{metaParts.join(" · ")}</span>
                      )}
                      {metaParts.length > 0 && stepDurationLabel && (
                        <span className="steps-tl-sep" aria-hidden="true">
                          ·
                        </span>
                      )}
                      {stepDurationLabel && (
                        <span className="steps-tl-dur mono">{stepDurationLabel}</span>
                      )}
                      {stepErrorCount > 0 && (
                        <span className="tool-activity-err-badge">
                          {isVi ? `${stepErrorCount} lỗi` : `${stepErrorCount} err`}
                        </span>
                      )}
                      {hasChildren && (
                        <span className="steps-tl-chevron" aria-hidden="true">
                          {isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                        </span>
                      )}
                    </span>
                  </button>

                  {isOpen && hasChildren && (
                    <div className="steps-tl-tools">
                      <ToolExecutionRows
                        tools={stepTools}
                        runningTool={stepRunningTool}
                        isVi={isVi}
                        onOpenFileLink={onOpenFileLink}
                      />
                    </div>
                  )}
                </div>
              </div>
            );
          })}

          {live && hiddenPendingCount > 0 && (
            <div className="steps-tl-item is-last is-future-toggle">
              <div className="steps-tl-rail">
                <button
                  type="button"
                  className="steps-tl-dot-btn is-clickable"
                  onClick={() => setShowPending(true)}
                  aria-label={
                    isVi
                      ? `Hiện ${hiddenPendingCount} bước tiếp theo`
                      : `Show ${hiddenPendingCount} upcoming steps`
                  }
                >
                  <span className="steps-tl-dot-future" aria-hidden="true">
                    <Plus size={10} strokeWidth={2.2} />
                  </span>
                </button>
              </div>
              <div className="steps-tl-body">
                <button
                  type="button"
                  className="steps-tl-future-btn"
                  onClick={() => setShowPending(true)}
                >
                  {isVi
                    ? `+ ${hiddenPendingCount} bước tiếp theo`
                    : `+ ${hiddenPendingCount} upcoming steps`}
                </button>
              </div>
            </div>
          )}

          {live && showPending && steps.some((s) => s.status === "pending") && (
            <div className="steps-tl-collapse-future">
              <button
                type="button"
                className="steps-tl-future-link"
                onClick={() => setShowPending(false)}
              >
                {isVi ? "Thu gọn các bước chưa tới" : "Hide upcoming steps"}
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
});
