import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { createPortal } from "react-dom";

export interface ChatTextSelectionPayload {
  messageId: number;
  role: string;
  authorLabel: string;
  text: string;
}

interface FloatingSelectionState extends ChatTextSelectionPayload {
  anchorX: number;
  anchorTop: number;
  anchorBottom: number;
}

const EXCLUDED_SELECTOR =
  "textarea, input, button, [contenteditable='true'], .chat-msg-actions, .chat-msg-error-bar, .chat-view-changes-bar, .live-steps-card, .tool-activity-card, .chat-selection-pill";

function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  return /Mac/i.test(navigator.platform || navigator.userAgent);
}

function getElementFromNode(node: Node | null): Element | null {
  if (!node) return null;
  return node instanceof Element ? node : node.parentElement;
}

export function extractChatSelectionFromWindow(
  container: HTMLElement | null,
): FloatingSelectionState | null {
  if (!container) return null;
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
  const text = sel.toString().trim();
  if (text.length < 2) return null;

  const anchorEl = getElementFromNode(sel.anchorNode);
  const focusEl = getElementFromNode(sel.focusNode);
  if (!anchorEl || !focusEl) return null;
  if (!container.contains(anchorEl) || !container.contains(focusEl)) return null;
  if (anchorEl.closest(EXCLUDED_SELECTOR) || focusEl.closest(EXCLUDED_SELECTOR)) {
    return null;
  }

  const anchorRow = anchorEl.closest(".chat-msg-row[data-msg-id]") as HTMLElement | null;
  const focusRow = focusEl.closest(".chat-msg-row[data-msg-id]") as HTMLElement | null;
  if (!anchorRow || !focusRow || anchorRow !== focusRow) return null;

  const rawId = Number(anchorRow.getAttribute("data-msg-id"));
  if (!Number.isFinite(rawId) || rawId <= 0) return null;

  const role = anchorRow.getAttribute("data-msg-role") || "assistant";
  const authorLabel =
    anchorRow.getAttribute("data-msg-author") || (role === "user" ? "You" : "Assistant");

  const range = sel.getRangeAt(0);
  const rect = range.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return null;

  const cRect = container.getBoundingClientRect();
  if (rect.bottom < cRect.top || rect.top > cRect.bottom) return null;

  return {
    messageId: rawId,
    role,
    authorLabel,
    text,
    anchorX: rect.left + rect.width / 2,
    anchorTop: rect.top,
    anchorBottom: rect.bottom,
  };
}

