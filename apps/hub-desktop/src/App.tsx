import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Activity,
  AlertTriangle,
  CalendarClock,
  MessageSquare,
  Monitor,
  Moon,
  Settings,
  Sun,
  Users,
  X,
} from "lucide-react";
import { DesktopContextMenu } from "./components/DesktopContextMenu";
import { NotificationBell } from "./components/NotificationBell";
import { OnboardingModal } from "./components/OnboardingModal";
import { WindowControls } from "./components/WindowControls";
import {
  getApiBaseUrl,
  getGatewayInfo,
  getUnreadThreads,
  HealthzResponse,
  hubApi,
  NotificationSettings,
  openExternalUrl,
  setActiveChatContext,
  UiState,
  UiStateUpdatedRealtimeEvent,
} from "./lib/api";
import { I18nProvider, Lang, useI18n } from "./lib/i18n";
import {
  applyRemoteThemeAndAppearance,
  cycleThemeMode,
  loadAppearance,
  loadThemeMode,
  useThemeMode,
} from "./lib/theme";
import { AgentsPage, AgentsDeepLink } from "./pages/AgentsPage";
import { ChatPage } from "./pages/ChatPage";
import { CronPage } from "./pages/CronPage";
import type { AppRoute } from "./pages/DashboardPage";
import { MonitorPage, MonitorTab } from "./pages/MonitorPage";
import { SettingsPage, SettingsSectionId } from "./pages/SettingsPage";

type Route = AppRoute;

const LS_KEY = "codex_hub_ui_state_v1";

function loadLocalUiState(): UiState {
  try {
    const raw = window.localStorage.getItem(LS_KEY);
    if (raw) {
      const p = JSON.parse(raw) as Partial<UiState>;
      return {
        language: p.language === "en" ? "en" : "vi",
        onboardingCompleted: Boolean(p.onboardingCompleted),
        sidebarOpen: p.sidebarOpen !== false,
        sidebarWidth: Math.min(420, Math.max(240, Number(p.sidebarWidth) || 248)),
        autoStart: Boolean(p.autoStart),
      };
    }
  } catch {
    // Bỏ qua lỗi localStorage.
  }
  return {
    language: "vi",
    onboardingCompleted: true,
    sidebarOpen: true,
    sidebarWidth: 248,
    autoStart: false,
  };
}

