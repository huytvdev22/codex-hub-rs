import { useMemo, useState } from "react";
import type { DiagnosticEntry, PerformanceEntry, UsageResponse } from "../lib/api";

export interface ResourceHistoryPoint {
  ts: number;
  ramMb: number;
  cpuPct: number;
}

function fmtShortMs(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0ms";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

function getEffectiveGenMs(item: PerformanceEntry): number {
  if (typeof item.generationMs === "number" && item.generationMs > 0) {
    return item.generationMs;
  }
  return Math.max(0, item.totalTurnMs - item.timeToSubmitMs);
}

function getEffectiveTps(item: PerformanceEntry): number | null {
  if (typeof item.outputTokensPerSec === "number" && Number.isFinite(item.outputTokensPerSec) && item.outputTokensPerSec > 0) {
    return item.outputTokensPerSec;
  }
  const genMs = getEffectiveGenMs(item);
  if (typeof item.outputTokens === "number" && item.outputTokens > 0 && genMs > 0) {
    return Math.round((item.outputTokens / (genMs / 1000)) * 10) / 10;
  }
  return null;
}

function clampPct(value: number): number {
  if (!Number.isFinite(value) || value < 0) return 0;
  return Math.min(100, value);
}

function buildSmoothPath(points: Array<{ x: number; y: number }>): string {
  if (points.length === 0) return "";
  if (points.length === 1) return `M ${points[0].x} ${points[0].y}`;
  let d = `M ${points[0].x.toFixed(1)} ${points[0].y.toFixed(1)}`;
  for (let i = 1; i < points.length; i += 1) {
    const prev = points[i - 1];
    const curr = points[i];
    const midX = (prev.x + curr.x) / 2;
    d += ` C ${midX.toFixed(1)} ${prev.y.toFixed(1)}, ${midX.toFixed(1)} ${curr.y.toFixed(1)}, ${curr.x.toFixed(1)} ${curr.y.toFixed(1)}`;
  }
  return d;
}

/** Mini sparkline trong thẻ KPI Tài nguyên */
export function MiniKpiSparkline({ values }: { values: number[] }) {
  const path = useMemo(() => {
    const series = values.length >= 2 ? values : values.length === 1 ? [values[0], values[0]] : [];
    if (series.length < 2) return "";
    const w = 78;
    const h = 26;
    const pad = 2;
    const min = Math.min(...series);
    const max = Math.max(...series);
    const span = Math.max(max - min, Math.max(max * 0.15, 4));
    const pts = series.map((v, i) => ({
      x: pad + (i / (series.length - 1)) * (w - pad * 2),
      y: h - pad - ((v - min) / span) * (h - pad * 2),
    }));
    return buildSmoothPath(pts);
  }, [values]);

  if (!path) return null;
  return (
    <svg className="kpi-sparkline-svg" width={78} height={26} viewBox="0 0 78 26" aria-hidden="true">
      <path d={path} fill="none" stroke="var(--primary)" strokeWidth={1.8} strokeLinecap="round" />
    </svg>
  );
}

/** Biểu đồ cột stacked 24 khung giờ từ Diagnostics */
export function HourlyActivityChart({
  entries,
  isVi,
}: {
  entries: DiagnosticEntry[];
  isVi: boolean;
}) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const buckets = useMemo(() => {
    const now = new Date();
    const currentHourStart = new Date(
      now.getFullYear(),
      now.getMonth(),
      now.getDate(),
      now.getHours(),
      0,
      0,
      0,
    ).getTime();
    const arr = Array.from({ length: 24 }, (_, idx) => {
      const hourStart = currentHourStart - (23 - idx) * 3_600_000;
      const h = new Date(hourStart).getHours();
      return {
        hourStart,
        label: `${String(h).padStart(2, "0")}h`,
        clock: `${String(h).padStart(2, "0")}:00`,
        ok: 0,
        err: 0,
        blocked: 0,
        total: 0,
      };
    });
    const slice = entries.slice(-800);
    for (const ev of slice) {
      if (!ev.timestampMs) continue;
      const diff = Math.floor((ev.timestampMs - arr[0].hourStart) / 3_600_000);
      if (diff < 0 || diff >= 24) continue;
      const s = ev.status.toLowerCase();
      const cat = (ev.category ?? "").toLowerCase();
      if (s === "blocked" || cat === "blocked" || cat === "quota") {
        arr[diff].blocked += 1;
      } else if (s !== "ok") {
        arr[diff].err += 1;
      } else {
        arr[diff].ok += 1;
      }
      arr[diff].total += 1;
    }
    return arr;
  }, [entries]);

  const maxTotal = Math.max(1, ...buckets.map((b) => b.total));
  const hasAny = buckets.some((b) => b.total > 0);
  const w = 620;
  const h = 196;
  const padL = 28;
  const padR = 8;
  const padT = 16;
  const padB = 26;
  const plotW = w - padL - padR;
  const plotH = h - padT - padB;
  const slotW = plotW / 24;
  const barW = Math.max(8, slotW - 7);

  if (!hasAny) {
    return (
      <div className="chart-empty">
        {isVi ? "Chưa có lượt nào trong 24 giờ qua." : "No requests recorded in the last 24h."}
      </div>
    );
  }

  const activeBucket = hoverIdx !== null ? buckets[hoverIdx] : null;
  const tooltipLeftPct =
    hoverIdx !== null ? Math.min(86, Math.max(14, ((hoverIdx + 0.5) / 24) * 100)) : 50;

  return (
    <div className="chart-svg-wrap" onMouseLeave={() => setHoverIdx(null)}>
      {activeBucket && (
        <div className="chart-tooltip" style={{ left: `${tooltipLeftPct}%` }}>
          <div>
            <strong>{activeBucket.clock}</strong> — {activeBucket.total}{" "}
            {isVi ? "lượt" : "turns"}
          </div>
          <div className="chart-tooltip-sub">
            {activeBucket.ok} OK · {activeBucket.err} {isVi ? "lỗi" : "err"} ·{" "}
            {activeBucket.blocked} blocked
          </div>
        </div>
      )}
      <svg className="chart-svg" viewBox={`0 0 ${w} ${h}`} role="img" aria-label="24h activity chart">
        {[0.25, 0.5, 0.75, 1].map((t) => {
          const y = padT + plotH * (1 - t);
          return (
            <line
              key={t}
              x1={padL}
              x2={w - padR}
              y1={y}
              y2={y}
              stroke="var(--border-light)"
              strokeDasharray="3 3"
            />
          );
        })}
        <text
          x={padL - 6}
          y={padT + 4}
          textAnchor="end"
          fontSize="9.5"
          fill="var(--text-tertiary)"
          style={{ fontFamily: "var(--font-mono)" }}
        >
          {maxTotal}
        </text>
        <text
          x={padL - 6}
          y={padT + plotH * 0.5 + 3}
          textAnchor="end"
          fontSize="9.5"
          fill="var(--text-tertiary)"
          style={{ fontFamily: "var(--font-mono)" }}
        >
          {Math.round(maxTotal / 2)}
        </text>
        <line
          x1={padL}
          x2={w - padR}
          y1={padT + plotH}
          y2={padT + plotH}
          stroke="var(--border)"
          strokeWidth={1}
        />
        {buckets.map((b, idx) => {
          const x = padL + idx * slotW + (slotW - barW) / 2;
          const okH = (b.ok / maxTotal) * plotH;
          const errH = (b.err / maxTotal) * plotH;
          const blkH = (b.blocked / maxTotal) * plotH;
          const baseY = padT + plotH;
          const isHover = hoverIdx === idx;
          return (
            <g
              key={b.hourStart}
              onMouseEnter={() => setHoverIdx(idx)}
              style={{ cursor: "pointer" }}
            >
              <rect
                x={padL + idx * slotW}
                y={padT}
                width={slotW}
                height={plotH}
                fill={isHover ? "var(--bg-control-hover)" : "transparent"}
                rx={3}
              />
              {b.total === 0 && (
                <rect
                  x={x}
                  y={baseY - 2}
                  width={barW}
                  height={2}
                  fill="var(--border)"
                  rx={1}
                  opacity={isHover ? 0.9 : 0.45}
                />
              )}
              {b.ok > 0 && (
                <rect
                  x={x}
                  y={baseY - okH}
                  width={barW}
                  height={Math.max(2, okH)}
                  fill="var(--success)"
                  rx={2}
                  opacity={hoverIdx === null || isHover ? 0.92 : 0.45}
                />
              )}
              {b.err > 0 && (
                <rect
                  x={x}
                  y={baseY - okH - errH}
                  width={barW}
                  height={Math.max(2, errH)}
                  fill="var(--danger)"
                  rx={1.5}
                  opacity={hoverIdx === null || isHover ? 0.92 : 0.45}
                />
              )}
              {b.blocked > 0 && (
                <rect
                  x={x}
                  y={baseY - okH - errH - blkH}
                  width={barW}
                  height={Math.max(2, blkH)}
                  fill="var(--warning)"
                  rx={1.5}
                  opacity={hoverIdx === null || isHover ? 0.95 : 0.45}
                />
              )}
              {(idx % 4 === 0 || idx === 23) && (
                <text
                  x={padL + idx * slotW + slotW / 2}
                  y={h - 7}
                  textAnchor="middle"
                  fontSize="10"
                  fill="var(--text-tertiary)"
                  style={{ fontFamily: "var(--font-mono)" }}
                >
                  {b.label}
                </text>
              )}
            </g>
          );
        })}
      </svg>
    </div>
  );
}

