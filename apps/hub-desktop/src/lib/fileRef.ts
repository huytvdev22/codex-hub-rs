export interface ParsedFileRefSpec {
  raw: string;
  path: string;
  startLine?: number;
  endLine?: number;
  lineLabel?: string;
}

function parsePositiveLine(raw: string): number | undefined {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return undefined;
  const num = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(num) || num < 1 || num > 999_999) return undefined;
  return num;
}

function parseLineRangeSuffix(suffix: string): { startLine: number; endLine: number } | null {
  const s = suffix.trim().replace(/^[Ll]/, "");
  if (!s) return null;
  const m = s.match(/^(\d+)\s*[-–]\s*[Ll]?(\d+)$/);
  if (m) {
    const a = parsePositiveLine(m[1]);
    const b = parsePositiveLine(m[2]);
    if (a !== undefined && b !== undefined) {
      return a <= b ? { startLine: a, endLine: b } : { startLine: b, endLine: a };
    }
    return null;
  }
  const single = parsePositiveLine(s);
  if (single !== undefined) {
    return { startLine: single, endLine: single };
  }
  return null;
}

/**
 * Tách đường dẫn tệp sạch và dải dòng (`#L12-L28`, `:12-28`, `:12`, `#L12`, ...).
 * Dùng `path` sạch cho `<FileTypeIcon name={path} />` để giữ đúng màu & icon theo đuôi tệp.
 */
export function parseFileRefSpec(raw: string): ParsedFileRefSpec {
  const trimmed = raw.trim();
  if (!trimmed) return { raw: trimmed, path: trimmed };

  const hashIdx = trimmed.lastIndexOf("#");
  if (hashIdx > 0) {
    const base = trimmed.slice(0, hashIdx);
    const range = parseLineRangeSuffix(trimmed.slice(hashIdx + 1));
    if (range) {
      const lineLabel =
        range.startLine === range.endLine
          ? `${range.startLine}`
          : `${range.startLine}–${range.endLine}`;
      return { raw: trimmed, path: base, ...range, lineLabel };
    }
  }

  const colonIdx = trimmed.lastIndexOf(":");
  // Bảo toàn dấu `:` ở ổ đĩa Windows (vd `C:\repo\main.rs`).
  if (colonIdx > 1 || (colonIdx === 1 && !/^[A-Za-z]/.test(trimmed))) {
    const base = trimmed.slice(0, colonIdx);
    const range = parseLineRangeSuffix(trimmed.slice(colonIdx + 1));
    if (range) {
      const lineLabel =
        range.startLine === range.endLine
          ? `${range.startLine}`
          : `${range.startLine}–${range.endLine}`;
      return { raw: trimmed, path: base, ...range, lineLabel };
    }
  }

  return { raw: trimmed, path: trimmed };
}

/** Định dạng tham chiếu chuẩn hóa (`path`, `path:start`, hoặc `path:start-end`). */
export function formatFileRefSpec(path: string, startLine?: number, endLine?: number): string {
  const clean = path.trim();
  if (!clean) return clean;
  if (startLine === undefined || !Number.isFinite(startLine) || startLine < 1) {
    return clean;
  }
  const s = Math.floor(startLine);
  const e =
    endLine !== undefined && Number.isFinite(endLine) && endLine >= 1
      ? Math.floor(endLine)
      : s;
  const lo = Math.min(s, e);
  const hi = Math.max(s, e);
  return lo === hi ? `${clean}:${lo}` : `${clean}:${lo}-${hi}`;
}
