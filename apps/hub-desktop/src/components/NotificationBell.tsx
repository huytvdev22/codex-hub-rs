import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertCircle,
  AlertTriangle,
  ArrowRight,
  Bell,
  CheckCheck,
  Download,
  MessageSquare,
  Settings,
  X,
} from "lucide-react";
import {
  AssistantThread,
  DashboardAlert,
  hubApi,
  markAllThreadsRead,
  markThreadRead,
  UpdateCheckResult,
} from "../lib/api";
import type { Lang } from "../lib/i18n";
import type { MonitorTab } from "../pages/MonitorPage";
import type { SettingsSectionId } from "../pages/SettingsPage";

type NotiCategory = "messages" | "alerts";
type NotiSeverity = "danger" | "warning" | "info";
type NotiFilter = "all" | NotiCategory;

interface NotiItem {
  id: string;
  dismissKey?: string;
  category: NotiCategory;
  severity: NotiSeverity;
  title: string;
  tag: string;
  summary: string;
  timestampMs: number | null;
  threadId?: string;
  onNavigate: () => void;
}

const POPOVER_WIDTH = 312;
const VIEWPORT_PAD = 10;

function formatCompactAge(tsMs: number | null, nowMs: number, isVi: boolean): string {
  if (!tsMs || !Number.isFinite(tsMs) || tsMs <= 0) return "";
  const diffSec = Math.max(0, Math.floor((nowMs - tsMs) / 1000));
  if (diffSec < 60) return isVi ? "0p" : "now";
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}${isVi ? "p" : "m"}`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr}${isVi ? "g" : "h"}`;
  const diffDay = Math.floor(diffHr / 24);
  return `${diffDay}${isVi ? "n" : "d"}`;
}

function alertKey(al: DashboardAlert): string {
  return `alert:${al.code}:${al.provider ?? ""}:${al.profileId ?? ""}`;
}

function providerDisplayName(provider: string | null): string {
  switch (provider) {
    case "gemini":
      return "Gemini";
    case "chatgpt":
      return "ChatGPT";
    case "claude":
      return "Claude";
    case "ai-studio":
      return "AI Studio";
    case "duck-ai":
      return "Duck.ai";
    case "m365-copilot":
      return "M365 Copilot";
    default:
      return provider || "System";
  }
}

