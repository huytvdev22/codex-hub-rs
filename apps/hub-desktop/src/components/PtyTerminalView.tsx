import { useCallback, useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import "@xterm/xterm/css/xterm.css";
import { RotateCcw, Sparkles, Terminal as TerminalIcon, Trash2 } from "lucide-react";
import { buildProjectTerminalWsUrl, openExternalUrl } from "../lib/api";
import { useI18n } from "../lib/i18n";

type PtyStatus = "connecting" | "connected" | "exited" | "error";

function readTerminalTheme() {
  const isDark = document.documentElement.getAttribute("data-theme") === "dark";
  if (isDark) {
    return {
      background: "#12151a",
      foreground: "#e4e7ec",
      cursor: "#34d399",
      cursorAccent: "#12151a",
      selectionBackground: "rgba(52, 211, 153, 0.28)",
      black: "#1f242d",
      red: "#f87171",
      green: "#4ade80",
      yellow: "#facc15",
      blue: "#60a5fa",
      magenta: "#c084fc",
      cyan: "#22d3ee",
      white: "#e4e7ec",
      brightBlack: "#64748b",
      brightRed: "#fca5a5",
      brightGreen: "#86efac",
      brightYellow: "#fde047",
      brightBlue: "#93c5fd",
      brightMagenta: "#d8b4fe",
      brightCyan: "#67e8f9",
      brightWhite: "#f8fafc",
    };
  }
  return {
    background: "#f7f8fa",
    foreground: "#1e2430",
    cursor: "#059669",
    cursorAccent: "#f7f8fa",
    selectionBackground: "rgba(5, 150, 105, 0.18)",
    black: "#1e2430",
    red: "#dc2626",
    green: "#059669",
    yellow: "#b45309",
    blue: "#2563eb",
    magenta: "#7c3aed",
    cyan: "#0891b2",
    white: "#e5e7eb",
    brightBlack: "#6b7280",
    brightRed: "#ef4444",
    brightGreen: "#10b981",
    brightYellow: "#d97706",
    brightBlue: "#3b82f6",
    brightMagenta: "#8b5cf6",
    brightCyan: "#06b6d4",
    brightWhite: "#f9fafb",
  };
}

export function PtyTerminalView({
  projectId,
  projectName,
  rootPath,
  active,
  onAskAi,
}: {
  projectId: string;
  projectName?: string;
  rootPath?: string;
  active: boolean;
  onAskAi: (promptText: string) => void;
}) {
  const { t, lang } = useI18n();
  const isVi = lang === "vi";

  const hostRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const activeRef = useRef(active);
  activeRef.current = active;

  const [status, setStatus] = useState<PtyStatus>("connecting");
  const [shellLabel, setShellLabel] = useState<string>("");
  const [exitCode, setExitCode] = useState<number | null>(null);
  const [hasSelection, setHasSelection] = useState(false);
  const [sessionSeq, setSessionSeq] = useState(0);

  const sendResize = useCallback(() => {
    const term = termRef.current;
    const fit = fitRef.current;
    const el = hostRef.current;
    if (!term || !fit || !el || !activeRef.current) return;
    if (el.clientWidth < 40 || el.clientHeight < 40) return;
    try {
      fit.fit();
      const ws = wsRef.current;
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ type: "resize", cols: term.cols, rows: term.rows }));
      }
    } catch {
      // Bỏ qua nếu container đang ẩn hoặc chưa mount xong.
    }
  }, []);

  // Khởi tạo xterm + WebSocket PTY theo projectId & sessionSeq.
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    const term = new Terminal({
      cursorBlink: true,
      cursorStyle: "bar",
      fontFamily:
        'var(--font-mono, "JetBrains Mono", "SF Mono", "Cascadia Code", Menlo, Consolas, monospace)',
      fontSize: 12.5,
      lineHeight: 1.32,
      scrollback: 5000,
      convertEol: false,
      theme: readTerminalTheme(),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.loadAddon(
      new WebLinksAddon((_ev, uri) => {
        void openExternalUrl(uri);
      }),
    );
    term.open(host);

    termRef.current = term;
    fitRef.current = fit;
    setStatus("connecting");
    setExitCode(null);
    setHasSelection(false);

    let disposed = false;
    let resizeTimer: number | null = null;

    // Đồng bộ phím tắt copy/clear tự nhiên như IntelliJ/iTerm.
    term.attachCustomKeyEventHandler((ev) => {
      if (ev.type !== "keydown") return true;
      const isMac = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent);
      const key = ev.key.toLowerCase();
      if (term.hasSelection() && ((isMac && ev.metaKey && key === "c") || (!isMac && ev.ctrlKey && ev.shiftKey && key === "c"))) {
        const selected = term.getSelection();
        if (selected) {
          void navigator.clipboard.writeText(selected).catch(() => undefined);
        }
        return false;
      }
      if (isMac && ev.metaKey && key === "k") {
        term.clear();
        return false;
      }
      return true;
    });

    const selDispose = term.onSelectionChange(() => {
      setHasSelection(term.hasSelection());
    });

    const dataDispose = term.onData((data) => {
      const ws = wsRef.current;
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(data);
      }
    });

    // Fit ban đầu nếu đang hiển thị.
    const initialFit = () => {
      if (host.clientWidth >= 40 && host.clientHeight >= 40) {
        try {
          fit.fit();
        } catch {
          // Bỏ qua.
        }
      }
    };
    initialFit();

    const ro = new ResizeObserver(() => {
      if (resizeTimer !== null) window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(() => {
        resizeTimer = null;
        sendResize();
      }, 30);
    });
    ro.observe(host);

    const themeObs = new MutationObserver(() => {
      term.options.theme = readTerminalTheme();
    });
    themeObs.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });

    // Mở WebSocket gắn trực tiếp với PTY shell gốc.
    buildProjectTerminalWsUrl(projectId, {
      cols: term.cols || 100,
      rows: term.rows || 28,
    })
      .then((url) => {
        if (disposed) return;
        const ws = new WebSocket(url);
        ws.binaryType = "arraybuffer";
        wsRef.current = ws;

        ws.onopen = () => {
          if (disposed) return;
          setStatus("connected");
          sendResize();
          if (activeRef.current) term.focus();
        };

        ws.onmessage = (ev) => {
          if (disposed) return;
          if (ev.data instanceof ArrayBuffer) {
            term.write(new Uint8Array(ev.data));
            return;
          }
          if (typeof ev.data === "string") {
            if (ev.data.startsWith("{")) {
              try {
                const msg = JSON.parse(ev.data) as {
                  type?: string;
                  shell?: string;
                  code?: number | null;
                  message?: string;
                };
                if (msg.type === "meta") {
                  if (msg.shell) setShellLabel(msg.shell);
                  return;
                }
                if (msg.type === "exit") {
                  setStatus("exited");
                  setExitCode(msg.code ?? 0);
                  term.writeln(
                    `\r\n\x1b[90m[${isVi ? "Phiên shell đã thoát" : "Shell exited"} · code ${msg.code ?? 0}]\x1b[0m`,
                  );
                  return;
                }
                if (msg.type === "error") {
                  setStatus("error");
                  term.writeln(`\r\n\x1b[31m[${msg.message ?? "PTY error"}]\x1b[0m`);
                  return;
                }
              } catch {
                // Không phải JSON meta -> ghi raw.
              }
            }
            term.write(ev.data);
          }
        };

        ws.onerror = () => {
          if (disposed) return;
          setStatus("error");
        };

        ws.onclose = () => {
          if (disposed) return;
          setStatus((prev) => (prev === "exited" || prev === "error" ? prev : "exited"));
        };
      })
      .catch((err) => {
        if (disposed) return;
        setStatus("error");
        term.writeln(`\r\n\x1b[31m[${(err as Error).message}]\x1b[0m`);
      });

    return () => {
      disposed = true;
      if (resizeTimer !== null) window.clearTimeout(resizeTimer);
      ro.disconnect();
      themeObs.disconnect();
      selDispose.dispose();
      dataDispose.dispose();
      const ws = wsRef.current;
      wsRef.current = null;
      if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) {
        ws.close();
      }
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
  }, [projectId, sessionSeq, sendResize, isVi]);

  // Fit & focus lại mỗi khi chuyển sang tab Terminal.
  useEffect(() => {
    if (!active) return;
    const id = window.setTimeout(() => {
      sendResize();
      termRef.current?.focus();
    }, 25);
    return () => window.clearTimeout(id);
  }, [active, sendResize]);

  const handleAskAi = () => {
    const term = termRef.current;
    if (!term) return;
    let text = term.getSelection().trim();
    if (!text) {
      const buf = term.buffer.active;
      const start = Math.max(0, buf.length - 40);
      const lines: string[] = [];
      for (let i = start; i < buf.length; i += 1) {
        const line = buf.getLine(i)?.translateToString(true) ?? "";
        if (line.trim() || lines.length > 0) lines.push(line);
      }
      text = lines.join("\n").trim();
    }
    if (!text) return;
    const clipped = text.length > 4000 ? `${text.slice(0, 4000)}\n... [truncated]` : text;
    const scopeLabel = projectName ? `project \`${projectName}\`` : "`~`";
    const prompt = isVi
      ? `Mình vừa chọn đoạn output sau trong terminal (${scopeLabel}), giải thích hoặc giúp mình xử lý nhé:\n\`\`\`text\n${clipped}\n\`\`\``
      : `I selected this output from the terminal (${scopeLabel}). Please explain or help handle it:\n\`\`\`text\n${clipped}\n\`\`\``;
    onAskAi(prompt);
  };

  const statusText =
    status === "connected"
      ? t("ws.termConnected")
      : status === "connecting"
        ? t("ws.termConnecting")
        : status === "exited"
          ? t("ws.termExited").replace("{code}", String(exitCode ?? 0))
          : "Error";

  return (
    <div className="ws-terminal-view">
      <div className="ws-term-toolbar">
        <div className="ws-term-cwd mono" title={rootPath ?? "~"}>
          <TerminalIcon size={12} />
          <span className={`ws-pty-status-dot ${status}`} title={statusText} />
          <span>{projectName ?? "~"}</span>
          {shellLabel && <span className="ws-pty-shell-pill">{shellLabel}</span>}
        </div>
        <div className="ws-term-actions">
          <button
            type="button"
            className="btn ws-mini-btn"
            onClick={handleAskAi}
          >
            <Sparkles size={11} />
            <span>{hasSelection ? t("ws.askAiSelection") : t("ws.askAiError")}</span>
          </button>
          <button
            type="button"
            className="chat-icon-btn"
            title={t("ws.termClear")}
            aria-label={t("ws.termClear")}
            onClick={() => termRef.current?.clear()}
          >
            <Trash2 size={12} />
          </button>
          <button
            type="button"
            className="chat-icon-btn"
            title={t("ws.termRestart")}
            aria-label={t("ws.termRestart")}
            onClick={() => setSessionSeq((n) => n + 1)}
          >
            <RotateCcw size={12} />
          </button>
        </div>
      </div>

      <div
        ref={hostRef}
        className="ws-pty-stage"
        onClick={() => termRef.current?.focus()}
      />
    </div>
  );
}
