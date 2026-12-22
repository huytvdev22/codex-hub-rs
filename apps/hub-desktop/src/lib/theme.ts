import { useCallback, useEffect, useState } from "react";

export type ThemeMode = "light" | "dark" | "system";
export type ResolvedTheme = "light" | "dark";

const THEME_STORAGE_KEY = "codex_hub_theme_v2";

export function loadThemeMode(): ThemeMode {
  try {
    const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (raw === "light" || raw === "dark" || raw === "system") return raw;
  } catch {
    // Bỏ qua lỗi localStorage.
  }
  return "dark";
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
  }, []);

  useEffect(() => {
    setResolvedTheme(applyThemeMode(themeMode));
    if (themeMode !== "system" || !window.matchMedia) return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = () => setResolvedTheme(applyThemeMode("system"));
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, [themeMode]);

  return { themeMode, resolvedTheme, setThemeMode };
}