export function NotificationBell({
  lang,
  unreadThreadIds,
  unreadBadgeEnabled,
  gatewayStartupError,
  onOpenChatThread,
  onOpenMonitor,
  onOpenSettings,
  onUnreadSync,
}: {
  lang: Lang;
  unreadThreadIds: string[];
  unreadBadgeEnabled: boolean;
  gatewayStartupError: string | null;
  onOpenChatThread: (threadId: string) => void;
  onOpenMonitor: (tab: MonitorTab) => void;
  onOpenSettings: (section: SettingsSectionId) => void;
  onUnreadSync: (ids: string[]) => void;
}) {
  const isVi = lang === "vi";
  const btnRef = useRef<HTMLButtonElement | null>(null);
  const popRef = useRef<HTMLDivElement | null>(null);

  const [open, setOpen] = useState(false);
  const [filter, setFilter] = useState<NotiFilter>("all");
  const [pos, setPos] = useState<{ top: number; left: number; maxHeight: number }>({
    top: 42,
    left: 10,
    maxHeight: 360,
  });
  const [ringing, setRinging] = useState(false);
  const [alerts, setAlerts] = useState<DashboardAlert[]>([]);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const [threadMeta, setThreadMeta] = useState<Record<string, AssistantThread>>({});
  const [dismissedKeys, setDismissedKeys] = useState<Set<string>>(() => new Set());

  const lastFocusPollRef = useRef(0);
  const threadMetaRef = useRef<Record<string, AssistantThread>>({});
  threadMetaRef.current = threadMeta;
  const prevCountRef = useRef<number | null>(null);
  const ringTimerRef = useRef<number | null>(null);

  const fetchAlerts = useCallback(async () => {
    if (gatewayStartupError) {
      setAlerts([]);
      return;
    }
    try {
      const snap = await hubApi.getDashboardSnapshot();
      setAlerts(Array.isArray(snap.alerts) ? snap.alerts : []);
    } catch {
      // Giữ trạng thái cảnh báo cũ nếu request tạm lỗi.
    }
  }, [gatewayStartupError]);

  // Poll nhẹ cảnh báo Profile / Hệ thống (20s khi cửa sổ đang hiển thị + refresh khi focus).
  useEffect(() => {
    void fetchAlerts();
    const id = window.setInterval(() => {
      if (document.hidden) return;
      void fetchAlerts();
    }, 20_000);
    const onFocus = () => {
      const now = Date.now();
      if (now - lastFocusPollRef.current < 4_000) return;
      lastFocusPollRef.current = now;
      void fetchAlerts();
    };
    window.addEventListener("focus", onFocus);
    return () => {
      window.clearInterval(id);
      window.removeEventListener("focus", onFocus);
    };
  }, [fetchAlerts]);

  // Kiểm tra bản cập nhật 1 lần sau mount 6s (nếu người dùng bật autoCheck).
  useEffect(() => {
    if (gatewayStartupError) return;
    let alive = true;
    const timer = window.setTimeout(() => {
      void (async () => {
        try {
          const settings = await hubApi.getUpdaterSettings();
          if (!alive || !settings.autoCheck) return;
          const res = await hubApi.checkForUpdates();
          if (alive) setUpdateInfo(res);
        } catch {
          // Bỏ qua lỗi mạng khi tự kiểm tra bản cập nhật nền.
        }
      })();
    }, 6_000);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [gatewayStartupError]);

  const fetchThreadMetadata = useCallback(async () => {
    if (gatewayStartupError) return;
    try {
      const res = await hubApi.listAssistantThreads({ limit: 80 });
      const map: Record<string, AssistantThread> = {};
      for (const th of res.data ?? []) {
        map[th.threadId] = th;
      }
      setThreadMeta((prev) => ({ ...prev, ...map }));
    } catch {
      // Giữ metadata hiện có hoặc dùng fallback title.
    }
  }, [gatewayStartupError]);

  // Nạp metadata thread khi có unread ID mới chưa nằm trong cache.
  useEffect(() => {
    if (!unreadBadgeEnabled || unreadThreadIds.length === 0) return;
    const hasMissing = unreadThreadIds.some((id) => !threadMetaRef.current[id]);
    if (hasMissing) {
      void fetchThreadMetadata();
    }
  }, [unreadBadgeEnabled, unreadThreadIds, fetchThreadMetadata]);

  // Làm mới dữ liệu khi mở popover.
  useEffect(() => {
    if (!open) return;
    void fetchAlerts();
    if (unreadBadgeEnabled && unreadThreadIds.length > 0) {
      void fetchThreadMetadata();
    }
  }, [open, fetchAlerts, fetchThreadMetadata, unreadBadgeEnabled, unreadThreadIds.length]);

  // Gom các cảnh báo đang tồn tại để tự dọn dismissedKey nếu cảnh báo hết rồi sau này tái phát.
  const activePersistentKeys = useMemo(() => {
    const keys = new Set<string>();
    if (gatewayStartupError) keys.add("alert:port_conflict::");
    for (const al of alerts) keys.add(alertKey(al));
    if (updateInfo?.updateAvailable && !updateInfo.ignored && updateInfo.latestVersion) {
      keys.add(`update:${updateInfo.latestVersion}`);
    }
    return keys;
  }, [alerts, gatewayStartupError, updateInfo]);

  useEffect(() => {
    setDismissedKeys((prev) => {
      if (prev.size === 0) return prev;
      let changed = false;
      const next = new Set<string>();
      for (const k of prev) {
        if (activePersistentKeys.has(k)) next.add(k);
        else changed = true;
      }
      return changed ? next : prev;
    });
  }, [activePersistentKeys]);

  const items = useMemo<NotiItem[]>(() => {
    const list: NotiItem[] = [];

    // 1. Cảnh báo startup / xung đột cổng
    if (gatewayStartupError) {
      const key = "alert:port_conflict::";
      if (!dismissedKeys.has(key)) {
        list.push({
          id: key,
          dismissKey: key,
          category: "alerts",
          severity: "danger",
          title: isVi ? "Xung đột cổng Gateway" : "Gateway port conflict",
          tag: isVi ? "Tổng quan" : "Overview",
          summary: gatewayStartupError,
          timestampMs: null,
          onNavigate: () => onOpenMonitor("overview"),
        });
      }
    }

    // 2. Cảnh báo Profile & Hệ thống từ DashboardSnapshot
    for (const al of alerts) {
      const key = alertKey(al);
      if (al.code === "port_conflict" && gatewayStartupError) continue;
      if (dismissedKeys.has(key)) continue;

      const isProfileAlert =
        al.code === "profile_signed_out" ||
        al.code === "profile_blocked_captcha" ||
        al.code === "profile_quota_exhausted";

      let title = al.message;
      let tag = isVi ? "Tổng quan" : "Overview";
      let summary = al.message;
      let severity: NotiSeverity = al.severity === "error" ? "danger" : "warning";
      let onNavigate = () => onOpenMonitor("overview");

      if (isProfileAlert) {
        const who = al.profileId
          ? `${providerDisplayName(al.provider)} · ${al.profileId}`
          : providerDisplayName(al.provider);
        tag = "Profiles";
        onNavigate = () => onOpenMonitor("profiles");
        if (al.code === "profile_signed_out") {
          title = isVi ? `${who} hết phiên` : `${who} signed out`;
          summary = isVi ? "Cần đăng nhập lại để sẵn sàng chạy" : "Sign in again to resume";
          severity = "danger";
        } else if (al.code === "profile_blocked_captcha") {
          title = isVi ? `${who} cần xác minh` : `${who} needs verification`;
          summary = isVi ? "Gặp kiểm tra bảo mật trên trình duyệt" : "Security challenge detected";
          severity = "danger";
        } else {
          title = isVi ? `${who} hết hạn mức` : `${who} quota exhausted`;
          summary = isVi ? "Tạm chuyển sang tài khoản dự phòng" : "Failing over to backup profile";
          severity = "warning";
        }
      } else if (al.code === "chrome_missing") {
        title = isVi ? "Thiếu trình duyệt Chromium" : "Chromium missing";
        tag = isVi ? "Trình duyệt" : "Browser";
        onNavigate = () => onOpenSettings("browser");
      } else if (al.code === "codex_disconnected") {
        title = isVi ? "Codex CLI chưa kết nối" : "Codex CLI disconnected";
        tag = isVi ? "Tích hợp" : "Integrations";
        onNavigate = () => onOpenSettings("integrations");
      } else if (al.code === "high_cache") {
        title = isVi ? "Bộ nhớ đệm Chromium lớn" : "High Chromium cache";
        tag = isVi ? "Tổng quan" : "Overview";
        severity = "warning";
      } else if (al.code === "zombie_detected") {
        title = isVi ? "Phát hiện tiến trình thừa" : "Zombie process detected";
        tag = isVi ? "Tổng quan" : "Overview";
        severity = "warning";
      }

      list.push({
        id: key,
        dismissKey: key,
        category: "alerts",
        severity,
        title,
        tag,
        summary,
        timestampMs: null,
        onNavigate,
      });
    }

    // 3. Tin nhắn / kết quả Cron chưa đọc
    if (unreadBadgeEnabled) {
      const sortedThreads = [...unreadThreadIds].sort((a, b) => {
        const ta = threadMeta[a]?.updatedAtMs ?? 0;
        const tb = threadMeta[b]?.updatedAtMs ?? 0;
        return tb - ta;
      });
      for (const tid of sortedThreads) {
        const meta = threadMeta[tid];
        const isCron = meta?.source === "cron" || tid.startsWith("assistant:cron:");
        const rawTitle = meta?.title?.trim();
        list.push({
          id: `thread:${tid}`,
          category: "messages",
          severity: "info",
          title:
            rawTitle ||
            (isCron
              ? isVi
                ? "Lịch chạy hoàn tất"
                : "Schedule finished"
              : isVi
                ? "Phản hồi mới"
                : "New reply"),
          tag: isCron ? "Cron" : "Chat",
          summary: isCron
            ? isVi
              ? "Nhấn để xem kết quả lịch chạy"
              : "Click to view schedule result"
            : isVi
              ? "Nhấn để mở hội thoại"
              : "Click to open conversation",
          timestampMs: meta?.updatedAtMs ?? null,
          threadId: tid,
          onNavigate: () => onOpenChatThread(tid),
        });
      }
    }

    // 4. Bản cập nhật phần mềm mới
    if (updateInfo?.updateAvailable && !updateInfo.ignored && updateInfo.latestVersion) {
      const key = `update:${updateInfo.latestVersion}`;
      if (!dismissedKeys.has(key)) {
        list.push({
          id: key,
          dismissKey: key,
          category: "alerts",
          severity: "info",
          title: isVi
            ? `Có bản cập nhật v${updateInfo.latestVersion}`
            : `Update v${updateInfo.latestVersion} available`,
          tag: isVi ? "Cập nhật" : "Updates",
          summary: isVi
            ? `Đang dùng v${updateInfo.currentVersion} · Nhấn để xem`
            : `Current v${updateInfo.currentVersion} · Click to view`,
          timestampMs: updateInfo.checkedAtMs || null,
          onNavigate: () => onOpenSettings("updates"),
        });
      }
    }

    // Sắp xếp: danger -> warning -> info, sau đó theo thời gian mới nhất.
    const sevRank: Record<NotiSeverity, number> = { danger: 0, warning: 1, info: 2 };
    list.sort((a, b) => {
      const sr = sevRank[a.severity] - sevRank[b.severity];
      if (sr !== 0) return sr;
      return (b.timestampMs ?? 0) - (a.timestampMs ?? 0);
    });
    return list;
  }, [
    alerts,
    dismissedKeys,
    gatewayStartupError,
    isVi,
    onOpenChatThread,
    onOpenMonitor,
    onOpenSettings,
    threadMeta,
    unreadBadgeEnabled,
    unreadThreadIds,
    updateInfo,
  ]);

  const msgCount = useMemo(() => items.filter((i) => i.category === "messages").length, [items]);
  const alertCount = useMemo(() => items.filter((i) => i.category === "alerts").length, [items]);
  const hasBothGroups = msgCount > 0 && alertCount > 0;

  useEffect(() => {
    if (!hasBothGroups && filter !== "all") {
      setFilter("all");
    }
  }, [hasBothGroups, filter]);

  // Rung nhẹ 1 nhịp khi có thông báo mới tăng thêm.
  useEffect(() => {
    if (prevCountRef.current !== null && items.length > prevCountRef.current) {
      setRinging(false);
      const raf = window.requestAnimationFrame(() => {
        setRinging(true);
        if (ringTimerRef.current) window.clearTimeout(ringTimerRef.current);
        ringTimerRef.current = window.setTimeout(() => setRinging(false), 620);
      });
      prevCountRef.current = items.length;
      return () => window.cancelAnimationFrame(raf);
    }
    prevCountRef.current = items.length;
    if (items.length === 0 && open) {
      setOpen(false);
    }
    return undefined;
  }, [items.length, open]);

  useEffect(() => {
    return () => {
      if (ringTimerRef.current) window.clearTimeout(ringTimerRef.current);
    };
  }, []);

  const highestSeverity: NotiSeverity = useMemo(() => {
    if (items.some((i) => i.severity === "danger")) return "danger";
    if (items.some((i) => i.severity === "warning")) return "warning";
    return "info";
  }, [items]);

  const repositionPopover = useCallback(() => {
    const anchor = btnRef.current;
    if (!anchor) return;
    const rect = anchor.getBoundingClientRect();
    const width = Math.min(POPOVER_WIDTH, Math.max(240, window.innerWidth - VIEWPORT_PAD * 2));
    const left = Math.min(
      Math.max(VIEWPORT_PAD, rect.right - width),
      window.innerWidth - width - VIEWPORT_PAD,
    );
    const top = Math.min(rect.bottom + 6, Math.max(VIEWPORT_PAD, window.innerHeight - 120));
    const maxHeight = Math.min(360, Math.max(160, window.innerHeight - top - VIEWPORT_PAD));
    setPos({ top, left, maxHeight });
  }, []);

  useLayoutEffect(() => {
    if (!open) return;
    repositionPopover();
  }, [open, repositionPopover, items.length]);

  useEffect(() => {
    if (!open) return;
    const onDocClick = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (popRef.current?.contains(target) || btnRef.current?.contains(target)) return;
      setOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    const onResize = () => repositionPopover();
    document.addEventListener("mousedown", onDocClick);
    document.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", onResize);
    return () => {
      document.removeEventListener("mousedown", onDocClick);
      document.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", onResize);
    };
  }, [open, repositionPopover]);

  const handleDismiss = async (item: NotiItem) => {
    if (item.threadId) {
      const next = await markThreadRead(item.threadId);
      if (Array.isArray(next)) onUnreadSync(next);
      return;
    }
    if (item.dismissKey) {
      setDismissedKeys((prev) => {
        const next = new Set(prev);
        next.add(item.dismissKey!);
        return next;
      });
    }
  };

  const handleMarkAllRead = async () => {
    if (unreadThreadIds.length > 0) {
      const next = await markAllThreadsRead();
      if (Array.isArray(next)) onUnreadSync(next);
    }
    setDismissedKeys((prev) => {
      const next = new Set(prev);
      for (const item of items) {
        if (item.dismissKey) next.add(item.dismissKey);
      }
      return next;
    });
    setOpen(false);
  };

  const handleItemClick = async (item: NotiItem) => {
    setOpen(false);
    if (item.threadId) {
      void markThreadRead(item.threadId).then((next) => {
        if (Array.isArray(next)) onUnreadSync(next);
      });
    }
    item.onNavigate();
  };

  // Calm UI: không còn thông báo nào -> ẩn hẳn nút chuông khỏi thanh tiêu đề.
  if (items.length === 0) return null;

  const badgeLabel = items.length > 9 ? "9+" : String(items.length);
  const filteredItems = items.filter((i) => filter === "all" || i.category === filter);
  const nowMs = Date.now();

  const renderIcon = (item: NotiItem) => {
    if (item.category === "messages") {
      return <MessageSquare size={13} className="noti-item-icon is-info" aria-hidden="true" />;
    }
    if (item.severity === "danger") {
      return <AlertTriangle size={13} className="noti-item-icon is-danger" aria-hidden="true" />;
    }
    if (item.severity === "warning") {
      return <AlertCircle size={13} className="noti-item-icon is-warning" aria-hidden="true" />;
    }
    return <Download size={13} className="noti-item-icon is-update" aria-hidden="true" />;
  };

  return (
    <>
      <button
        ref={btnRef}
        type="button"
        className={`topbar-bell-btn sev-${highestSeverity} ${open ? "is-open" : ""} ${
          ringing ? "is-ringing" : ""
        }`}
        aria-label={isVi ? `Thông báo (${items.length})` : `Notifications (${items.length})`}
        aria-expanded={open}
        aria-haspopup="dialog"
        title={isVi ? `${items.length} thông báo` : `${items.length} notifications`}
        onClick={() => setOpen((v) => !v)}
        onContextMenu={(e) => e.preventDefault()}
      >
        <Bell size={14} aria-hidden="true" />
        <span className={`topbar-bell-badge mono sev-${highestSeverity}`} aria-hidden="true">
          {badgeLabel}
        </span>
      </button>

      {open &&
        createPortal(
          <div
            ref={popRef}
            className="noti-pop"
            role="dialog"
            aria-label={isVi ? "Thông báo" : "Notifications"}
            style={{
              top: `${pos.top}px`,
              left: `${pos.left}px`,
              width: `min(${POPOVER_WIDTH}px, calc(100vw - ${VIEWPORT_PAD * 2}px))`,
              maxHeight: `${pos.maxHeight}px`,
            }}
            onContextMenu={(e) => e.preventDefault()}
          >
            <div className="noti-pop-head">
              <div className="noti-pop-head-left">
                {hasBothGroups ? (
                  <>
                    <button
                      type="button"
                      className={`noti-pop-tab ${filter === "all" ? "active" : ""}`}
                      onClick={() => setFilter("all")}
                    >
                      <span>{isVi ? "Tất cả" : "All"}</span>
                      <span className="mono noti-pop-tab-count">{items.length}</span>
                    </button>
                    <button
                      type="button"
                      className={`noti-pop-tab ${filter === "messages" ? "active" : ""}`}
                      onClick={() => setFilter("messages")}
                    >
                      <span>{isVi ? "Tin" : "Chat"}</span>
                      <span className="mono noti-pop-tab-count">{msgCount}</span>
                    </button>
                    <button
                      type="button"
                      className={`noti-pop-tab ${filter === "alerts" ? "active" : ""}`}
                      onClick={() => setFilter("alerts")}
                    >
                      <span>{isVi ? "Lỗi" : "Alerts"}</span>
                      <span className="mono noti-pop-tab-count">{alertCount}</span>
                    </button>
                  </>
                ) : (
                  <span className="noti-pop-title">
                    {isVi ? "Thông báo" : "Notifications"}
                    <span className="mono noti-pop-title-count">{items.length}</span>
                  </span>
                )}
              </div>

              <div className="noti-pop-head-actions">
                <button
                  type="button"
                  className="noti-pop-icon-btn"
                  title={isVi ? "Đánh dấu đọc hết" : "Mark all read"}
                  aria-label={isVi ? "Đánh dấu đọc hết" : "Mark all read"}
                  onClick={() => void handleMarkAllRead()}
                >
                  <CheckCheck size={13} />
                </button>
                <button
                  type="button"
                  className="noti-pop-icon-btn"
                  title={isVi ? "Cài đặt thông báo" : "Notification settings"}
                  aria-label={isVi ? "Cài đặt thông báo" : "Notification settings"}
                  onClick={() => {
                    setOpen(false);
                    onOpenSettings("notifications");
                  }}
                >
                  <Settings size={12.5} />
                </button>
              </div>
            </div>

            <div className="noti-pop-list">
              {filteredItems.map((item) => {
                const age = formatCompactAge(item.timestampMs, nowMs, isVi);
                return (
                  <div
                    key={item.id}
                    role="button"
                    tabIndex={0}
                    className={`noti-item sev-${item.severity}`}
                    onClick={() => void handleItemClick(item)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        void handleItemClick(item);
                      }
                    }}
                  >
                    {renderIcon(item)}
                    <div className="noti-item-body">
                      <div className="noti-item-row1">
                        <span className="noti-item-title">{item.title}</span>
                        <span className="noti-item-meta-idle">
                          {age && <span className="mono noti-item-age">{age}</span>}
                          <span className={`noti-item-dot sev-${item.severity}`} aria-hidden="true" />
                        </span>
                        <span className="noti-item-meta-hover">
                          <ArrowRight size={11} className="noti-item-arrow" aria-hidden="true" />
                          <button
                            type="button"
                            className="noti-item-dismiss"
                            title={isVi ? "Bỏ qua" : "Dismiss"}
                            aria-label={isVi ? "Bỏ qua thông báo" : "Dismiss notification"}
                            onClick={(e) => {
                              e.stopPropagation();
                              void handleDismiss(item);
                            }}
                          >
                            <X size={11} />
                          </button>
                        </span>
                      </div>
                      <div className="noti-item-row2">
                        <span className="noti-item-tag">{item.tag}</span>
                        <span aria-hidden="true"> · </span>
                        <span>{item.summary}</span>
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