function AppShell() {
  const { lang, setLang, t } = useI18n();
  const { themeMode, setThemeMode } = useThemeMode();
  // Mặc định mở thẳng Chat theo chuẩn Cherry Studio V2.
  const [route, setRoute] = useState<Route>("chat");
  const [monitoringDeepLink, setMonitoringDeepLink] = useState<{
    tab: MonitorTab;
    diagId?: string;
  } | null>(null);
  const consumeDeepLink = useCallback(() => setMonitoringDeepLink(null), []);
  const [settingsDeepLink, setSettingsDeepLink] = useState<SettingsSectionId | null>(null);
  const consumeSettingsDeepLink = useCallback(() => setSettingsDeepLink(null), []);
  const openSettingsSection = useCallback((section: SettingsSectionId) => {
    setSettingsDeepLink(section);
    setRoute("settings");
  }, []);
  const [chatBusy, setChatBusy] = useState(false);
  const [activeChatThreadId, setActiveChatThreadId] = useState<string | null>(null);
  const [unreadThreadIds, setUnreadThreadIds] = useState<string[]>([]);
  const [unreadBadgeEnabled, setUnreadBadgeEnabled] = useState(true);
  const routeRef = useRef<Route>(route);
  routeRef.current = route;
  const activeChatThreadIdRef = useRef<string | null>(activeChatThreadId);
  activeChatThreadIdRef.current = activeChatThreadId;
  const [chatDeepLinkThreadId, setChatDeepLinkThreadId] = useState<string | null>(null);
  const [chatDeepLinkAgentId, setChatDeepLinkAgentId] = useState<string | null>(null);
  const [agentsDeepLink, setAgentsDeepLink] = useState<AgentsDeepLink | null>(null);
  const consumeChatDeepLink = useCallback(() => setChatDeepLinkThreadId(null), []);
  const consumeChatAgentDeepLink = useCallback(() => setChatDeepLinkAgentId(null), []);
  const consumeAgentsDeepLink = useCallback(() => setAgentsDeepLink(null), []);
  const openChatThread = useCallback((threadId: string) => {
    setChatDeepLinkThreadId(threadId);
    setRoute("chat");
  }, []);
  const openChatWithAgent = useCallback((agentId: string) => {
    setChatDeepLinkAgentId(agentId);
    setRoute("chat");
  }, []);
  const openAssistantTab = useCallback(
    (tab: "agents" | "memory" | "schedules" | "settings") => {
      if (tab === "settings") {
        openSettingsSection("assistant");
        return;
      }
      if (tab === "schedules") {
        setRoute("cron");
        return;
      }
      if (tab === "memory") {
        setAgentsDeepLink({ subTab: "memory" });
        setRoute("agents");
        return;
      }
      setAgentsDeepLink({ subTab: "equip" });
      setRoute("agents");
    },
    [openSettingsSection],
  );

  const [health, setHealth] = useState<HealthzResponse | null>(null);
  const [baseUrl, setBaseUrl] = useState("http://127.0.0.1:17841");
  const [startupError, setStartupError] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const [uiState, setUiState] = useState<UiState>(loadLocalUiState);
  const uiStateRef = useRef(uiState);
  uiStateRef.current = uiState;
  const [remoteUiLoaded, setRemoteUiLoaded] = useState(false);
  const saveTimerRef = useRef<number | null>(null);
  const userMutatedUiRef = useRef(false);

  const buildRemoteUiPayload = (base: UiState): UiState => {
    const appearance = loadAppearance();
    return {
      language: base.language,
      onboardingCompleted: base.onboardingCompleted,
      sidebarOpen: base.sidebarOpen,
      sidebarWidth: base.sidebarWidth,
      autoStart: base.autoStart,
      themeMode: loadThemeMode(),
      accent: appearance.accent,
      surface: appearance.surface,
      font: appearance.font,
      fontScale: appearance.fontScale,
    };
  };

  const persistUiState = useCallback((next: UiState, immediate = false) => {
    userMutatedUiRef.current = true;
    const base: UiState = {
      language: next.language,
      onboardingCompleted: next.onboardingCompleted,
      sidebarOpen: next.sidebarOpen,
      sidebarWidth: next.sidebarWidth,
      autoStart: next.autoStart,
    };
    setUiState(base);
    try {
      window.localStorage.setItem(LS_KEY, JSON.stringify(base));
    } catch {
      // Bỏ qua lỗi quota.
    }
    const writeRemote = () => {
      void hubApi.saveUiState(buildRemoteUiPayload(base)).catch(() => undefined);
    };
    if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
    if (immediate) writeRemote();
    else saveTimerRef.current = window.setTimeout(writeRemote, 300);
  }, []);

  const isErrorToast = toast !== null && /^(lỗi|error|không)\b/i.test(toast.trim());

  const notify = useCallback((msg: string) => {
    setToast(msg);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    const timeoutMs = /^(lỗi|error|không)\b/i.test(msg.trim()) ? 8000 : 4500;
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, timeoutMs);
  }, []);

  useEffect(() => {
    if (toastTimerRef.current) {
      window.clearTimeout(toastTimerRef.current);
      toastTimerRef.current = null;
    }
    setToast(null);
  }, [route]);

  useEffect(() => {
    void getApiBaseUrl().then(setBaseUrl);
    void hubApi
      .getUiState()
      .then((remote) => {
        const normalized: UiState = {
          language: remote.language === "en" ? "en" : "vi",
          onboardingCompleted: Boolean(remote.onboardingCompleted),
          sidebarOpen: remote.sidebarOpen !== false,
          sidebarWidth: Math.min(420, Math.max(240, Number(remote.sidebarWidth) || 248)),
          autoStart: Boolean(remote.autoStart),
        };
        setRemoteUiLoaded(true);
        if (!userMutatedUiRef.current) {
          setUiState(normalized);
          setLang(normalized.language);
          try {
            window.localStorage.setItem(LS_KEY, JSON.stringify(normalized));
          } catch {
            // Bỏ qua.
          }
          const hasRemoteAppearance = Boolean(
            remote.themeMode ||
              remote.accent ||
              remote.surface ||
              remote.font ||
              remote.fontScale,
          );
          if (hasRemoteAppearance) {
            applyRemoteThemeAndAppearance({
              themeMode: remote.themeMode,
              accent: remote.accent,
              surface: remote.surface,
              font: remote.font,
              fontScale: remote.fontScale,
            });
          } else {
            // Lần đầu nâng cấp chưa có dữ liệu theme trên backend -> đẩy từ localStorage lên mà không ghi đè UI cũ.
            void hubApi.saveUiState(buildRemoteUiPayload(normalized)).catch(() => undefined);
          }
        }
      })
      .catch(() => {
        setRemoteUiLoaded(false);
      });

    const tick = async () => {
      const info = await getGatewayInfo();
      if (info?.baseUrl) setBaseUrl(info.baseUrl.replace(/\/+$/, ""));
      if (info?.startupError) {
        setStartupError(info.startupError);
        setHealth(null);
        return;
      }
      setStartupError(null);
      try {
        setHealth(await hubApi.healthz());
      } catch {
        setHealth(null);
      }
    };
    void tick();
    const id = window.setInterval(() => {
      if (document.hidden) return;
      void tick();
    }, 4000);
    return () => window.clearInterval(id);
  }, [setLang]);

  // Bắt mọi click vào thẻ <a href="http(s)://|mailto:"> để mở bằng trình duyệt mặc định ngoài Tauri WebView.
  useEffect(() => {
    const onDocumentClick = (e: MouseEvent) => {
      if (e.defaultPrevented || e.button !== 0) return;
      const target = e.target as HTMLElement | null;
      const anchor = target?.closest?.("a[href]") as HTMLAnchorElement | null;
      if (!anchor) return;
      const rawHref = anchor.getAttribute("href")?.trim() ?? "";
      if (!rawHref) return;
      const lower = rawHref.toLowerCase();
      if (
        lower.startsWith("https://") ||
        lower.startsWith("http://") ||
        lower.startsWith("mailto:")
      ) {
        e.preventDefault();
        void openExternalUrl(rawHref);
      }
    };
    document.addEventListener("click", onDocumentClick);
    return () => document.removeEventListener("click", onDocumentClick);
  }, []);

  // Phím tắt ⌘B / Ctrl+B bật/tắt Secondary Sidebar (ví dụ danh sách hội thoại trong Chat).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "b") {
        e.preventDefault();
        window.dispatchEvent(new CustomEvent("codex-hub:toggle-secondary-sidebar"));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Đồng bộ giao diện 2 chiều realtime: user đổi UI -> lưu backend; AI / hub_control đổi -> áp dụng ngay (0ms).
  useEffect(() => {
    const onUserAppearanceMutated = () => {
      if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
      void hubApi.saveUiState(buildRemoteUiPayload(uiStateRef.current)).catch(() => undefined);
    };
    const onRemoteUiStateUpdated = (ev: Event) => {
      const detail = (ev as CustomEvent<UiStateUpdatedRealtimeEvent>).detail;
      if (!detail) return;
      if (detail.themeMode || detail.accent || detail.surface || detail.font || detail.fontScale) {
        applyRemoteThemeAndAppearance({
          themeMode: detail.themeMode,
          accent: detail.accent,
          surface: detail.surface,
          font: detail.font,
          fontScale: detail.fontScale,
        });
      }
      const prev = uiStateRef.current;
      const nextLang: Lang =
        detail.language === "en" ? "en" : detail.language === "vi" ? "vi" : prev.language;
      const nextUi: UiState = {
        language: nextLang,
        onboardingCompleted: prev.onboardingCompleted,
        sidebarOpen: typeof detail.sidebarOpen === "boolean" ? detail.sidebarOpen : prev.sidebarOpen,
        sidebarWidth:
          typeof detail.sidebarWidth === "number"
            ? Math.min(420, Math.max(240, detail.sidebarWidth))
            : prev.sidebarWidth,
        autoStart: prev.autoStart,
      };
      if (nextLang !== prev.language) {
        setLang(nextLang);
      }
      setUiState(nextUi);
      try {
        window.localStorage.setItem(LS_KEY, JSON.stringify(nextUi));
      } catch {
        // Bỏ qua lỗi quota.
      }
    };
    window.addEventListener("codex-hub:user-appearance-mutated", onUserAppearanceMutated);
    window.addEventListener("codex-hub:ui-state-updated", onRemoteUiStateUpdated);
    return () => {
      window.removeEventListener("codex-hub:user-appearance-mutated", onUserAppearanceMutated);
      window.removeEventListener("codex-hub:ui-state-updated", onRemoteUiStateUpdated);
    };
  }, [setLang]);

  // Đồng bộ trạng thái unread threads từ tầng Rust + cờ unreadBadge từ HubConfig/SSE.
  useEffect(() => {
    let cancelled = false;
    void hubApi
      .getSettings()
      .then((s) => {
        if (!cancelled && typeof s.notifications?.unreadBadge === "boolean") {
          setUnreadBadgeEnabled(s.notifications.unreadBadge);
        }
      })
      .catch(() => undefined);
    void getUnreadThreads().then((ids) => {
      if (!cancelled && Array.isArray(ids)) {
        setUnreadThreadIds(ids);
      }
    });

    const onNotiCfg = (ev: Event) => {
      const detail = (ev as CustomEvent<NotificationSettings>).detail;
      if (detail && typeof detail.unreadBadge === "boolean") {
        setUnreadBadgeEnabled(detail.unreadBadge);
      }
    };
    window.addEventListener("codex-hub:notifications-updated", onNotiCfg);

    let unlisten: (() => void) | null = null;
    void listen<string[]>("notifications-unread-changed", (event) => {
      if (!cancelled && Array.isArray(event.payload)) {
        setUnreadThreadIds(event.payload);
      }
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);

    const onFocus = () => {
      void setActiveChatContext(routeRef.current, activeChatThreadIdRef.current, true).then(
        (ids) => {
          if (!cancelled && Array.isArray(ids)) setUnreadThreadIds(ids);
        },
      );
    };
    const onBlur = () => {
      void setActiveChatContext(routeRef.current, activeChatThreadIdRef.current, false);
    };
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);

    return () => {
      cancelled = true;
      window.removeEventListener("codex-hub:notifications-updated", onNotiCfg);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
      if (unlisten) unlisten();
    };
  }, []);

  useEffect(() => {
    void setActiveChatContext(route, activeChatThreadId, document.hasFocus()).then((ids) => {
      if (Array.isArray(ids)) setUnreadThreadIds(ids);
    });
  }, [route, activeChatThreadId]);

  const handleLangChange = (nextLang: Lang) => {
    setLang(nextLang);
    persistUiState({ ...uiState, language: nextLang }, true);
  };

  const isMac =
    typeof navigator !== "undefined" &&
    /Mac|iPhone|iPad/i.test(navigator.platform || navigator.userAgent);

  const gwBadgeClass = startupError
    ? "error"
    : health
      ? health.draining
        ? "cooldown"
        : "ready"
      : "error";
  const gwStatusText = startupError
    ? t("gateway.portConflict")
    : health
      ? health.draining
        ? t("gateway.draining")
        : t("gateway.running")
      : t("gateway.offline");

  const gwHealthy = !startupError && Boolean(health?.ok) && !health?.draining;
  const monitorActiveTurns = Math.max(health?.activeTurns ?? 0, health?.httpActiveTurns ?? 0);
  const monitorBusy = monitorActiveTurns > 0;

  const themeLabel =
    themeMode === "dark"
      ? t("theme.dark")
      : themeMode === "light"
        ? t("theme.light")
        : t("theme.system");

  const navItems: Array<{ id: Route; label: string; icon: React.ReactNode }> = [
    { id: "chat", label: t("nav.chat"), icon: <MessageSquare size={18} /> },
    { id: "agents", label: t("nav.agents"), icon: <Users size={18} /> },
    { id: "cron", label: t("nav.cron"), icon: <CalendarClock size={18} /> },
    { id: "monitor", label: t("nav.monitor"), icon: <Activity size={18} /> },
    { id: "settings", label: t("nav.settings"), icon: <Settings size={18} /> },
  ];

  const currentNavLabel =
    navItems.find((item) => item.id === route)?.label ?? "Codex Hub";

  return (
    <div className={`app-shell ${isMac ? "is-macos" : ""}`}>
      {/* Thanh tiêu đề duy nhất 38px (macOS Overlay / Windows Custom Controls, đồng bộ Light/Dark) */}
      <header className="window-topbar" data-tauri-drag-region>
        <div className="topbar-left" data-tauri-drag-region>
          <span className="topbar-brand-dot" aria-hidden="true">
            CH
          </span>
          <span className="topbar-app-name" data-tauri-drag-region>
            Codex Hub
          </span>
          <span className="topbar-sep" aria-hidden="true">
            /
          </span>
          <span className="topbar-page" data-tauri-drag-region>
            {currentNavLabel}
          </span>
        </div>
        <div className="topbar-drag-spacer" data-tauri-drag-region />
        <div className="topbar-right">
          <NotificationBell
            lang={lang}
            unreadThreadIds={unreadThreadIds}
            unreadBadgeEnabled={unreadBadgeEnabled}
            gatewayStartupError={startupError}
            onOpenChatThread={openChatThread}
            onOpenMonitor={(tab) => {
              setMonitoringDeepLink({ tab });
              setRoute("monitor");
            }}
            onOpenSettings={openSettingsSection}
            onUnreadSync={setUnreadThreadIds}
          />
          {gwHealthy ? (
            <button
              type="button"
              className="topbar-status-quiet"
              title={`${t("gateway.label")}: ${gwStatusText} · ${baseUrl}`}
              aria-label={`${t("gateway.label")}: ${gwStatusText}`}
              onClick={() => setRoute("monitor")}
            >
              <span className="topbar-health-dot" aria-hidden="true" />
              <span className="mono topbar-version">v{health?.version ?? "1.8.29"}</span>
            </button>
          ) : (
            <>
              <button
                type="button"
                className={`badge topbar-gw-badge ${gwBadgeClass}`}
                title={`${t("gateway.label")}: ${gwStatusText} · ${baseUrl}`}
                aria-label={`${t("gateway.label")}: ${gwStatusText}`}
                onClick={() => setRoute("monitor")}
              >
                <span className="dot-live" /> {gwStatusText}
              </button>
              <span className="mono topbar-version">v{health?.version ?? "1.8.29"}</span>
            </>
          )}
          {!isMac && <WindowControls lang={lang} />}
        </div>
      </header>

      <div className="app-body">
        {/* Left Icon Rail — 52px kiểu Cherry Studio V2 */}
        <aside className="icon-rail" aria-label="Main navigation">
          <nav className="rail-nav">
            {navItems.map((item) => (
              <button
                key={item.id}
                type="button"
                className={`rail-btn ${route === item.id ? "active" : ""}`}
                title={
                  item.id === "chat" && route !== "chat" && unreadBadgeEnabled && unreadThreadIds.length > 0
                    ? `${item.label} (${unreadThreadIds.length} ${t("settings.notifications.unread")})`
                    : item.id === "chat" && chatBusy
                      ? `${item.label} (${lang === "vi" ? "đang chạy" : "running"})`
                      : item.id === "monitor" && monitorBusy
                        ? `${item.label} (${monitorActiveTurns} ${lang === "vi" ? "luồng đang chạy" : "active turns"})`
                        : item.label
                }
                aria-label={item.label}
                aria-current={route === item.id ? "page" : undefined}
                onClick={() => setRoute(item.id)}
              >
                {item.icon}
                {item.id === "chat" &&
                route !== "chat" &&
                unreadBadgeEnabled &&
                unreadThreadIds.length > 0 ? (
                  <span className="rail-unread-pill" aria-hidden="true">
                    {unreadThreadIds.length > 9 ? "9+" : unreadThreadIds.length}
                  </span>
                ) : (item.id === "chat" && chatBusy) || (item.id === "monitor" && monitorBusy) ? (
                  <span className="rail-live-dot" aria-hidden="true" />
                ) : null}
              </button>
            ))}
          </nav>

          <div className="rail-footer">
            <button
              type="button"
              className="rail-btn"
              title={`${t("theme.toggle")}: ${themeLabel}`}
              aria-label={`${t("theme.toggle")}: ${themeLabel}`}
              onClick={() => setThemeMode(cycleThemeMode(themeMode))}
            >
              {themeMode === "dark" ? (
                <Moon size={16} />
              ) : themeMode === "light" ? (
                <Sun size={16} />
              ) : (
                <Monitor size={16} />
              )}
            </button>

            <button
              type="button"
              className="rail-btn rail-lang-btn mono"
              title="Switch language VI / EN"
              aria-label={lang.toUpperCase()}
              onClick={() => handleLangChange(lang === "vi" ? "en" : "vi")}
            >
              {lang.toUpperCase()}
            </button>
          </div>
        </aside>

        {/* Main Workspace */}
        <main className="main-area">
          {startupError && (
            <div className="startup-error-banner">
              <AlertTriangle size={16} />
              <span>{startupError}</span>
            </div>
          )}

          {/* Giữ ChatPage luôn mounted để không mất trạng thái live/SSE và tab Side Pane khi đổi menu. */}
          <div
            className={`chat-route-host ${route === "chat" ? "active" : "hidden"}`}
            aria-hidden={route !== "chat"}
          >
            <ChatPage
              isActive={route === "chat"}
              initialThreadId={chatDeepLinkThreadId}
              onConsumeInitialThread={consumeChatDeepLink}
              initialAgentId={chatDeepLinkAgentId}
              onConsumeInitialAgent={consumeChatAgentDeepLink}
              onNavigateAssistantTab={openAssistantTab}
              onOpenSettings={openSettingsSection}
              onBusyChange={setChatBusy}
              onActiveThreadChange={setActiveChatThreadId}
              unreadThreadIds={unreadBadgeEnabled ? unreadThreadIds : []}
              notify={notify}
            />
          </div>

          {route !== "chat" && (
            <div
              className={`page-scroll ${
                route === "settings" || route === "agents" || route === "cron"
                  ? "page-scroll-settings"
                  : ""
              }`}
            >
              {route === "agents" && (
                <AgentsPage
                  deepLink={agentsDeepLink}
                  onConsumeDeepLink={consumeAgentsDeepLink}
                  onOpenChatWithAgent={openChatWithAgent}
                  onOpenSettings={openSettingsSection}
                  notify={notify}
                />
              )}
              {route === "cron" && (
                <CronPage
                  onOpenCronThread={(scheduleId) => openChatThread(`assistant:cron:${scheduleId}`)}
                  notify={notify}
                />
              )}
              {route === "monitor" && (
                <MonitorPage
                  notify={notify}
                  gatewayStartupError={startupError}
                  deepLink={monitoringDeepLink}
                  onConsumeDeepLink={consumeDeepLink}
                  onNavigate={setRoute}
                  onOpenSettings={openSettingsSection}
                />
              )}
              {route === "settings" && (
                <SettingsPage
                  notify={notify}
                  uiState={uiState}
                  themeMode={themeMode}
                  initialSection={settingsDeepLink}
                  onConsumeInitialSection={consumeSettingsDeepLink}
                  gatewayStartupError={startupError}
                  onOpenChatThread={openChatThread}
                  onChangeThemeMode={setThemeMode}
                  onChangeUiState={(next) => {
                    setLang(next.language);
                    persistUiState(next, true);
                  }}
                  onReopenOnboarding={() =>
                    persistUiState({ ...uiState, onboardingCompleted: false }, true)
                  }
                  onNavigate={setRoute}
                />
              )}
            </div>
          )}
      </main>
      </div>

      {remoteUiLoaded && !uiState.onboardingCompleted && !startupError && (
        <OnboardingModal
          autoStart={uiState.autoStart}
          onChangeAutoStart={(next) => persistUiState({ ...uiState, autoStart: next }, true)}
          onChangeLang={handleLangChange}
          onComplete={() => persistUiState({ ...uiState, onboardingCompleted: true }, true)}
          notify={notify}
        />
      )}

      {toast && (
        <div
          className={`toast-floating ${isErrorToast ? "toast-error" : ""}`}
          role="status"
          aria-live="polite"
        >
          <span className="toast-text">{toast}</span>
          <button
            className="toast-close"
            onClick={() => setToast(null)}
            aria-label="Close"
            title="Close"
          >
            <X size={14} />
          </button>
        </div>
      )}
      <DesktopContextMenu isVi={lang === "vi"} notify={notify} />
    </div>
  );
}

export function App() {
  const [lang, setLang] = useState<Lang>(() => loadLocalUiState().language);
  return (
    <I18nProvider lang={lang} setLang={setLang}>
      <AppShell />
    </I18nProvider>
  );
}

export default App;
