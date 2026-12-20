import { invoke } from "@tauri-apps/api/core";

export interface HealthzResponse {
  ok: boolean;
  status: string;
  draining: boolean;
  activeTurns: number;
  version: string;
}

export interface ProfileItem {
  id: string;
  provider: string;
  displayName: string;
  disabled: boolean;
  authStatus: string;
  status: "ready" | "signing_in" | "signed_out" | "cooldown" | "paused" | string;
  loginInProgress?: boolean;
  resetAtMs: number | null;
  lastUsedAtMs: number | null;
}

export interface ModelItem {
  id: string;
  owned_by: string;
  display_name: string;
  priority: number;
  supports_reasoning: boolean;
  enabled: boolean;
  reasoning_override?: string | null;
}

export interface LimitItem {
  provider: string;
  profileId: string;
  status: string;
  planName: string | null;
  resetAtMs: number | null;
  summary: string;
  checkedAtMs: number;
}

export interface PerformanceEntry {
  traceId: string;
  provider: string;
  profileId: string;
  modelSlug: string;
  acquireMs: number;
  cdpConnectMs: number;
  modelSelectMs: number;
  timeToSubmitMs: number;
  totalTurnMs: number;
  extractionSource: string | null;
}

export interface DiagnosticEntry {
  id: string;
  timestampMs: number;
  provider: string;
  profileId: string;
  modelSlug: string;
  status: string;
  errorCode: string | null;
  rawResponsePreview: string;
  rawResponseChars: number;
}

export interface HubSettings {
  host: string;
  port: number;
  defaultModel: string;
  muteBrowserAudio: boolean;
  stallTimeoutSec: number;
  lowResource: {
    enabled: boolean;
    maxTotalTabs: number;
    maxIdleTabs: number;
    minFreeRamMb: number;
  };
}

export interface DetectedBrowser {
  kind: string;
  displayName: string;
  executablePath: string;
  version: string | null;
}

let cachedBaseUrl: string | null = null;

export async function getApiBaseUrl(): Promise<string> {
  if (cachedBaseUrl) return cachedBaseUrl;
  try {
    const info = await invoke<{ baseUrl: string }>("get_gateway_info");
    if (info?.baseUrl) {
      cachedBaseUrl = info.baseUrl.replace(/\/+$/, "");
      return cachedBaseUrl;
    }
  } catch {
    // Fallback khi mở UI ở trình duyệt dev mode ngoài Tauri.
  }
  cachedBaseUrl = "http://127.0.0.1:17841";
  return cachedBaseUrl;
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const base = await getApiBaseUrl();
  let res: Response | null = null;
  let lastErr: unknown = null;
  for (let attempt = 0; attempt < 3; attempt += 1) {
    try {
      res = await fetch(`${base}${path}`, {
        ...init,
        headers: {
          "content-type": "application/json",
          ...(init?.headers ?? {}),
        },
      });
      break;
    } catch (err) {
      lastErr = err;
      if (attempt < 2) {
        await new Promise((resolve) => setTimeout(resolve, 150));
      }
    }
  }
  if (!res) {
    throw lastErr instanceof Error ? lastErr : new Error("Không kết nối được Gateway cục bộ");
  }
  const text = await res.text();
  const data = text ? JSON.parse(text) : null;
  if (!res.ok) {
    const msg = data?.error?.message ?? `HTTP ${res.status}`;
    throw new Error(msg);
  }
  return data as T;
}