/** Biểu đồ độ trễ 20 lượt gần nhất (Submit + Generate) */
export function RecentLatencyChart({
  entries,
  isVi,
}: {
  entries: PerformanceEntry[];
  isVi: boolean;
}) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const items = useMemo(() => entries.slice(-20), [entries]);
  if (items.length === 0) {
    return (
      <div className="chart-empty">
        {isVi ? "Chưa có bản ghi hiệu năng nào." : "No performance entries recorded yet."}
      </div>
    );
  }

  const maxMs = Math.max(1000, ...items.map((x) => x.totalTurnMs));
  const avgMs = Math.round(items.reduce((s, x) => s + x.totalTurnMs, 0) / items.length);
  const w = 620;
  const h = 196;
  const padL = 8;
  const padR = 8;
  const padT = 18;
  const padB = 26;
  const plotW = w - padL - padR;
  const plotH = h - padT - padB;
  const slotW = plotW / Math.max(items.length, 1);
  const barW = Math.min(22, Math.max(8, slotW - 6));
  const avgY = padT + plotH * (1 - avgMs / maxMs);

  const activeItem = hoverIdx !== null ? items[hoverIdx] : null;
  const tooltipLeftPct =
    hoverIdx !== null
      ? Math.min(82, Math.max(18, ((hoverIdx + 0.5) / items.length) * 100))
      : 50;

  return (
    <div className="chart-svg-wrap" onMouseLeave={() => setHoverIdx(null)}>
      {activeItem && (
        <div className="chart-tooltip" style={{ left: `${tooltipLeftPct}%` }}>
          <div>
            <strong>{activeItem.modelSlug}</strong> · {fmtShortMs(activeItem.totalTurnMs)}
          </div>
          <div className="chart-tooltip-sub">
            {activeItem.provider}/{activeItem.profileId} · Submit{" "}
            {fmtShortMs(activeItem.timeToSubmitMs)} · Gen{" "}
            {fmtShortMs(getEffectiveGenMs(activeItem))}
            {(() => {
              const tps = getEffectiveTps(activeItem);
              if (tps == null) return null;
              const outLabel =
                typeof activeItem.outputTokens === "number"
                  ? ` · ${activeItem.outputTokens.toLocaleString()} tok`
                  : "";
              return `${outLabel} · ${tps.toFixed(1)} tok/s`;
            })()}
          </div>
        </div>
      )}
      <svg className="chart-svg" viewBox={`0 0 ${w} ${h}`} role="img" aria-label="Recent latency chart">
        {[0.25, 0.5, 0.75, 1].map((t) => {
          const y = padT + plotH * (1 - t);
          return (
            <line
              key={t}
              x1={padL}
              x2={w - padR}
              y1={y}
              y2={y}
              stroke="var(--border-light)"
              strokeDasharray="3 3"
            />
          );
        })}
        <line
          x1={padL}
          x2={w - padR}
          y1={avgY}
          y2={avgY}
          stroke="var(--warning)"
          strokeDasharray="4 4"
          strokeWidth={1.2}
          opacity={0.75}
        />
        <text
          x={w - padR}
          y={Math.max(11, avgY - 4)}
          textAnchor="end"
          fontSize="9.5"
          fill="var(--warning)"
          style={{ fontFamily: "var(--font-mono)" }}
        >
          avg {fmtShortMs(avgMs)}
        </text>
        {items.map((item, idx) => {
          const x = padL + idx * slotW + (slotW - barW) / 2;
          const submitMs = Math.min(item.timeToSubmitMs, item.totalTurnMs);
          const genMs = Math.max(0, item.totalTurnMs - submitMs);
          const subH = (submitMs / maxMs) * plotH;
          const genH = (genMs / maxMs) * plotH;
          const baseY = padT + plotH;
          const isHover = hoverIdx === idx;
          return (
            <g
              key={`${item.traceId}-${idx}`}
              onMouseEnter={() => setHoverIdx(idx)}
              style={{ cursor: "pointer" }}
            >
              <rect
                x={padL + idx * slotW}
                y={padT}
                width={slotW}
                height={plotH}
                fill={isHover ? "var(--bg-control-hover)" : "transparent"}
                rx={3}
              />
              {subH > 0 && (
                <rect
                  x={x}
                  y={baseY - subH}
                  width={barW}
                  height={Math.max(2, subH)}
                  fill="var(--primary)"
                  rx={1.5}
                  opacity={hoverIdx === null || isHover ? 0.95 : 0.45}
                />
              )}
              {genH > 0 && (
                <rect
                  x={x}
                  y={baseY - subH - genH}
                  width={barW}
                  height={Math.max(2, genH)}
                  fill="var(--info)"
                  rx={2}
                  opacity={hoverIdx === null || isHover ? 0.78 : 0.35}
                />
              )}
              {(idx === 0 || idx === Math.floor(items.length / 2) || idx === items.length - 1) && (
                <text
                  x={padL + idx * slotW + slotW / 2}
                  y={h - 7}
                  textAnchor="middle"
                  fontSize="10"
                  fill="var(--text-tertiary)"
                  style={{ fontFamily: "var(--font-mono)" }}
                >
                  #{idx + 1}
                </text>
              )}
            </g>
          );
        })}
      </svg>
    </div>
  );
}

