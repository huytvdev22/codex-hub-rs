import { useCallback, useEffect, useState } from "react";

export type ThemeMode = "light" | "dark" | "system";
export type ResolvedTheme = "light" | "dark";
export type AccentColor = "emerald" | "blue" | "indigo" | "rose" | "amber" | "graphite";
export type SurfacePreset = "default" | "slate" | "warm";
export type FontPreset = "system" | "sans" | "mono";
export type FontScale = "compact" | "default" | "comfortable";

export interface AppearanceSettings {
  accent: AccentColor;
  surface: SurfacePreset;
  font: FontPreset;
  fontScale: FontScale;
}

export interface AccentPresetMeta {
  id: AccentColor;
  labelVi: string;
  labelEn: string;
  swatchLight: string;
  swatchDark: string;
}

export const ACCENT_PRESETS: AccentPresetMeta[] = [
  {
    id: "emerald",
    labelVi: "Xanh ngọc (Mặc định)",
    labelEn: "Emerald (Default)",
    swatchLight: "#1a8f5a",
    swatchDark: "#28b561",
  },
  {
    id: "blue",
    labelVi: "Xanh đại dương",
    labelEn: "Ocean Blue",
    swatchLight: "#0284c7",
    swatchDark: "#38bdf8",
  },
  {
    id: "indigo",
    labelVi: "Tím Indigo",
    labelEn: "Indigo",
    swatchLight: "#4f46e5",
    swatchDark: "#818cf8",
  },
  {
    id: "rose",
    labelVi: "Hồng Rose",
    labelEn: "Rose",
    swatchLight: "#e11d48",
    swatchDark: "#fb7185",
  },
  {
    id: "amber",
    labelVi: "Vàng hổ phách",
    labelEn: "Amber",
    swatchLight: "#d97706",
    swatchDark: "#fbbf24",
  },
  {
    id: "graphite",
    labelVi: "Trung tính (ChatGPT)",
    labelEn: "Graphite (ChatGPT)",
    swatchLight: "#27272a",
    swatchDark: "#e5e5e5",
  },
];

export const DEFAULT_APPEARANCE: AppearanceSettings = {
  accent: "emerald",
  surface: "default",
  font: "system",
  fontScale: "default",
};

const THEME_STORAGE_KEY = "codex_hub_theme_v2";
const APPEARANCE_STORAGE_KEY = "codex_hub_appearance_v1";

const VALID_ACCENTS = new Set<AccentColor>(["emerald", "blue", "indigo", "rose", "amber", "graphite"]);
const VALID_SURFACES = new Set<SurfacePreset>(["default", "slate", "warm"]);
const VALID_FONTS = new Set<FontPreset>(["system", "sans", "mono"]);
const VALID_SCALES = new Set<FontScale>(["compact", "default", "comfortable"]);

export function loadThemeMode(): ThemeMode {
  try {
    const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (raw === "light" || raw === "dark" || raw === "system") return raw;
  } catch {
    // Bỏ qua lỗi localStorage.
  }
  return "dark";
}

export function loadAppearance(): AppearanceSettings {
  try {
    const raw = window.localStorage.getItem(APPEARANCE_STORAGE_KEY);
    if (raw) {
      const p = JSON.parse(raw) as Partial<AppearanceSettings>;
      return {
        accent: p.accent && VALID_ACCENTS.has(p.accent) ? p.accent : DEFAULT_APPEARANCE.accent,
        surface:
          p.surface && VALID_SURFACES.has(p.surface) ? p.surface : DEFAULT_APPEARANCE.surface,
        font: p.font && VALID_FONTS.has(p.font) ? p.font : DEFAULT_APPEARANCE.font,
        fontScale:
          p.fontScale && VALID_SCALES.has(p.fontScale)
            ? p.fontScale
            : DEFAULT_APPEARANCE.fontScale,
      };
    }
  } catch {
    // Bỏ qua lỗi localStorage.
  }
  return { ...DEFAULT_APPEARANCE };
}

