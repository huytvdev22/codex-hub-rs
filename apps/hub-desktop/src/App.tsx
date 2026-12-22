import { useCallback, useEffect, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  Bot,
  Globe,
  Layers,
  LayoutDashboard,
  MessageSquare,
  PanelLeftClose,
  PanelLeftOpen,
  Puzzle,
  ServerCog,
  Settings,
  X,
} from "lucide-react";
import { OnboardingModal } from "./components/OnboardingModal";
import { getApiBaseUrl, getGatewayInfo, HealthzResponse, hubApi, UiState } from "./lib/api";
import { I18nProvider, Lang, useI18n } from "./lib/i18n";
import { AssistantPage } from "./pages/AssistantPage";
import { ChatPage } from "./pages/ChatPage";
import { AppRoute, DashboardPage } from "./pages/DashboardPage";
import { EcosystemPage } from "./pages/EcosystemPage";
import { ModelsPage } from "./pages/ModelsPage";
import { MonitoringPage } from "./pages/MonitoringPage";
import { SettingsPage } from "./pages/SettingsPage";
import { SetupPage } from "./pages/SetupPage";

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
  const [route, setRoute] = useState<Route>("dashboard");
  const [monitoringDeepLink, setMonitoringDeepLink] = useState<{
    tab: "usage" | "performance" | "diagnostics";
    diagId?: string;
  } | null>(null);
  const consumeDeepLink = useCallback(() => setMonitoringDeepLink(null), []);
  const openDiagnosticFromDashboard = useCallback((rpId: string) => {
    setMonitoringDeepLink({ tab: "diagnostics", diagId: rpId });
    setRoute("monitoring");
  }, []);
  const [chatDeepLinkThreadId, setChatDeepLinkThreadId] = useState<string | null>(null);
  const [assistantDeepLinkTab, setAssistantDeepLinkTab] = useState<
    "memory" | "schedules" | "settings" | null
  >(null);
  const consumeChatDeepLink = useCallback(() => setChatDeepLinkThreadId(null), []);
  const consumeAssistantDeepLink = useCallback(() => setAssistantDeepLinkTab(null), []);
  const openChatThread = useCallback((threadId: string) => {
    setChatDeepLinkThreadId(threadId);
    setRoute("chat");
  }, []);
  const openAssistantTab = useCallback((tab: "memory" | "schedules" | "settings") => {
    setAssistantDeepLinkTab(tab);
    setRoute("assistant");
  }, []);
  const [health, setHealth] = useState<HealthzResponse | null>(null);
  const [baseUrl, setBaseUrl] = useState("http://127.0.0.1:17841");
  const [startupError, setStartupError] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const [uiState, setUiState] = useState<UiState>(loadLocalUiState);
  const [remoteUiLoaded, setRemoteUiLoaded] = useState(false);
  const saveTimerRef = useRef<number | null>(null);
  const draggingRef = useRef(false);
  const userMutatedUiRef = useRef(false);
  const [isResizingSidebar, setIsResizingSidebar] = useState(false);

  const persistUiState = useCallback((next: UiState, immediate = false) => {
    userMutatedUiRef.current = true;
    setUiState(next);
    try {
      window.localStorage.setItem(LS_KEY, JSON.stringify(next));
    } catch {
      // Bỏ qua lỗi quota.
    }
    const writeRemote = () => {
      void hubApi.saveUiState(next).catch(() => undefined);
    };
    if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
    if (immediate) writeRemote();
    else saveTimerRef.current = window.setTimeout(writeRemote, 300);
  }, []);

  const updateUiState = useCallback(
    (updater: (curr: UiState) => UiState, immediate = false) => {
      userMutatedUiRef.current = true;
      setUiState((curr) => {
        const next = updater(curr);
        try {
          window.localStorage.setItem(LS_KEY, JSON.stringify(next));
        } catch {
          // Bỏ qua lỗi quota.
        }
        const writeRemote = () => {
          void hubApi.saveUiState(next).catch(() => undefined);
        };
        if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
        if (immediate) writeRemote();
        else saveTimerRef.current = window.setTimeout(writeRemote, 300);
        return next;
      });
    },
    [],
  );

  const isErrorToast =
    toast !== null && /^(lỗi|error|không)\b/i.test(toast.trim());

  const notify = useCallback((msg: string) => {
    setToast(msg);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    const timeoutMs = /^(lỗi|error|không)\b/i.test(msg.trim()) ? 8000 : 4500;
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, timeoutMs);
  }, []);

  // Tự động xóa toast ngay khi chuyển tab trong sidebar.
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
        // Không ghi đè nếu người dùng đã tự thao tác sidebar/ngôn ngữ trước khi API trả về.
        if (!userMutatedUiRef.current) {
          setUiState(normalized);
          setLang(normalized.language);
          try {
            window.localStorage.setItem(LS_KEY, JSON.stringify(normalized));
          } catch {
            // Bỏ qua.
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

  useEffect(() => {
    const onMove = (e: MouseEvent) => {
      if (!draggingRef.current) return;
      const w = Math.min(420, Math.max(240, Math.round(e.clientX)));
      setUiState((curr) => ({ ...curr, sidebarWidth: w, sidebarOpen: true }));
    };
    const onUp = () => {
      if (!draggingRef.current) return;
      draggingRef.current = false;
      setIsResizingSidebar(false);
      updateUiState((curr) => curr, false);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
  }, [updateUiState]);

  // Phím tắt Cmd/Ctrl + B bật/tắt nhanh Side Menu.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "b") {
        e.preventDefault();
        updateUiState((curr) => ({ ...curr, sidebarOpen: !curr.sidebarOpen }), true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [updateUiState]);

  const handleLangChange = (nextLang: Lang) => {
    setLang(nextLang);
    persistUiState({ ...uiState, language: nextLang }, true);
  };

  const titleKey =
    route === "dashboard"
      ? "title.dashboard"
      : route === "chat"
        ? "title.chat"
        : route === "setup"
          ? "title.setup"
          : route === "models"
            ? "title.models"
            : route === "monitoring"
              ? "title.monitoring"
              : route === "ecosystem"
                ? "title.ecosystem"
                : route === "assistant"
                  ? "title.assistant"
                  : "title.settings";

  return (
    <div
      className={`app-shell ${uiState.sidebarOpen ? "" : "sidebar-collapsed"} ${
        isResizingSidebar ? "resizing" : ""
      }`}
      style={
        uiState.sidebarOpen
          ? ({ ["--sidebar-width" as string]: `${uiState.sidebarWidth}px` } as React.CSSProperties)
          : undefined
      }
    >
      <aside className="sidebar" aria-hidden={!uiState.sidebarOpen}>
        <div className="brand">
          <div className="brand-mark">CH</div>
          <div>
            <div className="brand-title">Codex Hub</div>
            <div className="brand-sub">{t("app.subtitle")}</div>
          </div>
        </div>

        <nav className="nav-list">
          <button
            className={`nav-item ${route === "dashboard" ? "active" : ""}`}
            onClick={() => setRoute("dashboard")}
          >
            <LayoutDashboard size={16} /> {t("nav.dashboard")}
          </button>
          <button
            className={`nav-item ${route === "chat" ? "active" : ""}`}
            onClick={() => setRoute("chat")}
          >
            <MessageSquare size={16} /> {t("nav.chat")}
          </button>
          <button
            className={`nav-item ${route === "setup" ? "active" : ""}`}
            onClick={() => setRoute("setup")}
          >
            <ServerCog size={16} /> {t("nav.setup")}
          </button>
          <button
            className={`nav-item ${route === "models" ? "active" : ""}`}
            onClick={() => setRoute("models")}
          >
            <Layers size={16} /> {t("nav.models")}
          </button>
          <button
            className={`nav-item ${route === "monitoring" ? "active" : ""}`}
            onClick={() => setRoute("monitoring")}
          >
            <Activity size={16} /> {t("nav.monitoring")}
          </button>
          <button
            className={`nav-item ${route === "ecosystem" ? "active" : ""}`}
            onClick={() => setRoute("ecosystem")}
          >
            <Puzzle size={16} /> {t("nav.ecosystem")}
          </button>
          <button
            className={`nav-item ${route === "assistant" ? "active" : ""}`}
            onClick={() => setRoute("assistant")}
          >
            <Bot size={16} /> {t("nav.assistant")}
          </button>
          <button
            className={`nav-item ${route === "settings" ? "active" : ""}`}
            onClick={() => setRoute("settings")}
          >
            <Settings size={16} /> {t("nav.settings")}
          </button>
        </nav>

        <div className="sidebar-footer">
          <div className="between">
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              {t("gateway.label")}
            </span>
            <span
              className={`badge ${
                startupError ? "error" : health ? (health.draining ? "cooldown" : "ready") : "error"
              }`}
            >
              {startupError
                ? t("gateway.portConflict")
                : health
                  ? health.draining
                    ? t("gateway.draining")
                    : t("gateway.running")
                  : t("gateway.offline")}
            </span>
          </div>
          <div className="mono" style={{ color: "var(--color-text-tertiary)" }}>
            {baseUrl}
          </div>
        </div>

        <div
          className="sidebar-resizer"
          title="Drag to resize sidebar (240px–420px)"
          onMouseDown={() => {
            draggingRef.current = true;
            setIsResizingSidebar(true);
          }}
        />
      </aside>

      <main className="main-area">
        <header className="titlebar">
          <div className="row" style={{ gap: 10 }}>
            <button
              className="btn"
              style={{ height: 28, padding: "0 8px" }}
              title={`${t("sidebar.toggle")} (⌘B / Ctrl+B)`}
              onClick={() =>
                updateUiState((curr) => ({ ...curr, sidebarOpen: !curr.sidebarOpen }), true)
              }
            >
              {uiState.sidebarOpen ? <PanelLeftClose size={14} /> : <PanelLeftOpen size={14} />}
            </button>
            <div style={{ fontSize: 13, color: "var(--color-text-secondary)" }}>{t(titleKey)}</div>
          </div>
          <div className="row" style={{ gap: 8 }}>
            <span className="mono">v{health?.version ?? "1.6.0"}</span>
            <button
              className="btn"
              style={{ height: 28, padding: "0 8px", fontSize: 12 }}
              onClick={() => handleLangChange(lang === "vi" ? "en" : "vi")}
              title="Switch language VI/EN"
            >
              <Globe size={13} /> {lang.toUpperCase()}
            </button>
          </div>
        </header>

        {startupError && (
          <div
            style={{
              background: "rgba(239, 68, 68, 0.16)",
              borderBottom: "1px solid rgba(239, 68, 68, 0.45)",
              color: "#fecaca",
              padding: "10px 18px",
              fontSize: 13,
              display: "flex",
              alignItems: "center",
              gap: 10,
            }}
          >
            <AlertTriangle size={16} />
            <span>{startupError}</span>
          </div>
        )}

        <div className={`page-scroll ${route === "chat" ? "page-scroll-chat" : ""}`}>
          {route === "dashboard" && (
            <DashboardPage
              notify={notify}
              gatewayStartupError={startupError}
              onNavigate={setRoute}
              onOpenDiagnostic={openDiagnosticFromDashboard}
            />
          )}
          {route === "chat" && (
            <ChatPage
              initialThreadId={chatDeepLinkThreadId}
              onConsumeInitialThread={consumeChatDeepLink}
              onNavigateAssistantTab={openAssistantTab}
              notify={notify}
            />
          )}
          {route === "setup" && (
            <SetupPage notify={notify} gatewayStartupError={startupError} />
          )}
          {route === "models" && <ModelsPage notify={notify} />}
          {route === "monitoring" && (
            <MonitoringPage
              notify={notify}
              deepLink={monitoringDeepLink}
              onConsumeDeepLink={consumeDeepLink}
            />
          )}
          {route === "ecosystem" && <EcosystemPage notify={notify} />}
          {route === "assistant" && (
            <AssistantPage
              initialTab={assistantDeepLinkTab}
              onConsumeInitialTab={consumeAssistantDeepLink}
              onOpenChatThread={openChatThread}
              notify={notify}
            />
          )}
          {route === "settings" && (
            <SettingsPage
              notify={notify}
              uiState={uiState}
              onChangeUiState={(next) => {
                setLang(next.language);
                persistUiState(next, true);
              }}
              onReopenOnboarding={() =>
                persistUiState({ ...uiState, onboardingCompleted: false }, true)
              }
            />
          )}
        </div>
      </main>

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
