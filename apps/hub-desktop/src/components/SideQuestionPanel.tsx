import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUp,
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  CornerDownLeft,
  Loader2,
  MessageSquarePlus,
  Square,
  X,
} from "lucide-react";
import type { ModelItem, SideQuestionTurnItem } from "../lib/api";
import { useI18n } from "../lib/i18n";
import { formatDurationHuman } from "../lib/formatDuration";
import { CompactQuotePill } from "./CompactQuotePill";
import { MarkdownView } from "./MarkdownView";

export interface SideQuestionMessage extends SideQuestionTurnItem {
  id: string;
  model?: string | null;
  workedMs?: number | null;
  outputTokensPerSec?: number | null;
  error?: string | null;
}

export interface SideQuestionSessionState {
  anchorMessageId: number | null;
  anchorRole: string;
  anchorAuthorLabel: string;
  selectedText: string;
  messages: SideQuestionMessage[];
  draft: string;
  running: boolean;
  turnId: string | null;
  phase: string;
  collapsed: boolean;
  focusSeq: number;
}

const SIDE_MODEL_STORAGE_KEY = "codex_hub_side_question_model";

export function loadSavedSideQuestionModel(): string {
  try {
    return window.localStorage.getItem(SIDE_MODEL_STORAGE_KEY) || "";
  } catch {
    return "";
  }
}

export function saveSideQuestionModel(modelId: string): void {
  try {
    if (modelId) {
      window.localStorage.setItem(SIDE_MODEL_STORAGE_KEY, modelId);
    } else {
      window.localStorage.removeItem(SIDE_MODEL_STORAGE_KEY);
    }
  } catch {
    // Bỏ qua nếu WebView hạn chế localStorage.
  }
}