export function saveAppearance(next: AppearanceSettings): void {
  try {
    window.localStorage.setItem(APPEARANCE_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Bỏ qua lỗi quota.
  }
}

function parseSurfacePreset(raw?: string): SurfacePreset {
  if (raw && VALID_SURFACES.has(raw as SurfacePreset)) return raw as SurfacePreset;
  return "default";
}

export function resolveSurfaceBgHex(resolved: ResolvedTheme, surface: SurfacePreset): string {
  if (resolved === "dark") {
    if (surface === "slate") return "#0f141b";
    if (surface === "warm") return "#181512";
    return "#141414";
  }
  if (surface === "slate") return "#f7f9fc";
  if (surface === "warm") return "#faf7f2";
  return "#ffffff";
}

function syncNativeWindowAppearance(resolved: ResolvedTheme, surface: SurfacePreset): void {
  if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) return;
  const bgHex = resolveSurfaceBgHex(resolved, surface);
  void import("@tauri-apps/api/window")
    .then(({ getCurrentWindow }) => getCurrentWindow().setTheme(resolved))
    .catch(() => undefined);
  void import("@tauri-apps/api/webviewWindow")
    .then(({ getCurrentWebviewWindow }) => getCurrentWebviewWindow().setBackgroundColor(bgHex))
    .catch(() => undefined);
  void import("@tauri-apps/api/webview")
    .then(({ getCurrentWebview }) => getCurrentWebview().setBackgroundColor(bgHex))
    .catch(() => undefined);
}

export function applyAppearance(settings: AppearanceSettings): void {
  const root = document.documentElement;
  if (settings.accent === "emerald") delete root.dataset.accent;
  else root.dataset.accent = settings.accent;

  if (settings.surface === "default") delete root.dataset.surface;
  else root.dataset.surface = settings.surface;

  if (settings.font === "system") delete root.dataset.font;
  else root.dataset.font = settings.font;

  if (settings.fontScale === "default") delete root.dataset.fontScale;
  else root.dataset.fontScale = settings.fontScale;

  const resolved: ResolvedTheme =
    root.dataset.theme === "dark" || root.dataset.theme === "light"
      ? root.dataset.theme
      : resolveTheme(loadThemeMode());
  syncNativeWindowAppearance(resolved, settings.surface);
}

export function resolveTheme(mode: ThemeMode): ResolvedTheme {
  if (mode === "light" || mode === "dark") return mode;
  if (typeof window !== "undefined" && window.matchMedia) {
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return "dark";
}

export function applyThemeMode(mode: ThemeMode): ResolvedTheme {
  const resolved = resolveTheme(mode);
  const root = document.documentElement;
  // Tắt tạm CSS transition 1 frame khi đổi Dark <-> Light để tránh lệch màu chữ/nền thoáng qua.
  root.dataset.themeSwitching = "1";
  root.dataset.theme = resolved;
  root.style.colorScheme = resolved;
  const surface = root.dataset.surface
    ? parseSurfacePreset(root.dataset.surface)
    : loadAppearance().surface;
  syncNativeWindowAppearance(resolved, surface);
  if (typeof window !== "undefined") {
    window.requestAnimationFrame(() => {
      window.requestAnimationFrame(() => {
        delete root.dataset.themeSwitching;
      });
    });
  } else {
    delete root.dataset.themeSwitching;
  }
  return resolved;
}

export function cycleThemeMode(mode: ThemeMode): ThemeMode {
  if (mode === "dark") return "light";
  if (mode === "light") return "system";
  return "dark";
}

export function applyRemoteThemeAndAppearance(payload: {
  themeMode?: string;
  accent?: string;
  surface?: string;
  font?: string;
  fontScale?: string;
}): void {
  let nextMode: ThemeMode | undefined;
  if (
    payload.themeMode === "light" ||
    payload.themeMode === "dark" ||
    payload.themeMode === "system"
  ) {
    nextMode = payload.themeMode;
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, nextMode);
    } catch {
      // Bỏ qua lỗi quota.
    }
    applyThemeMode(nextMode);
  }

  const prev = loadAppearance();
  const nextAppearance: AppearanceSettings = {
    accent:
      payload.accent && VALID_ACCENTS.has(payload.accent as AccentColor)
        ? (payload.accent as AccentColor)
        : prev.accent,
    surface:
      payload.surface && VALID_SURFACES.has(payload.surface as SurfacePreset)
        ? (payload.surface as SurfacePreset)
        : prev.surface,
    font:
      payload.font && VALID_FONTS.has(payload.font as FontPreset)
        ? (payload.font as FontPreset)
        : prev.font,
    fontScale:
      payload.fontScale && VALID_SCALES.has(payload.fontScale as FontScale)
        ? (payload.fontScale as FontScale)
        : prev.fontScale,
  };
  saveAppearance(nextAppearance);
  applyAppearance(nextAppearance);

  if (typeof window !== "undefined") {
    window.dispatchEvent(
      new CustomEvent("codex-hub:theme-local-sync", {
        detail: { themeMode: nextMode ?? loadThemeMode(), appearance: nextAppearance },
      }),
    );
  }
}