export const hubApi = {
  healthz: () => request<HealthzResponse>("/healthz"),
  listProfiles: () => request<{ data: ProfileItem[] }>("/admin/profiles"),
  createProfile: (provider: string, profileId: string, displayName?: string) =>
    request<ProfileItem>("/admin/profiles", {
      method: "POST",
      body: JSON.stringify({ provider, profileId, displayName: displayName || null }),
    }),
  pauseProfile: (provider: string, profileId: string) =>
    request<{ ok: boolean; message: string }>(`/admin/profiles/${provider}/${profileId}/pause`, {
      method: "POST",
    }),
  resumeProfile: (provider: string, profileId: string) =>
    request<{ ok: boolean; message: string }>(`/admin/profiles/${provider}/${profileId}/resume`, {
      method: "POST",
    }),
  deleteProfile: (provider: string, profileId: string) =>
    request<{ ok: boolean; message: string }>(`/admin/profiles/${provider}/${profileId}`, {
      method: "DELETE",
    }),
  loginProfile: (provider: string, profileId: string) =>
    request<{ ok: boolean; message: string }>(`/admin/profiles/${provider}/${profileId}/login`, {
      method: "POST",
    }),
  completeLogin: (provider: string, profileId: string) =>
    request<{ ok: boolean; message: string }>(
      `/admin/profiles/${provider}/${profileId}/login-complete`,
      {
        method: "POST",
      },
    ),
  setWindowMode: (provider: string, profileId: string, mode: "headless-new" | "headed") =>
    request<{ ok: boolean; message: string }>(
      `/admin/profiles/${provider}/${profileId}/window-mode`,
      {
        method: "PUT",
        body: JSON.stringify({ mode }),
      },
    ),
  listModels: () => request<{ data: ModelItem[] }>("/admin/models"),
  overrideModel: (modelId: string, enabled?: boolean, reasoningOverride?: string) =>
    request<ModelItem>("/admin/models/override", {
      method: "PUT",
      body: JSON.stringify({ modelId, enabled, reasoningOverride }),
    }),
  toggleProvider: (provider: string, enabled: boolean) =>
    request<{ ok: boolean; message: string }>("/admin/models/provider-toggle", {
      method: "PUT",
      body: JSON.stringify({ provider, enabled }),
    }),
  refreshModels: (provider = "gemini", profileId?: string) =>
    request<{ data: ModelItem[] }>("/admin/models/refresh", {
      method: "POST",
      body: JSON.stringify({ provider, profile_id: profileId ?? null }),
    }),
  resetModels: () =>
    request<{ data: ModelItem[] }>("/admin/models/reset", { method: "POST" }),
  listLimits: () => request<{ data: LimitItem[] }>("/admin/limits"),
  refreshLimits: (provider = "gemini", profileId?: string) =>
    request<{ data: LimitItem[] }>("/admin/limits/refresh", {
      method: "POST",
      body: JSON.stringify({ provider, profile_id: profileId ?? null }),
    }),
  getPerformance: () => request<{ data: PerformanceEntry[] }>("/admin/performance"),
  getDiagnostics: (status = "all") =>
    request<{ data: DiagnosticEntry[] }>(
      `/admin/diagnostics${status && status !== "all" ? `?status=${encodeURIComponent(status)}` : ""}`,
    ),
  getSettings: () => request<HubSettings>("/admin/settings"),
  saveSettings: (settings: HubSettings) =>
    request<HubSettings>("/admin/settings", {
      method: "PUT",
      body: JSON.stringify(settings),
    }),
  listBrowsers: () => request<{ data: DetectedBrowser[] }>("/admin/browsers"),
  installBrowser: () => request<DetectedBrowser>("/admin/browsers/install", { method: "POST" }),
  drain: () => request<{ ok: boolean; message: string }>("/admin/drain", { method: "POST" }),
  resume: () => request<{ ok: boolean; message: string }>("/admin/resume", { method: "POST" }),
  exportProfiles: (password: string, provider?: string) =>
    request<{
      ok: boolean;
      profileCount: number;
      fileCount: number;
      filename: string;
      b64Bundle: string;
    }>("/admin/profiles/export", {
      method: "POST",
      body: JSON.stringify({ password, provider: provider ?? null, profileId: null }),
    }),
  importProfiles: (password: string, b64Bundle: string, overwrite = false) =>
    request<{
      ok: boolean;
      importedProfiles: string[];
      skippedProfiles: string[];
      filesWritten: number;
    }>("/admin/profiles/import", {
      method: "POST",
      body: JSON.stringify({ password, b64Bundle, overwrite }),
    }),
  getAssistant: () =>
    request<{
      enabled: boolean;
      defaultModel: string;
      personaPrompt: string | null;
      maxHistoryTurns: number;
    }>("/admin/assistant"),
  saveAssistant: (cfg: {
    enabled: boolean;
    defaultModel: string;
    personaPrompt: string | null;
    maxHistoryTurns: number;
  }) =>
    request<{
      enabled: boolean;
      defaultModel: string;
      personaPrompt: string | null;
      maxHistoryTurns: number;
    }>("/admin/assistant", {
      method: "PUT",
      body: JSON.stringify(cfg),
    }),
  getTelegram: () =>
    request<{
      running: boolean;
      enabled: boolean;
      hasBotToken: boolean;
      allowedChatIds: number[];
      defaultModel: string | null;
      processedMessages: number;
      lastError: string | null;
    }>("/admin/telegram"),
  saveTelegram: (cfg: {
    enabled: boolean;
    botToken?: string | null;
    allowedChatIds: number[];
    defaultModel?: string | null;
  }) =>
    request<{
      running: boolean;
      enabled: boolean;
      hasBotToken: boolean;
      allowedChatIds: number[];
      defaultModel: string | null;
      processedMessages: number;
      lastError: string | null;
    }>("/admin/telegram", {
      method: "PUT",
      body: JSON.stringify(cfg),
    }),
  startTelegram: () =>
    request<{ ok: boolean; message: string }>("/admin/telegram/start", { method: "POST" }),
  stopTelegram: () =>
    request<{ ok: boolean; message: string }>("/admin/telegram/stop", { method: "POST" }),
};
