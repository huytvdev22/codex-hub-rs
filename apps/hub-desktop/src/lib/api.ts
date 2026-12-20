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
let cachedControlToken: string | null = null;

async function ensureGatewayInfo(): Promise<{ baseUrl: string; controlToken: string | null }> {
  if (cachedBaseUrl) {
    return { baseUrl: cachedBaseUrl, controlToken: cachedControlToken };
  }
  try {
    const info = await invoke<{ baseUrl: string; controlToken?: string }>("get_gateway_info");
    if (info?.baseUrl) {
      cachedBaseUrl = info.baseUrl.replace(/\/+$/, "");
      cachedControlToken = info.controlToken ?? null;
      return { baseUrl: cachedBaseUrl, controlToken: cachedControlToken };
    }
  } catch {
    // Fallback khi mở UI ở trình duyệt dev mode ngoài Tauri.
  }
  cachedBaseUrl = "http://127.0.0.1:17841";
  return { baseUrl: cachedBaseUrl, controlToken: cachedControlToken };
}

export async function getApiBaseUrl(): Promise<string> {
  const { baseUrl } = await ensureGatewayInfo();
  return baseUrl;
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const { baseUrl: base, controlToken } = await ensureGatewayInfo();
  const authHeaders: Record<string, string> =
    path.startsWith("/admin/") && controlToken
      ? { authorization: `Bearer ${controlToken}` }
      : {};
  let res: Response | null = null;
  let lastErr: unknown = null;
  for (let attempt = 0; attempt < 3; attempt += 1) {
    try {
      res = await fetch(`${base}${path}`, {
        ...init,
        headers: {
          "content-type": "application/json",
          ...authHeaders,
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
  getDiagnostics: (status = "all", category = "all") => {
    const params = new URLSearchParams();
    if (status && status !== "all") params.set("status", status);
    if (category && category !== "all") params.set("category", category);
    const qs = params.toString();
    return request<{ data: DiagnosticEntry[] }>(`/admin/diagnostics${qs ? `?${qs}` : ""}`);
  },
  getDiagnosticDetail: (entryId: string) =>
    request<DiagnosticDetail>(`/admin/diagnostics/${encodeURIComponent(entryId)}`),
  getDiagnosticsSettings: () =>
    request<DiagnosticsRetentionSettings>("/admin/diagnostics/settings"),
  saveDiagnosticsSettings: (settings: DiagnosticsRetentionSettings) =>
    request<DiagnosticsRetentionSettings>("/admin/diagnostics/settings", {
      method: "PUT",
      body: JSON.stringify(settings),
    }),
  clearDiagnostics: () =>
    request<{ ok: boolean; message: string }>("/admin/diagnostics/clear", { method: "POST" }),
  getStorage: () => request<StorageReport>("/admin/storage"),
  clearStorageCaches: (provider?: string) =>
    request<StorageCleanupResult>("/admin/storage/clear-caches", {
      method: "POST",
      body: JSON.stringify({ provider: provider ?? null }),
    }),
  removeOrphanStorage: () =>
    request<StorageCleanupResult>("/admin/storage/remove-orphans", { method: "POST" }),
  getFailover: () => request<FailoverSettings>("/admin/failover"),
  saveFailover: (settings: FailoverSettings) =>
    request<FailoverSettings>("/admin/failover", {
      method: "PUT",
      body: JSON.stringify(settings),
    }),
  getUsage: () => request<UsageResponse>("/admin/usage"),
  saveUsageSettings: (settings: UsageFooterSettings) =>
    request<UsageFooterSettings>("/admin/usage/settings", {
      method: "PUT",
      body: JSON.stringify(settings),
    }),
  clearUsage: () =>
    request<{ ok: boolean; message: string }>("/admin/usage/clear", { method: "POST" }),
  getPerformanceStatus: () => request<PerformanceStatusResponse>("/admin/performance/status"),
  listPerformanceSessions: () =>
    request<{ data: PerformanceSession[] }>("/admin/performance/sessions"),
  startPerformanceSession: (name?: string) =>
    request<PerformanceSession>("/admin/performance/sessions/start", {
      method: "POST",
      body: JSON.stringify({ name: name || null }),
    }),
  stopPerformanceSession: () =>
    request<{ ok: boolean; message: string; count?: number }>("/admin/performance/sessions/stop", {
      method: "POST",
    }),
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
  getCodexStatus: () =>
    request<{
      connected: boolean;
      journalActive: boolean;
      configPath: string;
      configExists: boolean;
      currentBaseUrl: string | null;
      expectedBaseUrl: string;
      modelProvider: string | null;
      subagentProtocol: "compatibility-v1" | "native" | string;
      interruptHookInstalled: boolean;
      warning: string | null;
    }>("/admin/codex/status"),
  connectCodex: (replaceExistingRoute: boolean, subagentProtocol: string) =>
    request<{ connected: boolean; configPath: string; expectedBaseUrl: string }>(
      "/admin/codex/connect",
      {
        method: "POST",
        body: JSON.stringify({ replaceExistingRoute, subagentProtocol }),
      },
    ),
  disconnectCodex: () =>
    request<{ ok: boolean; message: string }>("/admin/codex/disconnect", { method: "POST" }),
  setCodexSubagents: (protocol: string) =>
    request<{ connected: boolean; subagentProtocol: string }>("/admin/codex/subagents", {
      method: "PUT",
      body: JSON.stringify({ protocol }),
    }),
};

export interface StorageReport {
  hubHome: string;
  totalBytes: number;
  profilesBytes: number;
  cacheBytes: number;
  logsBytes: number;
  browserBytes: number;
  profiles: Array<{
    provider: string;
    profileId: string;
    totalBytes: number;
    cacheBytes: number;
    sessionBytes: number;
  }>;
  orphans: Array<{ path: string; sizeBytes: number; reason: string }>;
}

export interface StorageCleanupResult {
  ok: boolean;
  freedBytes: number;
  removedEntries: number;
  skippedProfiles: string[];
}

export interface FailoverSettings {
  autoSwitchOnQuota: boolean;
  autoSwitchOnAuth: boolean;
  loadBalance: boolean;
  autoSwitchProviders: string[];
  loadBalanceProviders: string[];
}

export interface UsageBucket {
  requests: number;
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  itemsOrChars: number;
}

export interface UsageFooterSettings {
  showUsageFooter: boolean;
  showProvider: boolean;
  showTokens: boolean;
}

export interface UsageResponse {
  chat: UsageBucket;
  image: UsageBucket;
  tts: UsageBucket;
  updatedAtMs: number;
  settings: UsageFooterSettings;
}

export interface ResourceSample {
  timestampMs: number;
  processRssMb: number;
  systemUsedRamMb: number;
  systemTotalRamMb: number;
  cpuPercent: number;
}

export interface PerformanceSession {
  id: string;
  name: string;
  active: boolean;
  startedAtMs: number;
  stoppedAtMs: number | null;
  startSample: ResourceSample;
  endSample: ResourceSample | null;
  turnCount: number;
  avgAcquireMs: number;
  avgCdpConnectMs: number;
  avgModelSelectMs: number;
  avgTimeToSubmitMs: number;
  avgTotalTurnMs: number;
}

export interface PerformanceStatusResponse {
  activeSession: PerformanceSession | null;
  currentSample: ResourceSample;
}

export interface DiagnosticsRetentionSettings {
  maxEntries: number;
  retentionDays: number;
}

export interface DiagnosticDetail {
  id: string;
  timestampMs: number;
  provider: string;
  profileId: string;
  modelSlug: string;
  status: string;
  category: string | null;
  errorCode: string | null;
  traceId: string | null;
  traceFilePath: string | null;
  rawResponsePreview: string;
  rawResponse: string | null;
  extractedPreview: string | null;
  rawResponseChars: number;
}
