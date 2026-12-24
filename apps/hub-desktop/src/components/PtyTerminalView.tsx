import { useCallback, useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import "@xterm/xterm/css/xterm.css";
import { RotateCcw, Sparkles, Trash2 } from "lucide-react";
import { buildProjectTerminalWsUrl, openExternalUrl } from "../lib/api";
import { useI18n } from "../lib/i18n";

type PtyStatus = "connecting" | "connected" | "exited" | "error";

function readTerminalTheme() {
  const isDark = document.documentElement.getAttribute("data-theme") === "dark";
  const style = getComputedStyle(document.documentElement);
  const bg = style.getPropertyValue("--bg-app").trim() || (isDark ? "#141414" : "#ffffff");
  const fg = style.getPropertyValue("--text-primary").trim() || (isDark ? "#ededed" : "#171717");
  const muted = style.getPropertyValue("--text-tertiary").trim() || "#71717a";
  const border = style.getPropertyValue("--border").trim() || (isDark ? "#2e2e2e" : "#e5e5e7");
  if (isDark) {
    return {
      background: bg,
      foreground: fg,
      cursor: fg,
      cursorAccent: bg,
      selectionBackground: "rgba(255, 255, 255, 0.2)",
      black: border,
      red: "#f87171",
      green: "#4ade80",
      yellow: "#facc15",
      blue: "#60a5fa",
      magenta: "#c084fc",
      cyan: "#22d3ee",
      white: fg,
      brightBlack: muted,
      brightRed: "#fca5a5",
      brightGreen: "#86efac",
      brightYellow: "#fde047",
      brightBlue: "#93c5fd",
      brightMagenta: "#d8b4fe",
      brightCyan: "#67e8f9",
      brightWhite: "#fafafa",
    };
  }
  return {
    background: bg,
    foreground: fg,
    cursor: fg,
    cursorAccent: bg,
    selectionBackground: "rgba(24, 24, 27, 0.14)",
    black: fg,
    red: "#c2410c",
    green: "#15803d",
    yellow: "#b45309",
    blue: "#1d4ed8",
    magenta: "#7e22ce",
    cyan: "#0e7490",
    white: border,
    brightBlack: muted,
    brightRed: "#dc2626",
    brightGreen: "#16a34a",
    brightYellow: "#d97706",
    brightBlue: "#2563eb",
    brightMagenta: "#9333ea",
    brightCyan: "#0891b2",
    brightWhite: "#fafafa",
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
      macOptionIsMeta: false,
      allowProposedApi: true,
      fontFamily:
        'Menlo, Monaco, "SFMono-Regular", Consolas, "Liberation Mono", "Courier New", monospace',
      fontSize: 12,
      lineHeight: 1.24,
      letterSpacing: 0,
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

    // Tắt tự sửa từ / viết hoa trên helper textarea để không phá bộ gõ Telex/VNI/OpenKey/UniKey.
    const helperTextarea = host.querySelector<HTMLTextAreaElement>("textarea.xterm-helper-textarea");
    if (helperTextarea) {
      helperTextarea.setAttribute("autocorrect", "off");
      helperTextarea.setAttribute("autocapitalize", "off");
      helperTextarea.setAttribute("autocomplete", "off");
      helperTextarea.setAttribute("spellcheck", "false");
    }

    termRef.current = term;
    fitRef.current = fit;
    setStatus("connecting");
    setExitCode(null);
    setHasSelection(false);

    let disposed = false;
    let resizeTimer: number | null = null;

    // Đồng bộ phím tắt copy/clear tự nhiên; tuyệt đối không chặn khi đang ghép dấu IME tiếng Việt.
    term.attachCustomKeyEventHandler((ev) => {
      if (ev.type !== "keydown") return true;
      if (ev.isComposing || ev.keyCode === 229 || ev.key === "Process" || ev.key === "Dead") {
        return true;
      }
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

    const sendToPty = (raw: string) => {
      const ws = wsRef.current;
      if (!ws || ws.readyState !== WebSocket.OPEN || !raw) return;
      // Chuẩn hóa NFC tránh macOS NFD tách dấu khiến zsh/bash hiển thị lệch dấu tiếng Việt.
      const normalized = typeof raw.normalize === "function" ? raw.normalize("NFC") : raw;
      ws.send(normalized);
    };

    const dataDispose = term.onData((data) => {
      sendToPty(data);
    });

    // Cầu nối IME tiếng Việt (VI Telex/VNI trên WKWebView) ở capture-phase chạy trước CompositionHelper bị lỗi của xterm.js.
    const compositionView = host.querySelector(".composition-view") as HTMLElement | null;
    let imeActive = false;
    let imeText = "";
    let lastKey229At = 0;
    let lastCompEndAt = 0;
    let lastSentViaBridge = "";
    let lastSentAt = 0;
    let pendingEnterFromIme = false;

    const renderImePreview = (text: string) => {
      if (!compositionView) return;
      if (!imeActive || !text) {
        compositionView.textContent = "";
        compositionView.classList.remove("active");
        return;
      }
      const screenEl = host.querySelector(".xterm-screen") as HTMLElement | null;
      const cols = Math.max(term.cols || 80, 1);
      const rows = Math.max(term.rows || 24, 1);
      const cellW = screenEl ? screenEl.clientWidth / cols : 7.2;
      const cellH = screenEl ? screenEl.clientHeight / rows : 15;
      const cx = Math.min(Math.max(term.buffer.active.cursorX, 0), cols - 1);
      const cy = Math.min(Math.max(term.buffer.active.cursorY, 0), rows - 1);
      compositionView.textContent = text;
      compositionView.style.left = `${cx * cellW}px`;
      compositionView.style.top = `${cy * cellH}px`;
      compositionView.style.height = `${cellH}px`;
      compositionView.style.lineHeight = `${cellH}px`;
      compositionView.style.fontFamily =
        'Menlo, Monaco, "SFMono-Regular", Consolas, "Liberation Mono", "Courier New", monospace';
      compositionView.style.fontSize = "12px";
      compositionView.classList.add("active");
    };

    const keySeqForCode = (code: string, key: string): string | null => {
      if (code === "Enter" || code === "NumpadEnter" || key === "Enter") return "\r";
      if (code === "Backspace" || key === "Backspace") return "\x7f";
      if (code === "Tab" || key === "Tab") return "\t";
      if (code === "Escape" || key === "Escape") return "\x1b";
      if (code === "ArrowUp" || key === "ArrowUp") return "\x1b[A";
      if (code === "ArrowDown" || key === "ArrowDown") return "\x1b[B";
      if (code === "ArrowRight" || key === "ArrowRight") return "\x1b[C";
      if (code === "ArrowLeft" || key === "ArrowLeft") return "\x1b[D";
      return null;
    };

    const onCaptureKeydown = (ev: KeyboardEvent) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      const isMac =
        typeof navigator !== "undefined" &&
        /Mac/i.test(navigator.platform || navigator.userAgent);
      const lowKey = ev.key.toLowerCase();
      if (
        !imeActive &&
        ((term.hasSelection() &&
          ((isMac && ev.metaKey && lowKey === "c") ||
            (!isMac && ev.ctrlKey && ev.shiftKey && lowKey === "c"))) ||
          (isMac && ev.metaKey && lowKey === "k"))
      ) {
        return;
      }
      if (ev.isComposing || ev.keyCode === 229 || ev.key === "Process") {
        lastKey229At = performance.now();
        if (imeActive) {
          if (ev.code === "Enter" || ev.code === "NumpadEnter") {
            pendingEnterFromIme = true;
          }
          ev.stopPropagation();
          return;
        }
        const seq = keySeqForCode(ev.code, ev.key);
        if (seq) {
          sendToPty(seq);
          ev.preventDefault();
          ev.stopPropagation();
          return;
        }
        if (!ev.ctrlKey && !ev.metaKey && !ev.altKey) {
          ev.stopPropagation();
        }
      }
    };

    const onCaptureCompositionStart = (ev: Event) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      imeActive = true;
      imeText = "";
      pendingEnterFromIme = false;
      renderImePreview("");
      ev.stopPropagation();
    };

    const onCaptureCompositionUpdate = (ev: Event) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      const ce = ev as CompositionEvent;
      imeActive = true;
      imeText = ce.data ?? "";
      renderImePreview(imeText);
      ev.stopPropagation();
    };

    const onCaptureCompositionEnd = (ev: Event) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      const ce = ev as CompositionEvent;
      const committed = ce.data || imeText || helperTextarea.value || "";
      imeActive = false;
      imeText = "";
      renderImePreview("");
      lastCompEndAt = performance.now();
      helperTextarea.value = "";
      ev.stopPropagation();
      if (committed) {
        lastSentViaBridge = committed;
        lastSentAt = performance.now();
        sendToPty(committed);
      }
      if (pendingEnterFromIme) {
        pendingEnterFromIme = false;
        if (!committed.endsWith("\r") && !committed.endsWith("\n")) {
          sendToPty("\r");
        }
      }
    };

    const onCaptureInput = (ev: Event) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      const ie = ev as InputEvent;
      if (imeActive || ie.inputType === "insertCompositionText") {
        ev.stopPropagation();
        return;
      }
      if (ie.inputType === "insertFromComposition") {
        helperTextarea.value = "";
        ev.stopPropagation();
        return;
      }
      const now = performance.now();
      if (ie.inputType === "insertText" && ie.data) {
        if (now - lastKey229At < 120 || now - lastCompEndAt < 60) {
          if (ie.data === lastSentViaBridge && now - lastSentAt < 40) {
            helperTextarea.value = "";
            ev.stopPropagation();
            return;
          }
          lastSentViaBridge = ie.data;
          lastSentAt = now;
          sendToPty(ie.data);
          helperTextarea.value = "";
          ev.stopPropagation();
        }
        return;
      }
      if (ie.inputType === "insertLineBreak" && now - lastKey229At < 120) {
        sendToPty("\r");
        helperTextarea.value = "";
        ev.stopPropagation();
      }
    };

    host.addEventListener("keydown", onCaptureKeydown, { capture: true });
    host.addEventListener("compositionstart", onCaptureCompositionStart, { capture: true });
    host.addEventListener("compositionupdate", onCaptureCompositionUpdate, { capture: true });
    host.addEventListener("compositionend", onCaptureCompositionEnd, { capture: true });
    host.addEventListener("input", onCaptureInput, { capture: true });

    // Tính lại metrics sau khi font sẵn sàng trên WebKit.
    document.fonts?.ready.then(() => {
      if (!disposed) sendResize();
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
    themeObs.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "data-surface", "data-accent"],
    });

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
      host.removeEventListener("keydown", onCaptureKeydown, { capture: true });
      host.removeEventListener("compositionstart", onCaptureCompositionStart, { capture: true });
      host.removeEventListener("compositionupdate", onCaptureCompositionUpdate, { capture: true });
      host.removeEventListener("compositionend", onCaptureCompositionEnd, { capture: true });
      host.removeEventListener("input", onCaptureInput, { capture: true });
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
    <div
      className="ws-terminal-view ws-terminal-clean"
      title={rootPath ? `${projectName ?? "~"} · ${rootPath}${shellLabel ? ` · ${shellLabel}` : ""}` : undefined}
    >
      <div
        ref={hostRef}
        className="ws-pty-stage"
        onClick={() => termRef.current?.focus()}
      />

      <div className="ws-term-footer">
        <div className="ws-term-footer-left">
          <span className={`ws-pty-status-dot ${status}`} />
          <span className="ws-term-float-status" title={statusText}>
            {shellLabel || statusText}
          </span>
        </div>
        <div className="ws-term-footer-actions">
          <button
            type="button"
            className="btn ws-mini-btn ws-term-float-btn"
            onClick={handleAskAi}
          >
            <Sparkles size={11} />
            <span>{hasSelection ? t("ws.askAiSelection") : t("ws.askAiError")}</span>
          </button>
          <button
            type="button"
            className="chat-icon-btn ws-term-float-icon"
            title={t("ws.termClear")}
            aria-label={t("ws.termClear")}
            onClick={() => termRef.current?.clear()}
          >
            <Trash2 size={12} />
          </button>
          <button
            type="button"
            className="chat-icon-btn ws-term-float-icon"
            title={t("ws.termRestart")}
            aria-label={t("ws.termRestart")}
            onClick={() => setSessionSeq((n) => n + 1)}
          >
            <RotateCcw size={12} />
          </button>
        </div>
      </div>
    </div>
  );
}