export function ChatSelectionToolbar({
  containerRef,
  isVi,
  quoteLabel,
  sideQuestionLabel,
  onQuote,
  onSideQuestion,
}: {
  containerRef: RefObject<HTMLDivElement | null>;
  isVi: boolean;
  quoteLabel: string;
  sideQuestionLabel: string;
  onQuote: (payload: ChatTextSelectionPayload) => void;
  onSideQuestion: (payload: ChatTextSelectionPayload) => void;
}) {
  const [selection, setSelection] = useState<FloatingSelectionState | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number; ready: boolean }>({
    left: 0,
    top: 0,
    ready: false,
  });
  const pillRef = useRef<HTMLDivElement>(null);
  const rafRef = useRef<number | null>(null);
  const isMac = isMacPlatform();

  const clearSelectionPill = useCallback(() => {
    setSelection(null);
    setPos((prev) => (prev.ready ? { ...prev, ready: false } : prev));
  }, []);

  const syncSelection = useCallback(() => {
    if (rafRef.current !== null) {
      window.cancelAnimationFrame(rafRef.current);
    }
    rafRef.current = window.requestAnimationFrame(() => {
      rafRef.current = null;
      const next = extractChatSelectionFromWindow(containerRef.current);
      if (!next) {
        clearSelectionPill();
        return;
      }
      setSelection(next);
    });
  }, [clearSelectionPill, containerRef]);

  useEffect(() => {
    const onSelectionChange = () => syncSelection();
    const onPointerUp = () => syncSelection();
    const onKeyUp = () => syncSelection();
    const onScroll = (ev: Event) => {
      if (ev.target instanceof Node && pillRef.current?.contains(ev.target)) return;
      clearSelectionPill();
    };
    const onResize = () => clearSelectionPill();
    const onContextMenuOpened = () => clearSelectionPill();

    const onExternalAction = (ev: Event) => {
      const custom = ev as CustomEvent<ChatTextSelectionPayload & { kind: "quote" | "side-question" }>;
      const d = custom.detail;
      if (!d || !d.text) return;
      clearSelectionPill();
      window.getSelection()?.removeAllRanges();
      if (d.kind === "quote") {
        onQuote({
          messageId: d.messageId,
          role: d.role,
          authorLabel: d.authorLabel,
          text: d.text,
        });
      } else {
        onSideQuestion({
          messageId: d.messageId,
          role: d.role,
          authorLabel: d.authorLabel,
          text: d.text,
        });
      }
    };

    document.addEventListener("selectionchange", onSelectionChange);
    document.addEventListener("mouseup", onPointerUp);
    document.addEventListener("keyup", onKeyUp);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onResize);
    window.addEventListener("codex-hub:context-menu-opened", onContextMenuOpened);
    window.addEventListener("codex-hub:chat-selection-action", onExternalAction);

    return () => {
      if (rafRef.current !== null) window.cancelAnimationFrame(rafRef.current);
      document.removeEventListener("selectionchange", onSelectionChange);
      document.removeEventListener("mouseup", onPointerUp);
      document.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onResize);
      window.removeEventListener("codex-hub:context-menu-opened", onContextMenuOpened);
      window.removeEventListener("codex-hub:chat-selection-action", onExternalAction);
    };
  }, [clearSelectionPill, containerRef, onQuote, onSideQuestion, syncSelection]);

  useEffect(() => {
    if (!selection) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        clearSelectionPill();
        return;
      }
      if (!(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return;
      const key = e.key.toLowerCase();
      if (key !== "l" && key !== "e") return;
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA")) return;

      e.preventDefault();
      e.stopPropagation();
      const payload: ChatTextSelectionPayload = {
        messageId: selection.messageId,
        role: selection.role,
        authorLabel: selection.authorLabel,
        text: selection.text,
      };
      clearSelectionPill();
      window.getSelection()?.removeAllRanges();
      if (key === "l") {
        onQuote(payload);
      } else {
        onSideQuestion(payload);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [clearSelectionPill, onQuote, onSideQuestion, selection]);

  useLayoutEffect(() => {
    if (!selection) return;
    const el = pillRef.current;
    const pad = 10;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const w = el?.offsetWidth || 260;
    const h = el?.offsetHeight || 34;

    const preferBelow = selection.anchorBottom + 8;
    const top =
      preferBelow + h <= vh - pad
        ? preferBelow
        : Math.max(pad, selection.anchorTop - h - 8);
    const left = Math.max(pad, Math.min(selection.anchorX - w / 2, vw - w - pad));
    setPos({ left, top, ready: true });
  }, [selection]);

  if (!selection) return null;

  const triggerAction = (kind: "quote" | "side-question") => {
    const payload: ChatTextSelectionPayload = {
      messageId: selection.messageId,
      role: selection.role,
      authorLabel: selection.authorLabel,
      text: selection.text,
    };
    clearSelectionPill();
    window.getSelection()?.removeAllRanges();
    if (kind === "quote") onQuote(payload);
    else onSideQuestion(payload);
  };

  const quoteHint = isMac ? "⌘L" : "Ctrl+L";
  const sideHint = isMac ? "⌘E" : "Ctrl+E";

  return createPortal(
    <div
      ref={pillRef}
      className={`chat-selection-pill${pos.ready ? " is-ready" : ""}`}
      role="toolbar"
      aria-label={isVi ? "Thao tác trên đoạn văn bản đã chọn" : "Selection actions"}
      style={{ left: pos.left, top: pos.top }}
      onMouseDown={(e) => e.preventDefault()}
      onContextMenu={(e) => e.preventDefault()}
    >
      <button
        type="button"
        className="chat-selection-pill-btn"
        onClick={() => triggerAction("quote")}
      >
        <span>{quoteLabel}</span>
        <kbd className="chat-selection-kbd">{quoteHint}</kbd>
      </button>
      <span className="chat-selection-pill-sep" aria-hidden="true" />
      <button
        type="button"
        className="chat-selection-pill-btn"
        onClick={() => triggerAction("side-question")}
      >
        <span>{sideQuestionLabel}</span>
        <kbd className="chat-selection-kbd">{sideHint}</kbd>
      </button>
    </div>,
    document.body,
  );
}
