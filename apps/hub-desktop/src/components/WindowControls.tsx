import { useEffect, useState } from "react";
import type { Lang } from "../lib/i18n";

interface WindowControlsProps {
  lang: Lang;
}

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function WindowControls({ lang }: WindowControlsProps) {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    let unlisten: (() => void) | undefined;

    void import("@tauri-apps/api/window")
      .then(async ({ getCurrentWindow }) => {
        const win = getCurrentWindow();
        try {
          const initial = await win.isMaximized();
          if (active) setMaximized(initial);
        } catch {
          // Bỏ qua nếu cửa sổ chưa sẵn sàng.
        }
        try {
          const stop = await win.onResized(async () => {
            try {
              const next = await win.isMaximized();
              if (active) setMaximized(next);
            } catch {
              // Bỏ qua lỗi đọc trạng thái resize.
            }
          });
          if (active) unlisten = stop;
          else stop();
        } catch {
          // Bỏ qua nếu môi trường không hỗ trợ onResized.
        }
      })
      .catch(() => undefined);

    return () => {
      active = false;
      if (unlisten) unlisten();
    };
  }, []);

  const handleMinimize = () => {
    if (!isTauriRuntime()) return;
    void import("@tauri-apps/api/window")
      .then(({ getCurrentWindow }) => getCurrentWindow().minimize())
      .catch(() => undefined);
  };

  const handleToggleMaximize = () => {
    if (!isTauriRuntime()) return;
    void import("@tauri-apps/api/window")
      .then(async ({ getCurrentWindow }) => {
        const win = getCurrentWindow();
        await win.toggleMaximize();
        setMaximized(await win.isMaximized());
      })
      .catch(() => undefined);
  };

  const handleClose = () => {
    if (!isTauriRuntime()) return;
    void import("@tauri-apps/api/window")
      .then(({ getCurrentWindow }) => getCurrentWindow().close())
      .catch(() => undefined);
  };

  const labelMinimize = lang === "vi" ? "Thu nhỏ" : "Minimize";
  const labelMaximize = maximized
    ? lang === "vi"
      ? "Khôi phục"
      : "Restore"
    : lang === "vi"
      ? "Phóng to"
      : "Maximize";
  const labelClose = lang === "vi" ? "Đóng" : "Close";

  return (
    <div className="window-controls" role="group" aria-label={lang === "vi" ? "Điều khiển cửa sổ" : "Window controls"}>
      <button
        type="button"
        className="win-ctrl-btn"
        title={labelMinimize}
        aria-label={labelMinimize}
        onClick={handleMinimize}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
          <path d="M0 5H10" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
      <button
        type="button"
        className="win-ctrl-btn"
        title={labelMaximize}
        aria-label={labelMaximize}
        onClick={handleToggleMaximize}
      >
        {maximized ? (
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
            <path d="M2.5 2.5V0.5H9.5V7.5H7.5" stroke="currentColor" strokeWidth="1" />
            <rect x="0.5" y="2.5" width="7" height="7" stroke="currentColor" strokeWidth="1" />
          </svg>
        ) : (
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
            <rect x="0.5" y="0.5" width="9" height="9" stroke="currentColor" strokeWidth="1" />
          </svg>
        )}
      </button>
      <button
        type="button"
        className="win-ctrl-btn win-ctrl-close"
        title={labelClose}
        aria-label={labelClose}
        onClick={handleClose}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
          <path d="M0.5 0.5L9.5 9.5M9.5 0.5L0.5 9.5" stroke="currentColor" strokeWidth="1.1" />
        </svg>
      </button>
    </div>
  );
}
