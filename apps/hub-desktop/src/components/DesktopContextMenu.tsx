import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Copy, ExternalLink, Link2, MessageSquarePlus, Quote } from "lucide-react";
import { openExternalUrl } from "../lib/api";

const EDITABLE_INPUT_TYPES = new Set([
  "",
  "text",
  "search",
  "email",
  "url",
  "password",
  "tel",
  "number",
]);

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (target.closest("textarea.xterm-helper-textarea")) return false;
  const editable = target.closest("textarea, input, [contenteditable]");
  if (!editable) return false;
  if (editable instanceof HTMLTextAreaElement) {
    return !editable.disabled;
  }
  if (editable instanceof HTMLInputElement) {
    return !editable.disabled && EDITABLE_INPUT_TYPES.has((editable.type || "text").toLowerCase());
  }
  if (editable instanceof HTMLElement) {
    const attr = editable.getAttribute("contenteditable");
    return attr === "" || attr === "true";
  }
  return false;
}

function getSafeExternalHref(target: EventTarget | null): string | null {
  if (!(target instanceof Element)) return null;
  const anchor = target.closest("a[href]") as HTMLAnchorElement | null;
  if (!anchor) return null;
  const raw = anchor.getAttribute("href")?.trim() ?? "";
  if (!raw) return null;
  const lower = raw.toLowerCase();
  if (lower.startsWith("https://") || lower.startsWith("http://") || lower.startsWith("mailto:")) {
    return raw;
  }
  return null;
}

interface ChatSelectionContext {
  messageId: number;
  role: string;
  authorLabel: string;
  text: string;
}

interface DesktopMenuState {
  x: number;
  y: number;
  href: string | null;
  selectedText: string | null;
  chatSelection: ChatSelectionContext | null;
}

