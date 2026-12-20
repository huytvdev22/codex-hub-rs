import { useEffect, useState } from "react";
import {
  Activity,
  AlertTriangle,
  Bot,
  Layers,
  Puzzle,
  ServerCog,
  Settings,
} from "lucide-react";
import { getApiBaseUrl, getGatewayInfo, HealthzResponse, hubApi } from "./lib/api";
import { AssistantPage } from "./pages/AssistantPage";
import { EcosystemPage } from "./pages/EcosystemPage";
import { ModelsPage } from "./pages/ModelsPage";
import { MonitoringPage } from "./pages/MonitoringPage";
import { SettingsPage } from "./pages/SettingsPage";
import { SetupPage } from "./pages/SetupPage";

type Route = "setup" | "models" | "monitoring" | "ecosystem" | "assistant" | "settings";

export function App() {
  const [route, setRoute] = useState<Route>("setup");
  const [health, setHealth] = useState<HealthzResponse | null>(null);
  const [baseUrl, setBaseUrl] = useState("http://127.0.0.1:17841");
  const [startupError, setStartupError] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);

  const notify = (msg: string) => {
    setToast(msg);
    window.setTimeout(() => {
      setToast((curr) => (curr === msg ? null : curr));
    }, 3500);
  };

  useEffect(() => {
    void getApiBaseUrl().then(setBaseUrl);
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
    const id = window.setInterval(() => void tick(), 4000);
    return () => window.clearInterval(id);
  }, []);

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <div className="brand-mark">CH</div>
          <div>
            <div className="brand-title">Codex Hub</div>
            <div className="brand-sub">Native Rust Control Center</div>
          </div>
        </div>

        <nav className="nav-list">
          <button
            className={`nav-item ${route === "setup" ? "active" : ""}`}
            onClick={() => setRoute("setup")}
          >
            <ServerCog size={16} /> Setup
          </button>
          <button
            className={`nav-item ${route === "models" ? "active" : ""}`}
            onClick={() => setRoute("models")}
          >
            <Layers size={16} /> Models
          </button>
          <button
            className={`nav-item ${route === "monitoring" ? "active" : ""}`}
            onClick={() => setRoute("monitoring")}
          >
            <Activity size={16} /> Monitoring
          </button>
          <button
            className={`nav-item ${route === "ecosystem" ? "active" : ""}`}
            onClick={() => setRoute("ecosystem")}
          >
            <Puzzle size={16} /> Ecosystem
          </button>
          <button
            className={`nav-item ${route === "assistant" ? "active" : ""}`}
            onClick={() => setRoute("assistant")}
          >
            <Bot size={16} /> Assistant
          </button>
          <button
            className={`nav-item ${route === "settings" ? "active" : ""}`}
            onClick={() => setRoute("settings")}
          >
            <Settings size={16} /> Settings
          </button>
        </nav>

        <div className="sidebar-footer">
          <div className="between">
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Gateway</span>
            <span
              className={`badge ${
                startupError ? "error" : health ? (health.draining ? "cooldown" : "ready") : "error"
              }`}
            >
              {startupError
                ? "Port Conflict"
                : health
                  ? health.draining
                    ? "Draining"
                    : "Running"
                  : "Offline"}
            </span>
          </div>
          <div className="mono" style={{ color: "var(--color-text-tertiary)" }}>
            {baseUrl}
          </div>
        </div>
      </aside>

      <main className="main-area">
        <header className="titlebar">
          <div style={{ fontSize: 13, color: "var(--color-text-secondary)" }}>
            {route === "setup"
              ? "Setup · Multi-Profile Browser Host"
              : route === "models"
                ? "Models · Catalog & Overrides"
                : route === "monitoring"
                  ? "Monitoring · Usage · Performance · Diagnostics"
                  : route === "ecosystem"
                    ? "Ecosystem · MCP · Personalization · Skills"
                    : route === "assistant"
                      ? "Assistant · Telegram Pairing · Audit"
                      : "Settings · Low-Resource & Advanced"}
          </div>
          {toast ? (
            <div className="toast">{toast}</div>
          ) : (
            <span className="mono">v{health?.version ?? "1.0.0"}</span>
          )}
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

        <div className="page-scroll">
          {route === "setup" && (
            <SetupPage notify={notify} gatewayStartupError={startupError} />
          )}
          {route === "models" && <ModelsPage notify={notify} />}
          {route === "monitoring" && <MonitoringPage notify={notify} />}
          {route === "ecosystem" && <EcosystemPage notify={notify} />}
          {route === "assistant" && <AssistantPage notify={notify} />}
          {route === "settings" && <SettingsPage notify={notify} />}
        </div>
      </main>
    </div>
  );
}

export default App;