/** Biểu đồ tốc độ sinh token đầu ra (tok/s) của 20 lượt gần nhất có đo token */
export function RecentThroughputChart({
  entries,
  isVi,
}: {
  entries: PerformanceEntry[];
  isVi: boolean;
}) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const items = useMemo(() => {
    const withTps: Array<{ entry: PerformanceEntry; tps: number; genMs: number }> = [];
    for (let i = entries.length - 1; i >= 0 && withTps.length < 20; i -= 1) {
      const entry = entries[i];
      const tps = getEffectiveTps(entry);
      if (tps != null && tps > 0) {
        withTps.push({ entry, tps, genMs: getEffectiveGenMs(entry) });
      }
    }
    return withTps.reverse();
  }, [entries]);

  if (items.length === 0) {
    return (
      <div className="chart-empty">
        {isVi
          ? "Chưa có lượt chạy nào ghi nhận token đầu ra (hãy chạy 1 lượt mới để bắt đầu đo tok/s)."
          : "No turns with output token measurements yet (run a new turn to start measuring tok/s)."}
      </div>
    );
  }

  const maxTps = Math.max(10, ...items.map((x) => x.tps));
  let sumOut = 0;
  let sumGenMs = 0;
  for (const x of items) {
    if (typeof x.entry.outputTokens === "number" && x.entry.outputTokens > 0 && x.genMs > 0) {
      sumOut += x.entry.outputTokens;
      sumGenMs += x.genMs;
    }
  }
  const avgTps =
    sumOut > 0 && sumGenMs > 0
      ? Math.round((sumOut / (sumGenMs / 1000)) * 10) / 10
      : Math.round((items.reduce((s, x) => s + x.tps, 0) / items.length) * 10) / 10;

  const w = 620;
  const h = 196;
  const padL = 8;
  const padR = 8;
  const padT = 18;
  const padB = 26;
  const plotW = w - padL - padR;
  const plotH = h - padT - padB;
  const slotW = plotW / Math.max(items.length, 1);
  const barW = Math.min(22, Math.max(8, slotW - 6));
  const avgY = padT + plotH * (1 - avgTps / maxTps);

  const activeItem = hoverIdx !== null ? items[hoverIdx] : null;
  const tooltipLeftPct =
    hoverIdx !== null
      ? Math.min(82, Math.max(18, ((hoverIdx + 0.5) / items.length) * 100))
      : 50;

  return (
    <div className="chart-svg-wrap" onMouseLeave={() => setHoverIdx(null)}>
      {activeItem && (
        <div className="chart-tooltip" style={{ left: `${tooltipLeftPct}%` }}>
          <div>
            <strong>{activeItem.entry.modelSlug}</strong> · {activeItem.tps.toFixed(1)} tok/s
          </div>
          <div className="chart-tooltip-sub">
            {activeItem.entry.provider}/{activeItem.entry.profileId} ·{" "}
            {(activeItem.entry.outputTokens ?? 0).toLocaleString()} tok /{" "}
            {fmtShortMs(activeItem.genMs)}
            {activeItem.entry.totalTurnMs > 0 &&
            typeof activeItem.entry.outputTokens === "number" &&
            activeItem.entry.outputTokens > 0
              ? ` · e2e ${(activeItem.entry.outputTokens / (activeItem.entry.totalTurnMs / 1000)).toFixed(1)} tok/s`
              : ""}
          </div>
        </div>
      )}
      <svg className="chart-svg" viewBox={`0 0 ${w} ${h}`} role="img" aria-label="Recent throughput chart">
        {[0.25, 0.5, 0.75, 1].map((t) => {
          const y = padT + plotH * (1 - t);
          return (
            <line
              key={t}
              x1={padL}
              x2={w - padR}
              y1={y}
              y2={y}
              stroke="var(--border-light)"
              strokeDasharray="3 3"
            />
          );
        })}
        <line
          x1={padL}
          x2={w - padR}
          y1={avgY}
          y2={avgY}
          stroke="var(--warning)"
          strokeDasharray="4 4"
          strokeWidth={1.2}
          opacity={0.75}
        />
        <text
          x={w - padR}
          y={Math.max(11, avgY - 4)}
          textAnchor="end"
          fontSize="9.5"
          fill="var(--warning)"
          style={{ fontFamily: "var(--font-mono)" }}
        >
          avg {avgTps.toFixed(1)} tok/s
        </text>
        {items.map((item, idx) => {
          const x = padL + idx * slotW + (slotW - barW) / 2;
          const barH = (item.tps / maxTps) * plotH;
          const baseY = padT + plotH;
          const isHover = hoverIdx === idx;
          return (
            <g
              key={`${item.entry.traceId}-${idx}`}
              onMouseEnter={() => setHoverIdx(idx)}
              style={{ cursor: "pointer" }}
            >
              <rect
                x={padL + idx * slotW}
                y={padT}
                width={slotW}
                height={plotH}
                fill={isHover ? "var(--bg-control-hover)" : "transparent"}
                rx={3}
              />
              {barH > 0 && (
                <rect
                  x={x}
                  y={baseY - barH}
                  width={barW}
                  height={Math.max(2, barH)}
                  fill="var(--primary)"
                  rx={2}
                  opacity={hoverIdx === null || isHover ? 0.92 : 0.42}
                />
              )}
              {(idx === 0 || idx === Math.floor(items.length / 2) || idx === items.length - 1) && (
                <text
                  x={padL + idx * slotW + slotW / 2}
                  y={h - 7}
                  textAnchor="middle"
                  fontSize="10"
                  fill="var(--text-tertiary)"
                  style={{ fontFamily: "var(--font-mono)" }}
                >
                  #{idx + 1}
                </text>
              )}
            </g>
          );
        })}
      </svg>
    </div>
  );
}