export function DesktopContextMenu({
  isVi,
  notify,
}: {
  isVi: boolean;
  notify: (msg: string) => void;
}) {
  const [menu, setMenu] = useState<DesktopMenuState | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: 0, top: 0 });

  useEffect(() => {
    const onContextMenu = (e: MouseEvent) => {
      if (e.defaultPrevented) return;
      const isDev = Boolean((import.meta as { env?: { DEV?: boolean } }).env?.DEV);
      if (isDev && e.shiftKey && e.altKey) return;
      if (isEditableTarget(e.target)) return;

      e.preventDefault();

      const href = getSafeExternalHref(e.target);
      const selection = window.getSelection();
      const rawSelected = selection?.toString() ?? "";
      let selectedText: string | null = null;
      if (rawSelected.trim().length > 0 && selection && e.target instanceof Node) {
        let containsTarget = false;
        try {
          containsTarget = selection.containsNode(e.target, true);
        } catch {
          containsTarget = false;
        }
        const userSelect =
          e.target instanceof Element ? window.getComputedStyle(e.target).userSelect : "none";
        if (containsTarget || userSelect !== "none") {
          selectedText = rawSelected;
        }
      }

      let chatSelection: ChatSelectionContext | null = null;
      if (selectedText && e.target instanceof Element) {
        const row = e.target.closest(".chat-messages .chat-msg-row[data-msg-id]") as HTMLElement | null;
        if (row) {
          const msgId = Number(row.getAttribute("data-msg-id"));
          if (Number.isFinite(msgId) && msgId > 0) {
            const role = row.getAttribute("data-msg-role") || "assistant";
            const authorLabel =
              row.getAttribute("data-msg-author") || (role === "user" ? "You" : "Assistant");
            chatSelection = {
              messageId: msgId,
              role,
              authorLabel,
              text: selectedText.trim(),
            };
          }
        }
      }

      if (href || selectedText) {
        window.dispatchEvent(new CustomEvent("codex-hub:context-menu-opened"));
        setMenu({
          x: e.clientX,
          y: e.clientY,
          href,
          selectedText,
          chatSelection,
        });
      } else {
        setMenu(null);
      }
    };

    document.addEventListener("contextmenu", onContextMenu);
    return () => document.removeEventListener("contextmenu", onContextMenu);
  }, []);

  useLayoutEffect(() => {
    if (!menu) return;
    const el = menuRef.current;
    if (!el) {
      setPos({ left: menu.x, top: menu.y });
      return;
    }
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    setPos({
      left: Math.max(pad, Math.min(menu.x, vw - rect.width - pad)),
      top: Math.max(pad, Math.min(menu.y, vh - rect.height - pad)),
    });
  }, [menu]);

  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onPointerDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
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
  }, [menu]);

  if (!menu) return null;

  const copyText = async (text: string, okMsg: string) => {
    try {
      await navigator.clipboard.writeText(text);
      notify(okMsg);
    } catch {
      notify(isVi ? "Không sao chép được vào clipboard." : "Failed to copy to clipboard.");
    }
  };

  return createPortal(
    <div
      ref={menuRef}
      className="thread-ctx-menu"
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onContextMenu={(e) => e.preventDefault()}
      onMouseDown={(e) => e.stopPropagation()}
    >
      {menu.href && (
        <>
          <button
            type="button"
            role="menuitem"
            className="thread-ctx-item"
            onClick={() => {
              const targetUrl = menu.href;
              setMenu(null);
              if (targetUrl) void openExternalUrl(targetUrl);
            }}
          >
            <span className="thread-ctx-item-left">
              <ExternalLink size={14} />
              <span>{isVi ? "Mở trong trình duyệt" : "Open in browser"}</span>
            </span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="thread-ctx-item"
            onClick={() => {
              const targetUrl = menu.href;
              setMenu(null);
              if (targetUrl) {
                void copyText(
                  targetUrl,
                  isVi ? "Đã sao chép liên kết." : "Link copied.",
                );
              }
            }}
          >
            <span className="thread-ctx-item-left">
              <Link2 size={14} />
              <span>{isVi ? "Sao chép liên kết" : "Copy link"}</span>
            </span>
          </button>
        </>
      )}

      {menu.href && menu.selectedText && <div className="thread-ctx-sep" />}

      {menu.chatSelection && (
        <>
          <button
            type="button"
            role="menuitem"
            className="thread-ctx-item"
            onClick={() => {
              const detail = menu.chatSelection;
              setMenu(null);
              if (detail) {
                window.dispatchEvent(
                  new CustomEvent("codex-hub:chat-selection-action", {
                    detail: { kind: "quote", ...detail },
                  }),
                );
              }
            }}
          >
            <span className="thread-ctx-item-left">
              <Quote size={14} />
              <span>{isVi ? "Trích dẫn" : "Quote"}</span>
            </span>
            <span className="chat-muted mono" style={{ fontSize: 11 }}>
              {/Mac/i.test(navigator.platform || navigator.userAgent) ? "⌘L" : "Ctrl+L"}
            </span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="thread-ctx-item"
            onClick={() => {
              const detail = menu.chatSelection;
              setMenu(null);
              if (detail) {
                window.dispatchEvent(
                  new CustomEvent("codex-hub:chat-selection-action", {
                    detail: { kind: "side-question", ...detail },
                  }),
                );
              }
            }}
          >
            <span className="thread-ctx-item-left">
              <MessageSquarePlus size={14} />
              <span>{isVi ? "Hỏi bên lề" : "Side Question"}</span>
            </span>
            <span className="chat-muted mono" style={{ fontSize: 11 }}>
              {/Mac/i.test(navigator.platform || navigator.userAgent) ? "⌘E" : "Ctrl+E"}
            </span>
          </button>
          <div className="thread-ctx-sep" />
        </>
      )}

      {menu.selectedText && (
        <button
          type="button"
          role="menuitem"
          className="thread-ctx-item"
          onClick={() => {
            const text = menu.selectedText;
            setMenu(null);
            if (text) {
              void copyText(text, isVi ? "Đã sao chép." : "Copied.");
            }
          }}
        >
          <span className="thread-ctx-item-left">
            <Copy size={14} />
            <span>{isVi ? "Sao chép" : "Copy"}</span>
          </span>
        </button>
      )}
    </div>,
    document.body,
  );
}
