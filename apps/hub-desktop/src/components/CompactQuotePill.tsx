import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";

export function formatCompactQuotePreview(raw: string, maxChars = 26): string {
  const clean = raw
    .replace(/\s+/g, " ")
    .replace(/^(?:>\s*|[-*#]+\s*)/, "")
    .trim();
  if (!clean) return "";
  if (clean.length <= maxChars) return clean;
  return `${clean.slice(0, maxChars).trimEnd()}...`;
}

function QuoteMarkIcon() {
  return (
    <svg
      width="11"
      height="11"
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      className="chat-quote-pill-icon"
    >
      <path d="M6.4 3.2C4.1 4.4 2.6 6.4 2.6 9.1c0 2.1 1.3 3.7 3.2 3.7 1.6 0 2.9-1.2 2.9-2.8 0-1.5-1.1-2.6-2.5-2.6-.3 0-.6 0-.8.1.3-1.3 1.1-2.4 2.2-3.1L6.4 3.2zm6.8 0c-2.3 1.2-3.8 3.2-3.8 5.9 0 2.1 1.3 3.7 3.2 3.7 1.6 0 2.9-1.2 2.9-2.8 0-1.5-1.1-2.6-2.5-2.6-.3 0-.6 0-.8.1.3-1.3 1.1-2.4 2.2-3.1l-1.2-1.2z" />
    </svg>
  );
}

export function CompactQuotePill({
  text,
  messageId,
  onJump,
  onRemove,
  removeLabel,
  jumpLabel,
}: {
  text: string;
  messageId?: number | null;
  onJump?: (messageId: number) => void;
  onRemove?: () => void;
  removeLabel?: string;
  jumpLabel?: string;
}) {
  const pillRef = useRef<HTMLSpanElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);
  const openTimerRef = useRef<number | null>(null);
  const closeTimerRef = useRef<number | null>(null);
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ left: number; top: number; ready: boolean }>({
    left: 0,
    top: 0,
    ready: false,
  });

  const fullText = text.trim();
  const preview = formatCompactQuotePreview(fullText);

  const clearTimers = useCallback(() => {
    if (openTimerRef.current !== null) {
      window.clearTimeout(openTimerRef.current);
      openTimerRef.current = null;
    }
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
  }, []);

  const scheduleOpen = useCallback(() => {
    if (!fullText) return;
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
    if (open) return;
    if (openTimerRef.current !== null) return;
    openTimerRef.current = window.setTimeout(() => {
      openTimerRef.current = null;
      setOpen(true);
    }, 100);
  }, [fullText, open]);

  const scheduleClose = useCallback(() => {
    if (openTimerRef.current !== null) {
      window.clearTimeout(openTimerRef.current);
      openTimerRef.current = null;
    }
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
    }
    closeTimerRef.current = window.setTimeout(() => {
      closeTimerRef.current = null;
      setOpen(false);
      setPos((prev) => (prev.ready ? { ...prev, ready: false } : prev));
    }, 120);
  }, []);

  useEffect(() => () => clearTimers(), [clearTimers]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        clearTimers();
        setOpen(false);
      }
    };
    const onScroll = (ev: Event) => {
      if (ev.target instanceof Node && popoverRef.current?.contains(ev.target)) return;
      clearTimers();
      setOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [clearTimers, open]);

  useLayoutEffect(() => {
    if (!open) return;
    const anchor = pillRef.current;
    const pop = popoverRef.current;
    if (!anchor) return;
    const rect = anchor.getBoundingClientRect();
    const pad = 10;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const popW = pop?.offsetWidth || 320;
    const popH = pop?.offsetHeight || 80;

    const placeBelow = rect.top < 160 && rect.bottom + 8 + popH <= vh - pad;
    const top = placeBelow
      ? rect.bottom + 8
      : Math.max(pad, rect.top - popH - 8);
    const left = Math.max(pad, Math.min(rect.left, vw - popW - pad));
    setPos({ left, top, ready: true });
  }, [open, fullText]);

  if (!preview) return null;

  const canJump = Boolean(messageId && messageId > 0 && onJump);

  return (
    <>
      <span
        ref={pillRef}
        className="chat-quote-pill"
        onMouseEnter={scheduleOpen}
        onMouseLeave={scheduleClose}
      >
        {canJump ? (
          <button
            type="button"
            className="chat-quote-pill-main"
            aria-label={jumpLabel ? `${jumpLabel}: ${preview}` : preview}
            onClick={() => {
              if (messageId && onJump) {
                clearTimers();
                setOpen(false);
                onJump(messageId);
              }
            }}
          >
            <QuoteMarkIcon />
            <span className="chat-quote-pill-label">{preview}</span>
          </button>
        ) : (
          <span className="chat-quote-pill-main">
            <QuoteMarkIcon />
            <span className="chat-quote-pill-label">{preview}</span>
          </span>
        )}
        {onRemove && (
          <button
            type="button"
            className="chat-quote-pill-rm"
            title={removeLabel}
            aria-label={removeLabel || "Remove quote"}
            onClick={(e) => {
              e.stopPropagation();
              clearTimers();
              setOpen(false);
              onRemove();
            }}
          >
            <X size={11} />
          </button>
        )}
      </span>

      {open &&
        createPortal(
          <div
            ref={popoverRef}
            className={`chat-quote-preview-popover${pos.ready ? " is-ready" : ""}`}
            style={{ left: pos.left, top: pos.top }}
            onMouseEnter={scheduleOpen}
            onMouseLeave={scheduleClose}
            onContextMenu={(e) => e.preventDefault()}
          >
            {fullText}
          </div>,
          document.body,
        )}
    </>
  );
}