/** Donut tỉ lệ kết quả 24h */
export function OutcomeDonutChart({
  okCount,
  errorCount,
  blockedCount,
  successRatePct,
  isVi,
}: {
  okCount: number;
  errorCount: number;
  blockedCount: number;
  successRatePct: number;
  isVi: boolean;
}) {
  const total = okCount + errorCount + blockedCount;
  const r = 36;
  const circ = 2 * Math.PI * r;
  const segments = [
    { key: "ok", label: isVi ? "Thành công" : "Succeeded", value: okCount, color: "var(--success)" },
    { key: "err", label: isVi ? "Lỗi" : "Errors", value: errorCount, color: "var(--danger)" },
    { key: "blk", label: "Blocked", value: blockedCount, color: "var(--warning)" },
  ];

  let offsetAcc = 0;
  return (
    <div className="donut-wrap">
      <div className="donut-svg-box">
        <svg viewBox="0 0 96 96" width={96} height={96} role="img" aria-label="24h outcome ratio">
          <circle
            cx={48}
            cy={48}
            r={r}
            fill="none"
            stroke="var(--bg-muted)"
            strokeWidth={10}
          />
          {total > 0 &&
            segments.map((seg) => {
              if (seg.value <= 0) return null;
              const len = (seg.value / total) * circ;
              const dashOffset = -offsetAcc;
              offsetAcc += len;
              return (
                <circle
                  key={seg.key}
                  cx={48}
                  cy={48}
                  r={r}
                  fill="none"
                  stroke={seg.color}
                  strokeWidth={10}
                  strokeDasharray={`${Math.max(2, len - 1)} ${circ}`}
                  strokeDashoffset={dashOffset}
                  strokeLinecap="butt"
                  transform="rotate(-90 48 48)"
                />
              );
            })}
        </svg>
        <div className="donut-center">
          {total > 0 ? `${Math.round(successRatePct * 10) / 10}%` : "—"}
        </div>
      </div>

      <div className="donut-legend">
        {segments.map((seg) => (
          <div key={seg.key} className="donut-legend-row">
            <span className="donut-legend-label">
              <span className="donut-legend-dot" style={{ background: seg.color }} />
              {seg.label}
            </span>
            <span className="donut-legend-val">{seg.value}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

/** Area Sparkline live cho RAM & CPU + breakdown bar Rust / WebView / Chrome */
export function LiveResourceSparkline({
  history,
  rustMb,
  webviewMb,
  chromeMb,
  mode,
}: {
  history: ResourceHistoryPoint[];
  rustMb: number;
  webviewMb: number;
  chromeMb: number;
  mode: "ram" | "cpu";
}) {
  const gradId = mode === "ram" ? "res-area-ram" : "res-area-cpu";
  const series = useMemo(() => {
    const raw = history.map((p) => (mode === "ram" ? p.ramMb : p.cpuPct));
    if (raw.length === 0) return [0, 0];
    if (raw.length === 1) return [raw[0], raw[0]];
    return raw;
  }, [history, mode]);

  const w = 340;
  const h = 76;
  const padL = 38;
  const padR = 4;
  const padY = 8;
  const min = Math.min(...series);
  const max = Math.max(...series);
  const rawSpan = max - min;
  const mid = (max + min) / 2;
  const paddedSpan = Math.max(
    rawSpan * 1.4,
    mode === "ram" ? Math.max(mid * 0.4, 24) : Math.max(mid * 0.8, 10),
  );
  const floor = Math.max(0, mid - paddedSpan * 0.55);
  const ceil = floor + paddedSpan;
  const effSpan = Math.max(ceil - floor, 1);
  const ceilLabel = mode === "ram" ? `${Math.round(ceil)}` : `${Math.round(ceil)}%`;
  const floorLabel = mode === "ram" ? `${Math.round(floor)}` : `${Math.round(floor)}%`;

  const pts = series.map((v, i) => ({
    x: padL + (i / (series.length - 1)) * (w - padL - padR),
    y: h - padY - Math.min(1, Math.max(0, (v - floor) / effSpan)) * (h - padY * 2),
  }));
  const linePath = buildSmoothPath(pts);
  const areaPath = `${linePath} L ${pts[pts.length - 1].x.toFixed(1)} ${h - padY} L ${pts[0].x.toFixed(1)} ${h - padY} Z`;

  const totalMb = Math.max(0.1, rustMb + webviewMb + chromeMb);
  const rustPct = clampPct((rustMb / totalMb) * 100);
  const wvPct = clampPct((webviewMb / totalMb) * 100);
  const chrPct = clampPct((chromeMb / totalMb) * 100);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <svg className="chart-svg" viewBox={`0 0 ${w} ${h}`} role="img" aria-label="Live resource curve">
        <defs>
          <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="var(--primary)" stopOpacity="0.24" />
            <stop offset="100%" stopColor="var(--primary)" stopOpacity="0.02" />
          </linearGradient>
        </defs>
        <line x1={padL} x2={w - padR} y1={padY} y2={padY} stroke="var(--border-light)" strokeDasharray="3 3" />
        <line x1={padL} x2={w - padR} y1={h - padY} y2={h - padY} stroke="var(--border)" />
        <text
          x={padL - 5}
          y={padY + 3.5}
          textAnchor="end"
          fontSize="9.5"
          fill="var(--text-tertiary)"
          style={{ fontFamily: "var(--font-mono)" }}
        >
          {ceilLabel}
        </text>
        <text
          x={padL - 5}
          y={h - padY + 3}
          textAnchor="end"
          fontSize="9.5"
          fill="var(--text-tertiary)"
          style={{ fontFamily: "var(--font-mono)" }}
        >
          {floorLabel}
        </text>
        <path d={areaPath} fill={`url(#${gradId})`} />
        <path d={linePath} fill="none" stroke="var(--primary)" strokeWidth={2} strokeLinecap="round" />
      </svg>

      <div className="stack-bar-track">
        {rustMb > 0 && (
          <div className="stack-bar-seg" style={{ width: `${rustPct}%`, background: "var(--primary)" }} />
        )}
        {webviewMb > 0 && (
          <div className="stack-bar-seg" style={{ width: `${wvPct}%`, background: "var(--info)" }} />
        )}
        {chromeMb > 0 && (
          <div className="stack-bar-seg" style={{ width: `${chrPct}%`, background: "var(--warning)" }} />
        )}
      </div>

      <div className="stack-legend">
        <span className="stack-legend-item">
          <span className="stack-legend-dot" style={{ background: "var(--primary)" }} />
          Rust {rustMb.toFixed(0)} MB
        </span>
        <span className="stack-legend-item">
          <span className="stack-legend-dot" style={{ background: "var(--info)" }} />
          WebView {webviewMb.toFixed(0)} MB
        </span>
        <span className="stack-legend-item">
          <span className="stack-legend-dot" style={{ background: "var(--warning)" }} />
          Chrome {chromeMb.toFixed(0)} MB
        </span>
      </div>
    </div>
  );
}

/** Thanh phân rã độ trễ trung bình 5 pha */
export function PhaseBreakdownBar({
  entries,
  isVi,
}: {
  entries: PerformanceEntry[];
  isVi: boolean;
}) {
  const avg = useMemo(() => {
    if (entries.length === 0) return null;
    const n = entries.length;
    const acquire = entries.reduce((s, x) => s + x.acquireMs, 0) / n;
    const cdp = entries.reduce((s, x) => s + x.cdpConnectMs, 0) / n;
    const model = entries.reduce((s, x) => s + x.modelSelectMs, 0) / n;
    const submitRaw = entries.reduce((s, x) => s + x.timeToSubmitMs, 0) / n;
    const total = entries.reduce((s, x) => s + x.totalTurnMs, 0) / n;
    const submit = Math.max(0, submitRaw - acquire - cdp - model);
    const generate = Math.max(0, total - Math.max(submitRaw, acquire + cdp + model));
    return { acquire, cdp, model, submit, generate, total };
  }, [entries]);

  if (!avg) {
    return (
      <div className="chart-empty" style={{ padding: "14px 0" }}>
        {isVi ? "Chưa có dữ liệu phân rã độ trễ." : "No phase breakdown data yet."}
      </div>
    );
  }

  const sum = Math.max(1, avg.acquire + avg.cdp + avg.model + avg.submit + avg.generate);
  const segs = [
    { key: "acq", label: "Acquire", ms: avg.acquire, color: "var(--primary)" },
    { key: "cdp", label: "Connect", ms: avg.cdp, color: "var(--info)" },
    { key: "mdl", label: "Model", ms: avg.model, color: "#a855f7" },
    { key: "sub", label: "Submit", ms: avg.submit, color: "var(--warning)" },
    { key: "gen", label: "Generate", ms: avg.generate, color: "var(--success)" },
  ];

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div className="stack-bar-track tall">
        {segs.map((seg) =>
          seg.ms > 0 ? (
            <div
              key={seg.key}
              className="stack-bar-seg"
              style={{ width: `${(seg.ms / sum) * 100}%`, background: seg.color }}
              title={`${seg.label}: ${fmtShortMs(seg.ms)}`}
            />
          ) : null,
        )}
      </div>
      <div className="stack-legend">
        {segs.map((seg) => (
          <span key={seg.key} className="stack-legend-item">
            <span className="stack-legend-dot" style={{ background: seg.color }} />
            <span style={{ color: "var(--text-secondary)" }}>{seg.label}</span>
            <strong style={{ color: "var(--text-primary)" }}>{fmtShortMs(seg.ms)}</strong>
          </span>
        ))}
      </div>
    </div>
  );
}

/** Thanh tỷ trọng Usage (Chat / Image / TTS & Input / Output tokens) */
export function UsageDistributionBars({
  usage,
  isVi,
}: {
  usage: UsageResponse;
  isVi: boolean;
}) {
  const totalReqs = Math.max(
    0,
    usage.chat.requests + usage.image.requests + usage.tts.requests,
  );
  const totalTokens = Math.max(0, usage.chat.inputTokens + usage.chat.outputTokens);

  const reqSegs = [
    { key: "chat", label: "Chat", val: usage.chat.requests, color: "var(--primary)" },
    { key: "img", label: "Image", val: usage.image.requests, color: "var(--info)" },
    { key: "tts", label: "TTS", val: usage.tts.requests, color: "var(--success)" },
  ];

  return (
    <div className="perf-charts-grid">
      <div className="chart-card">
        <div className="chart-card-header">
          <span className="chart-card-title">
            {isVi ? "Phân bổ yêu cầu" : "Request distribution"}
          </span>
          <span className="chart-card-value">{totalReqs}</span>
        </div>
        <div className="stack-bar-track tall">
          {totalReqs > 0 &&
            reqSegs.map((s) =>
              s.val > 0 ? (
                <div
                  key={s.key}
                  className="stack-bar-seg"
                  style={{ width: `${(s.val / totalReqs) * 100}%`, background: s.color }}
                />
              ) : null,
            )}
        </div>
        <div className="stack-legend">
          {reqSegs.map((s) => (
            <span key={s.key} className="stack-legend-item">
              <span className="stack-legend-dot" style={{ background: s.color }} />
              {s.label}: <strong style={{ color: "var(--text-primary)" }}>{s.val}</strong>
            </span>
          ))}
        </div>
      </div>

      <div className="chart-card">
        <div className="chart-card-header">
          <span className="chart-card-title">
            {isVi ? "Tỷ trọng Token (Chat)" : "Token ratio (Chat)"}
          </span>
          <span className="chart-card-value">{totalTokens.toLocaleString()}</span>
        </div>
        <div className="stack-bar-track tall">
          {totalTokens > 0 && (
            <>
              <div
                className="stack-bar-seg"
                style={{
                  width: `${(usage.chat.inputTokens / totalTokens) * 100}%`,
                  background: "var(--primary)",
                }}
              />
              <div
                className="stack-bar-seg"
                style={{
                  width: `${(usage.chat.outputTokens / totalTokens) * 100}%`,
                  background: "var(--success)",
                }}
              />
            </>
          )}
        </div>
        <div className="stack-legend">
          <span className="stack-legend-item">
            <span className="stack-legend-dot" style={{ background: "var(--primary)" }} />
            Input:{" "}
            <strong style={{ color: "var(--text-primary)" }}>
              {usage.chat.inputTokens.toLocaleString()}
            </strong>
          </span>
          <span className="stack-legend-item">
            <span className="stack-legend-dot" style={{ background: "var(--success)" }} />
            Output:{" "}
            <strong style={{ color: "var(--text-primary)" }}>
              {usage.chat.outputTokens.toLocaleString()}
            </strong>
          </span>
        </div>
      </div>
    </div>
  );
}