export function SideQuestionPanel({
  session,
  models,
  selectedModel,
  defaultModel,
  isVi,
  promoting,
  onChangeModel,
  onChangeDraft,
  onSend,
  onStop,
  onToggleCollapse,
  onClose,
  onJumpToAnchor,
  onInsertToMain,
  onPromoteToThread,
  onOpenFileLink,
}: {
  session: SideQuestionSessionState;
  models: ModelItem[];
  selectedModel: string;
  defaultModel: string;
  isVi: boolean;
  promoting: boolean;
  onChangeModel: (modelId: string) => void;
  onChangeDraft: (val: string) => void;
  onSend: (text: string) => void;
  onStop: () => void;
  onToggleCollapse: () => void;
  onClose: () => void;
  onJumpToAnchor: (msgId: number) => void;
  onInsertToMain: (answerText: string, modelLabel?: string | null) => void;
  onPromoteToThread: () => void;
  onOpenFileLink: (ref: { path: string; startLine?: number; endLine?: number }) => void;
}) {
  const { t } = useI18n();
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);

  const effectiveModel = selectedModel || defaultModel || models[0]?.id || "gemini/auto";

  const groupedModels = useMemo(() => {
    const enabled = models.filter((m) => m.enabled);
    const list = enabled.length > 0 ? enabled : models;
    const map = new Map<string, ModelItem[]>();
    for (const m of list) {
      const owner = m.owned_by || "other";
      const arr = map.get(owner) ?? [];
      arr.push(m);
      map.set(owner, arr);
    }
    return Array.from(map.entries());
  }, [models]);

  useEffect(() => {
    if (!session.collapsed) {
      window.setTimeout(() => inputRef.current?.focus(), 30);
    }
  }, [session.collapsed, session.focusSeq]);

  useEffect(() => {
    if (session.collapsed) return;
    const el = scrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [session.collapsed, session.messages.length, session.running, session.phase]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !session.collapsed) {
        const active = document.activeElement;
        if (active && inputRef.current?.parentElement?.contains(active)) {
          e.preventDefault();
          onClose();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose, session.collapsed]);

  const handleCopy = async (id: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const ta = document.createElement("textarea");
      ta.value = text;
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      document.body.removeChild(ta);
    }
    setCopiedId(id);
    window.setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1400);
  };

  const handleSubmit = () => {
    const clean = session.draft.trim();
    if (!clean || session.running) return;
    onSend(clean);
  };

  return (
    <aside
      className={`side-q-panel${session.collapsed ? " is-collapsed" : ""}`}
      aria-label={t("assistant.chat.sideQuestion")}
    >
      <div className="side-q-header">
        <div className="side-q-title-wrap">
          <span className="side-q-title">{t("assistant.chat.sideQuestion")}</span>
          <span className="badge neutral side-q-badge">
            {t("assistant.chat.sideQuestionEphemeral")}
          </span>
        </div>
        <div className="side-q-header-actions">
          {!session.collapsed && groupedModels.length > 0 && (
            <select
              className="side-q-model-select"
              value={effectiveModel}
              title={t("assistant.chat.sideQuestionModel")}
              aria-label={t("assistant.chat.sideQuestionModel")}
              disabled={session.running}
              onChange={(e) => onChangeModel(e.target.value)}
            >
              {groupedModels.map(([owner, items]) => (
                <optgroup key={owner} label={owner}>
                  {items.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.display_name || m.id}
                    </option>
                  ))}
                </optgroup>
              ))}
            </select>
          )}
          <button
            type="button"
            className="chat-icon-btn"
            title={
              session.collapsed
                ? t("assistant.chat.sideQuestionExpand")
                : t("assistant.chat.sideQuestionCollapse")
            }
            onClick={onToggleCollapse}
          >
            {session.collapsed ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
          </button>
          <button
            type="button"
            className="chat-icon-btn"
            title={t("assistant.chat.sideQuestionClose")}
            onClick={onClose}
          >
            <X size={14} />
          </button>
        </div>
      </div>

      {!session.collapsed && (
        <>
          <div className="side-q-quote-bar">
            <CompactQuotePill
              text={session.selectedText}
              messageId={session.anchorMessageId}
              onJump={onJumpToAnchor}
              jumpLabel={t("assistant.chat.jumpToQuoted")}
            />
          </div>

          <div ref={scrollRef} className="side-q-messages">
            {session.messages.length === 0 && !session.running ? (
              <div className="side-q-empty">
                <div className="side-q-empty-title">{t("assistant.chat.sideQuestionEmpty")}</div>
                <div className="side-q-empty-hint">{t("assistant.chat.sideQuestionHint")}</div>
              </div>
            ) : (
              session.messages.map((msg) =>
                msg.role === "user" ? (
                  <div key={msg.id} className="side-q-msg user">
                    <div className="side-q-user-bubble">{msg.content}</div>
                  </div>
                ) : (
                  <div key={msg.id} className={`side-q-msg assistant${msg.error ? " is-error" : ""}`}>
                    {msg.error ? (
                      <div className="side-q-error-text">{msg.error}</div>
                    ) : (
                      <div className="side-q-md">
                        <MarkdownView content={msg.content} onOpenFileLink={onOpenFileLink} />
                      </div>
                    )}
                    {!msg.error && (
                      <div className="side-q-msg-footer">
                        <div className="side-q-msg-actions">
                          <button
                            type="button"
                            className="side-q-action-btn"
                            title={t("assistant.chat.copyMsg")}
                            onClick={() => void handleCopy(msg.id, msg.content)}
                          >
                            {copiedId === msg.id ? <Check size={11} /> : <Copy size={11} />}
                            <span>
                              {copiedId === msg.id
                                ? t("assistant.chat.copiedMsg")
                                : isVi
                                  ? "Sao chép"
                                  : "Copy"}
                            </span>
                          </button>
                          <button
                            type="button"
                            className="side-q-action-btn"
                            onClick={() => onInsertToMain(msg.content, msg.model)}
                          >
                            <CornerDownLeft size={11} />
                            <span>{t("assistant.chat.insertToMainChat")}</span>
                          </button>
                          <button
                            type="button"
                            className="side-q-action-btn"
                            disabled={promoting || session.running}
                            onClick={onPromoteToThread}
                          >
                            {promoting ? (
                              <Loader2 size={11} className="chat-spin" />
                            ) : (
                              <MessageSquarePlus size={11} />
                            )}
                            <span>{t("assistant.chat.openAsThread")}</span>
                          </button>
                        </div>
                        {typeof msg.workedMs === "number" && msg.workedMs > 0 && (
                          <span className="side-q-meta mono">
                            {formatDurationHuman(msg.workedMs, { isVi })}
                          </span>
                        )}
                      </div>
                    )}
                  </div>
                ),
              )
            )}

            {session.running && (
              <div className="side-q-loading">
                <Loader2 size={13} className="chat-spin" />
                <span>
                  {session.phase || (isVi ? "Đang trả lời nhanh..." : "Thinking...")}
                </span>
              </div>
            )}
          </div>

          <div className="side-q-composer">
            <textarea
              ref={inputRef}
              className="side-q-textarea"
              rows={2}
              value={session.draft}
              placeholder={
                session.messages.length === 0
                  ? t("assistant.chat.sideQuestionPlaceholder")
                  : t("assistant.chat.sideQuestionFollowUp")
              }
              onChange={(e) => onChangeDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  handleSubmit();
                }
              }}
            />
            {session.running ? (
              <button
                key="side-stop"
                type="button"
                className="side-q-send-btn is-stop"
                title={t("assistant.chat.stop")}
                onClick={onStop}
              >
                <Square size={12} fill="currentColor" />
              </button>
            ) : (
              <button
                key="side-send"
                type="button"
                className="side-q-send-btn"
                disabled={!session.draft.trim()}
                title={t("assistant.chat.send")}
                onClick={handleSubmit}
              >
                <ArrowUp size={14} />
              </button>
            )}
          </div>
        </>
      )}
    </aside>
  );
}
