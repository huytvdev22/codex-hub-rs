import { createContext, createElement, ReactNode, useContext, useMemo } from "react";

export type Lang = "vi" | "en";

const MESSAGES = {
  vi: {
    "app.subtitle": "Trung tâm điều khiển Rust gốc",
    "nav.setup": "Setup",
    "nav.models": "Models",
    "nav.monitoring": "Monitoring",
    "nav.ecosystem": "Ecosystem",
    "nav.assistant": "Assistant",
    "nav.settings": "Settings",
    "title.setup": "Setup · Multi-Profile Browser Host",
    "title.models": "Models · Danh mục & Ghi đè",
    "title.monitoring": "Monitoring · Usage · Performance · Diagnostics",
    "title.ecosystem": "Ecosystem · MCP · Cá nhân hóa · Skills",
    "title.assistant": "Assistant · Ghép nối Telegram · Audit",
    "title.settings": "Settings · Tài nguyên thấp, OS & Cập nhật",
    "common.refresh": "Làm mới",
    "common.save": "Lưu cấu hình",
    "common.cancel": "Hủy",
    "common.skip": "Bỏ qua",
    "common.finish": "Hoàn tất",
    "common.loading": "Đang tải...",
    "gateway.label": "Gateway",
    "gateway.running": "Đang chạy",
    "gateway.draining": "Đang xả",
    "gateway.offline": "Mất kết nối",
    "gateway.portConflict": "Trùng cổng",
    "sidebar.toggle": "Ẩn/hiện thanh bên",
    "setup.title": "Setup & Multi-Profile",
    "setup.desc":
      "Quản lý phiên trình duyệt cô lập (--user-data-dir riêng từng profile) và chế độ chạy kép HeadlessNew / Headed.",
    "setup.sessionDue": "Đến hạn làm mới phiên (48h)",
    "setup.snooze48h": "Nhắc sau 48h",
    "setup.signInAgain": "Đăng nhập lại",
    "models.title": "Models",
    "models.desc": "Danh mục model tự động phát hiện theo profile, ưu tiên <provider>/auto.",
    "monitoring.title": "Monitoring",
    "monitoring.desc":
      "Theo dõi Usage (Chat/Image/TTS), hạn mức, Performance sessions kèm CPU/RAM và chẩn đoán Raw vs Extracted (rp_...).",
    "monitoring.openTrace": "Mở file trace",
    "monitoring.processCpu": "Process CPU",
    "monitoring.systemCpu": "System CPU",
    "ecosystem.title": "Ecosystem",
    "ecosystem.desc": "Quản lý MCP Servers, Cá nhân hóa, Memory hint và Skills cục bộ.",
    "assistant.title": "Assistant & Telegram",
    "assistant.desc": "Trung tâm điều khiển trợ lý, ghép nối Telegram bằng mã TTL 10 phút và Audit.",
    "settings.title": "Settings",
    "settings.desc":
      "Cấu hình tài nguyên thấp, cờ thử nghiệm, ngôn ngữ, tự khởi động, cập nhật phần mềm và gateway cục bộ.",
    "settings.uiOsTitle": "Giao diện & Khởi chạy hệ điều hành",
    "settings.language": "Ngôn ngữ giao diện",
    "settings.autoStart": "Tự khởi động cùng hệ điều hành (autoStart)",
    "settings.autoStartDesc": "Cài đặt LaunchAgent / systemd --user / Task Scheduler cho gateway.",
    "settings.reopenOnboarding": "Mở lại Onboarding",
    "settings.updaterTitle": "Cập nhật phần mềm (GitHub Releases)",
    "settings.updaterChannel": "Kênh cập nhật",
    "settings.updaterAutoCheck": "Tự động kiểm tra cập nhật",
    "settings.updaterCheck": "Kiểm tra cập nhật",
    "settings.updaterIgnore": "Bỏ qua phiên bản này",
    "settings.updaterNoKey":
      "Lưu ý: Bản build hiện tại chưa gắn Tauri updater signing key nên chỉ kiểm tra phiên bản và cung cấp liên kết tải thủ công.",
    "onboarding.title": "Chào mừng đến với Codex Hub",
    "onboarding.desc": "Thiết lập nhanh 4 bước cơ bản trước khi bắt đầu sử dụng.",
    "onboarding.lang": "1. Chọn ngôn ngữ giao diện",
    "onboarding.browser": "2. Kiểm tra trình duyệt Chromium",
    "onboarding.browserOk": "Đã sẵn sàng",
    "onboarding.browserMissing": "Chưa tìm thấy Chrome/Edge/Brave/Chromium trên máy.",
    "onboarding.installCft": "Tải Chrome for Testing",
    "onboarding.options": "3. Khởi chạy & tiết kiệm tài nguyên",
    "onboarding.codex": "4. Gắn Codex CLI (1-click)",
    "onboarding.codexConnected": "Codex CLI đã kết nối tới Gateway.",
    "onboarding.codexConnectBtn": "Kết nối Codex CLI",
  },
  en: {
    "app.subtitle": "Native Rust Control Center",
    "nav.setup": "Setup",
    "nav.models": "Models",
    "nav.monitoring": "Monitoring",
    "nav.ecosystem": "Ecosystem",
    "nav.assistant": "Assistant",
    "nav.settings": "Settings",
    "title.setup": "Setup · Multi-Profile Browser Host",
    "title.models": "Models · Catalog & Overrides",
    "title.monitoring": "Monitoring · Usage · Performance · Diagnostics",
    "title.ecosystem": "Ecosystem · MCP · Personalization · Skills",
    "title.assistant": "Assistant · Telegram Pairing · Audit",
    "title.settings": "Settings · Low-Resource, OS & Updates",
    "common.refresh": "Refresh",
    "common.save": "Save settings",
    "common.cancel": "Cancel",
    "common.skip": "Skip",
    "common.finish": "Finish",
    "common.loading": "Loading...",
    "gateway.label": "Gateway",
    "gateway.running": "Running",
    "gateway.draining": "Draining",
    "gateway.offline": "Offline",
    "gateway.portConflict": "Port Conflict",
    "sidebar.toggle": "Toggle sidebar",
    "setup.title": "Setup & Multi-Profile",
    "setup.desc":
      "Manage isolated browser profiles (per-profile --user-data-dir) with dual HeadlessNew / Headed modes.",
    "setup.sessionDue": "Session refresh due (48h)",
    "setup.snooze48h": "Snooze 48h",
    "setup.signInAgain": "Sign in again",
    "models.title": "Models",
    "models.desc": "Auto-discovered per-profile models with <provider>/auto priority.",
    "monitoring.title": "Monitoring",
    "monitoring.desc":
      "Track Usage (Chat/Image/TTS), quota limits, Performance sessions with CPU/RAM, and Raw vs Extracted diagnostics (rp_...).",
    "monitoring.openTrace": "Open trace file",
    "monitoring.processCpu": "Process CPU",
    "monitoring.systemCpu": "System CPU",
    "ecosystem.title": "Ecosystem",
    "ecosystem.desc": "Manage MCP Servers, Personalization, Memory hint, and local Skills.",
    "assistant.title": "Assistant & Telegram",
    "assistant.desc": "Assistant control center, 10-min TTL Telegram pairing, and Audit logs.",
    "settings.title": "Settings",
    "settings.desc":
      "Configure low-resource mode, experimental flags, language, OS auto-start, updates, and local gateway.",
    "settings.uiOsTitle": "Interface & OS Startup",
    "settings.language": "Interface language",
    "settings.autoStart": "Launch at OS login (autoStart)",
    "settings.autoStartDesc": "Install LaunchAgent / systemd --user / Task Scheduler for gateway.",
    "settings.reopenOnboarding": "Reopen Onboarding",
    "settings.updaterTitle": "Software Updates (GitHub Releases)",
    "settings.updaterChannel": "Release channel",
    "settings.updaterAutoCheck": "Automatically check for updates",
    "settings.updaterCheck": "Check for updates",
    "settings.updaterIgnore": "Ignore this version",
    "settings.updaterNoKey":
      "Note: This build has no Tauri updater signing key configured, so it only checks releases and shows a manual download link.",
    "onboarding.title": "Welcome to Codex Hub",
    "onboarding.desc": "Quick 4-step setup before you start.",
    "onboarding.lang": "1. Choose interface language",
    "onboarding.browser": "2. Browser check",
    "onboarding.browserOk": "Ready",
    "onboarding.browserMissing": "No Chrome/Edge/Brave/Chromium found on this machine.",
    "onboarding.installCft": "Download Chrome for Testing",
    "onboarding.options": "3. Startup & resource mode",
    "onboarding.codex": "4. Connect Codex CLI (1-click)",
    "onboarding.codexConnected": "Codex CLI is connected to the Gateway.",
    "onboarding.codexConnectBtn": "Connect Codex CLI",
  },
} as const;

export type MessageKey = keyof (typeof MESSAGES)["vi"];

interface I18nValue {
  lang: Lang;
  setLang: (lang: Lang) => void;
  t: (key: MessageKey) => string;
}

const I18nContext = createContext<I18nValue>({
  lang: "vi",
  setLang: () => undefined,
  t: (key) => MESSAGES.vi[key],
});

export function I18nProvider({
  lang,
  setLang,
  children,
}: {
  lang: Lang;
  setLang: (lang: Lang) => void;
  children: ReactNode;
}) {
  const value = useMemo<I18nValue>(
    () => ({
      lang,
      setLang,
      t: (key) => MESSAGES[lang][key] ?? MESSAGES.vi[key] ?? key,
    }),
    [lang, setLang],
  );
  return createElement(I18nContext.Provider, { value }, children);
}

export function useI18n() {
  return useContext(I18nContext);
}