export function useThemeMode() {
  const [themeMode, setThemeModeState] = useState<ThemeMode>(() => loadThemeMode());
  const [resolvedTheme, setResolvedTheme] = useState<ResolvedTheme>(() =>
    resolveTheme(loadThemeMode()),
  );

  const setThemeMode = useCallback((next: ThemeMode) => {
    setThemeModeState(next);
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, next);
    } catch {
      // Bỏ qua lỗi quota.
    }
    setResolvedTheme(applyThemeMode(next));
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent("codex-hub:user-appearance-mutated"));
    }
  }, []);

  useEffect(() => {
    setResolvedTheme(applyThemeMode(themeMode));
    if (themeMode !== "system" || !window.matchMedia) return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = () => setResolvedTheme(applyThemeMode("system"));
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, [themeMode]);

  useEffect(() => {
    const onSync = (ev: Event) => {
      const detail = (ev as CustomEvent<{ themeMode?: ThemeMode }>).detail;
      const next = detail?.themeMode ?? loadThemeMode();
      setThemeModeState(next);
      setResolvedTheme(resolveTheme(next));
    };
    window.addEventListener("codex-hub:theme-local-sync", onSync);
    return () => window.removeEventListener("codex-hub:theme-local-sync", onSync);
  }, []);

  return { themeMode, resolvedTheme, setThemeMode };
}

export function useAppearance() {
  const [appearance, setAppearanceState] = useState<AppearanceSettings>(() => loadAppearance());

  const updateAppearance = useCallback((patch: Partial<AppearanceSettings>) => {
    setAppearanceState((prev) => {
      const next = { ...prev, ...patch };
      saveAppearance(next);
      applyAppearance(next);
      if (typeof window !== "undefined") {
        window.dispatchEvent(new CustomEvent("codex-hub:user-appearance-mutated"));
      }
      return next;
    });
  }, []);

  const resetAppearance = useCallback(() => {
    const next = { ...DEFAULT_APPEARANCE };
    setAppearanceState(next);
    saveAppearance(next);
    applyAppearance(next);
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent("codex-hub:user-appearance-mutated"));
    }
  }, []);

  useEffect(() => {
    applyAppearance(appearance);
  }, [appearance]);

  useEffect(() => {
    const onSync = (ev: Event) => {
      const detail = (ev as CustomEvent<{ appearance?: AppearanceSettings }>).detail;
      setAppearanceState(detail?.appearance ?? loadAppearance());
    };
    window.addEventListener("codex-hub:theme-local-sync", onSync);
    return () => window.removeEventListener("codex-hub:theme-local-sync", onSync);
  }, []);

  return { appearance, updateAppearance, resetAppearance };
}
