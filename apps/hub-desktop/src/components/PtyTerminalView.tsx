import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import "@xterm/xterm/css/xterm.css";
import { ClipboardPaste, Copy, RotateCcw, Sparkles, Trash2 } from "lucide-react";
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
  const [ctxMenu, setCtxMenu] = useState<{
    x: number;
    y: number;
    hasSelection: boolean;
  } | null>(null);
  const ctxMenuRef = useRef<HTMLDivElement | null>(null);
  const [ctxPos, setCtxPos] = useState<{ left: number; top: number }>({ left: 0, top: 0 });

  useLayoutEffect(() => {
    if (!ctxMenu) return;
    const el = ctxMenuRef.current;
    if (!el) {
      setCtxPos({ left: ctxMenu.x, top: ctxMenu.y });
      return;
    }
    const rect = el.getBoundingClientRect();
    const pad = 8;
    setCtxPos({
      left: Math.max(pad, Math.min(ctxMenu.x, window.innerWidth - rect.width - pad)),
      top: Math.max(pad, Math.min(ctxMenu.y, window.innerHeight - rect.height - pad)),
    });
  }, [ctxMenu]);

  useEffect(() => {
    if (!ctxMenu) return;
    const close = () => setCtxMenu(null);
    const onPointerDown = (e: MouseEvent) => {
      if (ctxMenuRef.current && !ctxMenuRef.current.contains(e.target as Node)) {
        close();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        close();
      }
    };
    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", close, true);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", close);
      window.removeEventListener("scroll", close, true);
    };
  }, [ctxMenu]);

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
      // Cuộn xuống đáy khi người dùng gõ lúc đang xem ngược scrollback.
      if (term.buffer.active.baseY !== term.buffer.active.viewportY) {
        term.scrollToBottom();
      }
      // Chuẩn hóa NFC tránh macOS NFD tách dấu khiến zsh/bash hiển thị lệch dấu tiếng Việt.
      const normalized = typeof raw.normalize === "function" ? raw.normalize("NFC") : raw;
      ws.send(normalized);
    };

    const dataDispose = term.onData((data) => {
      sendToPty(data);
    });

    // Cầu nối IME tiếng Việt (Apple Telex/VNI, OpenKey/EVKey trên WKWebView) ở capture-phase:
    // chặn xterm._keyDown/CompositionHelper gọi preventDefault() đối với phím ký tự in được
    // để AppKit interpretKeyEvents: tự xử lý bộ gõ trên helperTextarea.
    const compositionView = host.querySelector(".composition-view") as HTMLElement | null;
    let imeActive = false;
    let imeText = "";
    let lastCompEndAt = 0;
    let lastCommittedText = "";
    let lastBackspaceKeydownAt = 0;
    let pendingControlAfterIme: string | null = null;
    let pendingControlTimer: number | null = null;

    const clearPendingControl = () => {
      pendingControlAfterIme = null;
      if (pendingControlTimer !== null) {
        window.clearTimeout(pendingControlTimer);
        pendingControlTimer = null;
      }
    };

    const getCursorCellCoords = () => {
      const screenEl = host.querySelector(".xterm-screen") as HTMLElement | null;
      const cols = Math.max(term.cols || 80, 1);
      const rows = Math.max(term.rows || 24, 1);
      const cellW = screenEl ? screenEl.clientWidth / cols : 7.2;
      const cellH = screenEl ? screenEl.clientHeight / rows : 15;
      const cx = Math.min(Math.max(term.buffer.active.cursorX, 0), cols - 1);
      const cy = Math.min(Math.max(term.buffer.active.cursorY, 0), rows - 1);
      return { x: cx * cellW, y: cy * cellH, cellH };
    };

    const syncHelperTextareaPos = () => {
      if (!helperTextarea) return;
      const { x, y, cellH } = getCursorCellCoords();
      helperTextarea.style.left = `${x}px`;
      helperTextarea.style.top = `${y}px`;
      helperTextarea.style.height = `${Math.max(cellH, 14)}px`;
    };

    const renderImePreview = (text: string) => {
      if (!compositionView) return;
      if (!imeActive || !text) {
        compositionView.textContent = "";
        compositionView.classList.remove("active");
        return;
      }
      const { x, y, cellH } = getCursorCellCoords();
      compositionView.textContent = text;
      compositionView.style.left = `${x}px`;
      compositionView.style.top = `${y}px`;
      compositionView.style.height = `${cellH}px`;
      compositionView.style.lineHeight = `${cellH}px`;
      compositionView.style.fontFamily =
        'Menlo, Monaco, "SFMono-Regular", Consolas, "Liberation Mono", "Courier New", monospace';
      compositionView.style.fontSize = "12px";
      compositionView.classList.add("active");
    };

    // Không xóa đồng bộ helperTextarea.value ngay trong compositionend để tránh gãy NSTextInputClient trên WKWebView.
    const scheduleClearTextarea = () => {
      if (!helperTextarea) return;
      queueMicrotask(() => {
        if (!imeActive && helperTextarea && helperTextarea.value.length > 0) {
          helperTextarea.value = "";
        }
      });
    };

    const isControlOrNavKey = (ev: KeyboardEvent): boolean => {
      const code = ev.code;
      const key = ev.key;
      if (
        code === "Enter" ||
        code === "NumpadEnter" ||
        code === "Backspace" ||
        code === "Delete" ||
        code === "Tab" ||
        code === "Escape" ||
        code === "ArrowUp" ||
        code === "ArrowDown" ||
        code === "ArrowLeft" ||
        code === "ArrowRight" ||
        code === "Home" ||
        code === "End" ||
        code === "PageUp" ||
        code === "PageDown" ||
        code === "Insert" ||
        /^F([1-9]|1[0-2])$/.test(code) ||
        key === "Enter" ||
        key === "Backspace" ||
        key === "Delete" ||
        key === "Tab" ||
        key === "Escape" ||
        key === "ArrowUp" ||
        key === "ArrowDown" ||
        key === "ArrowLeft" ||
        key === "ArrowRight" ||
        key === "Home" ||
        key === "End" ||
        key === "PageUp" ||
        key === "PageDown" ||
        key === "Insert" ||
        key === "Shift" ||
        key === "Control" ||
        key === "Alt" ||
        key === "Meta" ||
        key === "CapsLock" ||
        key === "NumLock" ||
        key === "ScrollLock"
      ) {
        return true;
      }
      return false;
    };

    const keySeqForCode = (code: string, key: string): string | null => {
      if (code === "Enter" || code === "NumpadEnter" || key === "Enter") return "\r";
      if (code === "Backspace" || key === "Backspace") return "\x7f";
      if (code === "Delete" || key === "Delete") return "\x1b[3~";
      if (code === "Tab" || key === "Tab") return "\t";
      if (code === "Escape" || key === "Escape") return "\x1b";
      if (code === "ArrowUp" || key === "ArrowUp") return "\x1b[A";
      if (code === "ArrowDown" || key === "ArrowDown") return "\x1b[B";
      if (code === "ArrowRight" || key === "ArrowRight") return "\x1b[C";
      if (code === "ArrowLeft" || key === "ArrowLeft") return "\x1b[D";
      if (code === "Home" || key === "Home") return "\x1b[H";
      if (code === "End" || key === "End") return "\x1b[F";
      if (code === "PageUp" || key === "PageUp") return "\x1b[5~";
      if (code === "PageDown" || key === "PageDown") return "\x1b[6~";
      return null;
    };

    const ctrlSeqForCode = (code: string): string | null => {
      if (code.startsWith("Key") && code.length === 4) {
        const ch = code.charCodeAt(3);
        if (ch >= 65 && ch <= 90) {
          return String.fromCharCode(ch - 64);
        }
      }
      if (code === "BracketLeft") return "\x1b";
      if (code === "Backslash") return "\x1c";
      if (code === "BracketRight") return "\x1d";
      if (code === "Space") return "\x00";
      return null;
    };

    const onCaptureKeydown = (ev: KeyboardEvent) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      const isMac =
        typeof navigator !== "undefined" &&
        /Mac/i.test(navigator.platform || navigator.userAgent);
      const lowKey = ev.key.toLowerCase();

      // Phím tắt copy/clear khi không đang ghép dấu IME.
      if (
        !imeActive &&
        ((term.hasSelection() &&
          ((isMac && ev.metaKey && lowKey === "c") ||
            (!isMac && ev.ctrlKey && ev.shiftKey && lowKey === "c"))) ||
          (isMac && ev.metaKey && lowKey === "k"))
      ) {
        return;
      }

      // Tổ hợp Ctrl+<phím> (Ctrl+C, Ctrl+D, Ctrl+R...) khi IME trả keyCode 229.
      if (ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        if (ev.keyCode === 229 || ev.key === "Process") {
          const ctrlSeq = ctrlSeqForCode(ev.code);
          if (ctrlSeq) {
            imeActive = false;
            imeText = "";
            clearPendingControl();
            renderImePreview("");
            sendToPty(ctrlSeq);
            ev.preventDefault();
            ev.stopPropagation();
            return;
          }
        }
        return;
      }

      // Để OS / xterm xử lý mọi phím Cmd+... (Cmd+V, Cmd+A, Cmd+C, Cmd+K...).
      if (ev.metaKey) {
        return;
      }

      // Đang ghép dấu IME: ghi nhớ Enter/Tab để chốt xong gửi ngay, không gọi preventDefault().
      if (imeActive) {
        if (ev.code === "Enter" || ev.code === "NumpadEnter" || ev.key === "Enter") {
          pendingControlAfterIme = "\r";
        } else if (ev.code === "Tab" || ev.key === "Tab") {
          pendingControlAfterIme = "\t";
        }
        ev.stopPropagation();
        return;
      }

      // Phím điều khiển / điều hướng khi không ghép dấu.
      if (isControlOrNavKey(ev)) {
        const isBackspace = ev.code === "Backspace" || ev.key === "Backspace";
        if (ev.keyCode === 229 || ev.key === "Process") {
          const seq = keySeqForCode(ev.code, ev.key);
          if (seq) {
            if (isBackspace) lastBackspaceKeydownAt = performance.now();
            sendToPty(seq);
            ev.preventDefault();
            ev.stopPropagation();
          }
          return;
        }
        if (isBackspace) lastBackspaceKeydownAt = performance.now();
        return;
      }

      // Phím ký tự in được (kể cả Dead / keyCode 229 của Apple Telex/VNI, OpenKey/EVKey, hoặc ASCII):
      // stopPropagation() để xterm._keyDown không preventDefault(), KHÔNG gọi ev.preventDefault()
      // để AppKit interpretKeyEvents: tự đẩy vào helperTextarea -> composition* / input.
      if (!ev.altKey || ev.key === "Dead") {
        syncHelperTextareaPos();
        ev.stopPropagation();
      }
    };

    const onCaptureKeypress = (ev: Event) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      // Chặn xterm._keyPress để không gửi trùng ký tự với luồng input/composition.
      ev.stopPropagation();
    };

    const onCaptureCompositionStart = (ev: Event) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      imeActive = true;
      imeText = "";
      clearPendingControl();
      syncHelperTextareaPos();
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
      // Chỉ tin ce.data để không gửi ngược ký tự vừa bị người dùng bấm Backspace xóa.
      const committed = typeof ce.data === "string" ? ce.data : "";
      imeActive = false;
      imeText = "";
      renderImePreview("");
      lastCompEndAt = performance.now();
      ev.stopPropagation();
      if (committed) {
        lastCommittedText = committed;
        sendToPty(committed);
      }
      if (pendingControlAfterIme) {
        const ctrlSeq = pendingControlAfterIme;
        if (committed.endsWith("\r") || committed.endsWith("\n")) {
          clearPendingControl();
        } else {
          if (pendingControlTimer !== null) window.clearTimeout(pendingControlTimer);
          pendingControlTimer = window.setTimeout(() => {
            pendingControlTimer = null;
            if (pendingControlAfterIme === ctrlSeq) {
              pendingControlAfterIme = null;
              sendToPty(ctrlSeq);
            }
          }, 16);
        }
      }
      scheduleClearTextarea();
    };

    const onCaptureInput = (ev: Event) => {
      if (!helperTextarea || ev.target !== helperTextarea) return;
      const ie = ev as InputEvent;
      if (ie.inputType === "insertFromPaste" || ie.inputType === "insertFromDrop") {
        return;
      }
      if (imeActive || ie.isComposing || ie.inputType === "insertCompositionText") {
        ev.stopPropagation();
        return;
      }
      if (ie.inputType === "insertFromComposition") {
        ev.stopPropagation();
        scheduleClearTextarea();
        return;
      }
      const now = performance.now();
      if (ie.inputType === "insertText" && ie.data) {
        if (ie.data === lastCommittedText && now - lastCompEndAt < 40) {
          lastCommittedText = "";
          ev.stopPropagation();
          scheduleClearTextarea();
          return;
        }
        lastCommittedText = "";
        sendToPty(ie.data);
        ev.stopPropagation();
        scheduleClearTextarea();
        return;
      }
      if (ie.inputType === "insertLineBreak") {
        clearPendingControl();
        sendToPty("\r");
        ev.stopPropagation();
        scheduleClearTextarea();
        return;
      }
      if (ie.inputType === "deleteContentBackward" && now - lastBackspaceKeydownAt > 35) {
        sendToPty("\x7f");
        ev.stopPropagation();
      }
    };

    host.addEventListener("keydown", onCaptureKeydown, { capture: true });
    host.addEventListener("keypress", onCaptureKeypress, { capture: true });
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
      clearPendingControl();
      if (resizeTimer !== null) window.clearTimeout(resizeTimer);
      host.removeEventListener("keydown", onCaptureKeydown, { capture: true });
      host.removeEventListener("keypress", onCaptureKeypress, { capture: true });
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
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
          const hasSel = Boolean(termRef.current?.hasSelection());
          setCtxMenu({ x: e.clientX, y: e.clientY, hasSelection: hasSel });
        }}
      />

      {ctxMenu &&
        createPortal(
          <div
            ref={ctxMenuRef}
            className="thread-ctx-menu"
            role="menu"
            style={{ left: ctxPos.left, top: ctxPos.top }}
            onContextMenu={(e) => e.preventDefault()}
            onMouseDown={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              disabled={!ctxMenu.hasSelection}
              onClick={() => {
                const term = termRef.current;
                const sel = term?.getSelection() ?? "";
                setCtxMenu(null);
                if (sel) {
                  void navigator.clipboard.writeText(sel).catch(() => undefined);
                  term?.clearSelection();
                }
                term?.focus();
              }}
            >
              <span className="thread-ctx-item-left">
                <Copy size={14} />
                <span>{isVi ? "Sao chép" : "Copy"}</span>
              </span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                const term = termRef.current;
                setCtxMenu(null);
                void navigator.clipboard
                  .readText()
                  .then((text) => {
                    if (text) term?.paste(text);
                    term?.focus();
                  })
                  .catch(() => {
                    term?.focus();
                  });
              }}
            >
              <span className="thread-ctx-item-left">
                <ClipboardPaste size={14} />
                <span>{isVi ? "Dán" : "Paste"}</span>
              </span>
            </button>
            <div className="thread-ctx-sep" />
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                const term = termRef.current;
                setCtxMenu(null);
                term?.clear();
                term?.focus();
              }}
            >
              <span className="thread-ctx-item-left">
                <Trash2 size={14} />
                <span>{isVi ? "Xóa màn hình" : "Clear"}</span>
              </span>
            </button>
          </div>,
          document.body,
        )}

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
