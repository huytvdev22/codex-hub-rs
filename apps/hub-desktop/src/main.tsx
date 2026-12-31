import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/shell.css";
import "./styles/notifications.css";
import "./styles/components.css";
import "./styles/chat.css";
import "./styles/workspace.css";
import "./styles/syntax.css";
import "./styles/pages.css";
import "./styles/monitor.css";
import "./styles/assistant.css";
import "./styles/settings.css";
import { App } from "./App";
import { applyAppearance, applyThemeMode, loadAppearance, loadThemeMode } from "./lib/theme";

// Áp dụng Theme & Appearance trước khi render để tránh chớp màn hình (FOUC).
applyThemeMode(loadThemeMode());
applyAppearance(loadAppearance());

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
