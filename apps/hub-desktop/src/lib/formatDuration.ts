/**
 * Định dạng thời lượng theo ngôn ngữ tự nhiên (VI/EN) thay vì chỉ hiện số giây thô (`354s`).
 * - `< 1s`: `<1s` (hoặc `24ms` khi `subSecondDetail = true`)
 * - `1s – 9.9s`: `6.2s` / `6s` (nếu không phải live ticker)
 * - `10s – 59s`: `34s`
 * - `1m – 59m`: `5p 54s` (VI) / `5m 54s` (EN)
 * - `>= 1h`: `1g 05p` (VI) / `1h 05m` (EN)
 */
export function formatDurationHuman(
  ms: number,
  opts?: { isVi?: boolean; live?: boolean; subSecondDetail?: boolean },
): string {
  const isVi = opts?.isVi ?? true;
  const live = opts?.live ?? false;
  const subSecondDetail = opts?.subSecondDetail ?? false;

  if (!Number.isFinite(ms) || ms <= 0) {
    if (subSecondDetail) return "<1ms";
    return live ? "0s" : "<1s";
  }
  if (ms < 1000) {
    if (subSecondDetail) return `${Math.max(1, Math.round(ms))}ms`;
    return live ? "0s" : "<1s";
  }

  const totalSec = ms / 1000;
  if (totalSec < 60) {
    if (!live && totalSec < 10) {
      const rounded = Math.round(totalSec * 10) / 10;
      return rounded % 1 === 0 ? `${rounded.toFixed(0)}s` : `${rounded.toFixed(1)}s`;
    }
    return `${Math.round(totalSec)}s`;
  }

  const wholeSec = Math.round(totalSec);
  if (wholeSec < 3600) {
    const mins = Math.floor(wholeSec / 60);
    const secs = wholeSec % 60;
    const minUnit = isVi ? "p" : "m";
    return secs === 0 ? `${mins}${minUnit}` : `${mins}${minUnit} ${secs}s`;
  }

  const hours = Math.floor(wholeSec / 3600);
  const mins = Math.floor((wholeSec % 3600) / 60);
  const hourUnit = isVi ? "g" : "h";
  const minUnit = isVi ? "p" : "m";
  return `${hours}${hourUnit} ${String(mins).padStart(2, "0")}${minUnit}`;
}

export function formatElapsedSecHuman(sec: number, isVi = true): string {
  return formatDurationHuman(Math.max(0, sec) * 1000, { isVi, live: true });
}
