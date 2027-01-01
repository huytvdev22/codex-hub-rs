import { invoke } from "@tauri-apps/api/core";

export interface HealthzResponse {
  ok: boolean;
  status: string;
  draining: boolean;
  activeTurns: number;
  httpActiveTurns?: number;
  version: string;
}

export interface GatewayInfoPayload {
  baseUrl: string;
  port: number;
  hubHome: string;
  controlToken?: string;
  startupError?: string | null;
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
  sessionRefreshReminderAtMs?: number | null;
  sessionRefreshDue?: boolean;
  windowMode?: "headed" | "headless-new" | null;
  preferHeaded?: boolean;
  disableImageGeneration?: boolean;
}

export interface ModelItem {
  id: string;
  owned_by: string;
  display_name: string;
  priority: number;
  supports_reasoning: boolean;
  supported_reasoning_levels?: string[];
  supported_profiles?: string[];
  profile_reasoning_levels?: Record<string, string[]>;
  enabled: boolean;
  reasoning_override?: string | null;
}

export interface ScannedModelSummary {
  id: string;
  slug: string;
  displayName: string;
  supportsReasoning: boolean;
  supportedReasoningLevels?: string[];
}

export interface ProfileScanResult {
  profileId: string;
  status: "ok" | "warning" | "error" | string;
  durationMs: number;
  models: ScannedModelSummary[];
  error?: string | null;
  warnings: string[];
}

export interface ModelsScanReport {
  provider: string;
  scannedAtMs: number;
  durationMs: number;
  profiles: ProfileScanResult[];
}

export interface LimitBucket {
  id: string;
  label: string;
  percentUsed: number | null;
  usedText?: string | null;
  remainingText?: string | null;
  resetAtMs?: number | null;
  resetText?: string | null;
  severity: "ok" | "warning" | "exhausted" | "info" | string;
}

export interface QuotaCycleUsage {
  modelSlug: string;
  hitCount: number;
  lastHitAtMs: number;
  lastResetAtMs?: number | null;
  lastSummary: string;
}

export interface LimitItem {
  provider: string;
  profileId: string;
  profileName?: string;
  authenticated?: boolean;
  support?: "supported" | "unsupported" | string;
  status: string;
  planName: string | null;
  resetAtMs: number | null;
  summary: string;
  checkedAtMs: number;
  buckets?: LimitBucket[];
  cycleUsage?: QuotaCycleUsage[];
  sourceUrl?: string | null;
  sourceKind?: string | null;
  scopeNote?: string | null;
  providerUpdatedText?: string | null;
  lastError?: string | null;
}

export interface PerformanceEntry {
  traceId: string;
  timestampMs?: number;
  startedAtMs?: number;
  provider: string;
  profileId: string;
  modelSlug: string;
  acquireMs: number;
  cdpConnectMs: number;
  modelSelectMs: number;
  timeToSubmitMs: number;
  generationMs?: number;
  totalTurnMs: number;
  inputTokens?: number | null;
  outputTokens?: number | null;
  outputTokensPerSec?: number | null;
  extractionSource: string | null;
}

export interface DiagnosticEntry {
  id: string;
  timestampMs: number;
  provider: string;
  profileId: string;
  modelSlug: string;
  status: string;
  category?: string | null;
  errorCode: string | null;
  rawResponsePreview: string;
  rawResponseChars: number;
}
export type NotificationCompletionMode = "unfocused" | "always" | "never";
export type NotificationSoundMode = "default" | "none";

export interface NotificationSettings {
  completionMode: NotificationCompletionMode;
  onErrorOrAlert: boolean;
  onCronComplete: boolean;
  unreadBadge: boolean;
  sound: NotificationSoundMode;
}

export const DEFAULT_NOTIFICATION_SETTINGS: NotificationSettings = {
  completionMode: "unfocused",
  onErrorOrAlert: true,
  onCronComplete: true,
  unreadBadge: true,
  sound: "default",
};

export interface SttSettings {
  engine: string;
  enabled: boolean;
  defaultLanguage: "auto" | "vi" | "en" | string;
  idleTtlSecs: number;
  telegramAutoTranscribe: boolean;
  telegramEchoTranscript: boolean;
  threads: number;
}

export const DEFAULT_STT_SETTINGS: SttSettings = {
  engine: "tinyasr",
  enabled: false,
  defaultLanguage: "auto",
  idleTtlSecs: 300,
  telegramAutoTranscribe: true,
  telegramEchoTranscript: true,
  threads: 4,
};

export interface SttModelPack {
  id: string;
  displayName: string;
  languages: string[];
  required: boolean;
  installed: boolean;
  sizeBytes: number;
  estimatedDownloadMb: number;
  files: string[];
}

export interface SttStatus {
  engine: string;
  enabled: boolean;
  ready: boolean;
  modelsDir: string;
  loadedModelsCount: number;
  totalDiskBytes: number;
  defaultLanguage: string;
  idleTtlSecs: number;
  telegramAutoTranscribe: boolean;
  telegramEchoTranscript: boolean;
  threads: number;
  packs: SttModelPack[];
}

export interface SttDownloadRequest {
  packs?: string[];
  enable?: boolean;
}

export interface SttDownloadResponse {
  downloadedPacks: string[];
  skippedPacks: string[];
  downloadedFiles: string[];
  totalBytesWritten: number;
  status: SttStatus;
}

export interface TtsSettings {
  engine: string;
  enabled: boolean;
  model: "q8" | "base" | "nano" | string;
  voice: string;
  speed: number;
  device: "auto" | "cpu" | "gpu" | string;
  idleTtlSecs: number;
}

export const DEFAULT_TTS_SETTINGS: TtsSettings = {
  engine: "vieneu",
  enabled: false,
  model: "q8",
  voice: "Hải Đăng",
  speed: 1.0,
  device: "auto",
  idleTtlSecs: 180,
};

export interface TtsVoice {
  id: string;
  name: string;
  gender: string;
  region: string;
  style: string;
  description: string;
  featured: number | null;
  isCustom: boolean;
}

export interface TtsStatus {
  engine: string;
  enabled: boolean;
  ready: boolean;
  binaryInstalled: boolean;
  binaryVersion: string | null;
  modelInstalled: boolean;
  sidecarRunning: boolean;
  sidecarPort: number | null;
  ttsDir: string;
  totalDiskBytes: number;
  model: string;
  voice: string;
  speed: number;
  device: string;
  idleTtlSecs: number;
  installPhase: string;
  installProgressPct: number;
  installMessage: string | null;
  lastError: string | null;
  voices: TtsVoice[];
}

export interface TtsInstallRequest {
  model?: string;
  enable?: boolean;
}

export interface TtsInstallResponse {
  binaryDownloaded: boolean;
  modelDownloaded: boolean;
  binaryVersion: string;
  model: string;
  totalBytesWritten: number;
  status: TtsStatus;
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
  showBrowserDuringTurns?: boolean;
  experimentalBiggerContext?: boolean;
  experimentalSkillAttachments?: boolean;
  experimentalFreshConversationPerTurn?: boolean;
  useSavedChats?: boolean;
  connectorName?: string;
  disableCodexAutoCompact?: boolean;
  maxConcurrentTurnsPerProfile?: number;
  browserEngine?: "auto" | "webview" | "chrome";
  notifications?: NotificationSettings;
  stt?: SttSettings;
  tts?: TtsSettings;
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

export async function getGatewayInfo(): Promise<GatewayInfoPayload | null> {
  try {
    const info = await invoke<GatewayInfoPayload>("get_gateway_info");
    if (info?.baseUrl) {
      cachedBaseUrl = info.baseUrl.replace(/\/+$/, "");
      cachedControlToken = info.controlToken ?? null;
    }
    return info ?? null;
  } catch {
    return null;
  }
}

export async function getApiBaseUrl(): Promise<string> {
  const { baseUrl } = await ensureGatewayInfo();
  return baseUrl;
}

export async function getNotificationPermission(): Promise<"granted" | "denied" | "prompt" | "unknown"> {
  try {
    const res = await invoke<string>("get_notification_permission");
    if (res === "granted" || res === "denied" || res === "prompt") return res;
    return "unknown";
  } catch {
    return "unknown";
  }
}

export async function requestNotificationPermission(): Promise<"granted" | "denied" | "prompt" | "unknown"> {
  try {
    const res = await invoke<string>("request_notification_permission");
    if (res === "granted" || res === "denied" || res === "prompt") return res;
    return "unknown";
  } catch {
    return "unknown";
  }
}

export async function openNotificationSystemSettings(): Promise<void> {
  await invoke("open_notification_system_settings");
}

export async function sendTestNotification(): Promise<void> {
  await invoke("send_test_notification");
}

export async function setActiveChatContext(
  route: string,
  threadId: string | null,
  focused?: boolean,
): Promise<string[] | null> {
  try {
    return await invoke<string[]>("set_active_chat_context", {
      route,
      threadId,
      focused: typeof focused === "boolean" ? focused : null,
    });
  } catch {
    return null;
  }
}

export async function getUnreadThreads(): Promise<string[] | null> {
  try {
    return await invoke<string[]>("get_unread_threads");
  } catch {
    return null;
  }
}

export async function markThreadRead(threadId: string): Promise<string[] | null> {
  try {
    return await invoke<string[]>("mark_thread_read", { threadId });
  } catch {
    return null;
  }
}

export async function markAllThreadsRead(): Promise<string[] | null> {
  try {
    return await invoke<string[]>("mark_all_threads_read");
  } catch {
    return null;
  }
}

export interface InspectProfileItem {
  provider: string;
  profileId: string;
  exists: boolean;
  fileCount: number;
  webviewCookieCount: number;
  hasChromeUserData: boolean;
}

export interface InspectProfilesResponse {
  ok: boolean;
  version: number;
  hasWebviewCookies: boolean;
  profiles: InspectProfileItem[];
  totalFiles: number;
  totalWebviewCookies: number;
}

function utf8ToBase64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let bin = "";
  for (let i = 0; i < bytes.length; i += 1) {
    bin += String.fromCharCode(bytes[i]);
  }
  return btoa(bin);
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
  setProfileImageGeneration: (provider: string, profileId: string, disabled: boolean) =>
    request<{ ok: boolean; message: string }>(
      `/admin/profiles/${provider}/${profileId}/image-generation`,
      {
        method: "PUT",
        body: JSON.stringify({ disabled }),
      },
    ),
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
  listModels: () =>
    request<{ data: ModelItem[]; providerEnabled?: Record<string, boolean> }>("/admin/models"),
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
    request<{
      data: ModelItem[];
      providerEnabled?: Record<string, boolean>;
      scanReport?: ModelsScanReport;
    }>("/admin/models/refresh", {
      method: "POST",
      body: JSON.stringify({ provider, profileId: profileId ?? null }),
    }),
  resetModels: () =>
    request<{ data: ModelItem[]; providerEnabled?: Record<string, boolean> }>(
      "/admin/models/reset",
      { method: "POST" },
    ),
  listLimits: () =>
    request<{ data: LimitItem[]; warningThresholdPercent?: number }>("/admin/limits"),
  refreshLimits: (provider?: string, profileId?: string, force = false) =>
    request<{ data: LimitItem[]; warningThresholdPercent?: number }>("/admin/limits/refresh", {
      method: "POST",
      body: JSON.stringify({
        provider: provider ?? null,
        profileId: profileId ?? null,
        force,
      }),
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
  getSttStatus: () => request<SttStatus>("/admin/stt/status"),
  downloadSttModels: (body?: SttDownloadRequest) =>
    request<SttDownloadResponse>("/admin/stt/models/download", {
      method: "POST",
      body: JSON.stringify(body ?? {}),
    }),
  deleteSttPack: (packId: string) =>
    request<{ ok: boolean; message: string; count?: number }>(
      `/admin/stt/models/${encodeURIComponent(packId)}`,
      { method: "DELETE" },
    ),
  getTtsStatus: () => request<TtsStatus>("/admin/tts/status"),
  installTts: (body?: TtsInstallRequest) =>
    request<TtsInstallResponse>("/admin/tts/install", {
      method: "POST",
      body: JSON.stringify(body ?? {}),
    }),
  uninstallTts: () =>
    request<{ ok: boolean; message: string }>("/admin/tts/install", {
      method: "DELETE",
    }),
  unloadTts: () =>
    request<{ ok: boolean; message: string }>("/admin/tts/unload", {
      method: "POST",
    }),
  listBrowsers: () => request<{ data: DetectedBrowser[] }>("/admin/browsers"),
  installBrowser: () => request<DetectedBrowser>("/admin/browsers/install", { method: "POST" }),
  drain: () => request<{ ok: boolean; message: string }>("/admin/drain", { method: "POST" }),
  resume: () => request<{ ok: boolean; message: string }>("/admin/resume", { method: "POST" }),
  exportProfilesWithSaveDialog: async (
    password: string,
    options?: { includeChromeUserData?: boolean; selectedProfiles?: string[] },
  ): Promise<
    | {
        mode: "native";
        canceled: boolean;
        savedPath: string | null;
        profileCount: number;
        fileCount: number;
        webviewCookieCount: number;
        byteLen: number;
      }
    | {
        mode: "blob";
        blob: Blob;
        filename: string;
        profileCount: number;
        fileCount: number;
        webviewCookieCount: number;
      }
  > => {
    const today = new Date().toISOString().slice(0, 10);
    const defaultFilename = `codex-hub-backup-${today}.codexprofiles`;
    const isTauriRuntime =
      typeof window !== "undefined" &&
      ("__TAURI_INTERNALS__" in window || "__TAURI__" in window);
    if (isTauriRuntime) {
      const res = await invoke<{
        canceled: boolean;
        savedPath: string | null;
        profileCount: number;
        fileCount: number;
        webviewCookieCount: number;
        byteLen: number;
      }>("export_profiles_with_save_dialog", {
        password,
        includeChromeUserData: options?.includeChromeUserData ?? true,
        defaultFilename,
        selectedProfiles: options?.selectedProfiles ?? null,
      });
      return { mode: "native", ...res };
    }
    const fallback = await hubApi.exportProfilesBinary(password, {
      includeChromeUserData: options?.includeChromeUserData ?? true,
      selectedProfiles: options?.selectedProfiles,
    });
    return { mode: "blob", ...fallback };
  },
  exportProfilesBinary: async (
    password: string,
    options?: { provider?: string; includeChromeUserData?: boolean; selectedProfiles?: string[] },
  ) => {
    const { baseUrl: base, controlToken } = await ensureGatewayInfo();
    const authHeaders: Record<string, string> = controlToken
      ? { authorization: `Bearer ${controlToken}` }
      : {};
    const res = await fetch(`${base}/admin/profiles/export-binary`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        ...authHeaders,
      },
      body: JSON.stringify({
        password,
        provider: options?.provider ?? null,
        profileId: null,
        includeChromeUserData: options?.includeChromeUserData ?? true,
        selectedProfiles: options?.selectedProfiles ?? null,
      }),
    });
    if (!res.ok) {
      const text = await res.text();
      let msg = `HTTP ${res.status}`;
      try {
        const parsed = text ? JSON.parse(text) : null;
        if (parsed?.error?.message) msg = parsed.error.message;
      } catch {
        if (text) msg = text;
      }
      throw new Error(msg);
    }
    const blob = await res.blob();
    return {
      blob,
      filename: res.headers.get("x-codex-filename") || "codex-hub-backup.codexprofiles",
      profileCount: Number(res.headers.get("x-codex-profile-count") || "0"),
      fileCount: Number(res.headers.get("x-codex-file-count") || "0"),
      webviewCookieCount: Number(res.headers.get("x-codex-webview-cookie-count") || "0"),
    };
  },
  inspectProfilesBinary: async (
    password: string,
    file: Blob | File,
  ): Promise<InspectProfilesResponse> => {
    const { baseUrl: base, controlToken } = await ensureGatewayInfo();
    const authHeaders: Record<string, string> = controlToken
      ? { authorization: `Bearer ${controlToken}` }
      : {};
    const res = await fetch(`${base}/admin/profiles/inspect-binary`, {
      method: "POST",
      headers: {
        "content-type": "application/octet-stream",
        "x-codex-bundle-password-b64": utf8ToBase64(password),
        ...authHeaders,
      },
      body: file,
    });
    const text = await res.text();
    const data = text ? JSON.parse(text) : null;
    if (!res.ok) {
      const msg = data?.error?.message ?? `HTTP ${res.status}`;
      throw new Error(msg);
    }
    return data as InspectProfilesResponse;
  },
  importProfilesBinary: async (
    password: string,
    file: Blob | File,
    overwrite = false,
    selectedProfiles?: string[],
  ) => {
    const { baseUrl: base, controlToken } = await ensureGatewayInfo();
    const authHeaders: Record<string, string> = controlToken
      ? { authorization: `Bearer ${controlToken}` }
      : {};
    const selectedHeaders: Record<string, string> =
      selectedProfiles && selectedProfiles.length > 0
        ? { "x-codex-bundle-selected-b64": utf8ToBase64(JSON.stringify(selectedProfiles)) }
        : {};
    const res = await fetch(`${base}/admin/profiles/import-binary`, {
      method: "POST",
      headers: {
        "content-type": "application/octet-stream",
        "x-codex-bundle-password-b64": utf8ToBase64(password),
        "x-codex-bundle-overwrite": overwrite ? "true" : "false",
        ...selectedHeaders,
        ...authHeaders,
      },
      body: file,
    });
    const text = await res.text();
    const data = text ? JSON.parse(text) : null;
    if (!res.ok) {
      const msg = data?.error?.message ?? `HTTP ${res.status}`;
      throw new Error(msg);
    }
    return data as {
      ok: boolean;
      importedProfiles: string[];
      skippedProfiles: string[];
      filesWritten: number;
      webviewCookiesImported?: number;
    };
  },
  exportProfiles: (password: string, provider?: string) =>
    request<{
      ok: boolean;
      profileCount: number;
      fileCount: number;
      webviewCookieCount?: number;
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
      webviewCookiesImported?: number;
    }>("/admin/profiles/import", {
      method: "POST",
      body: JSON.stringify({ password, b64Bundle, overwrite }),
    }),
  getAssistant: () => request<AssistantConfig>("/admin/assistant"),
  saveAssistant: (cfg: AssistantConfig) =>
    request<AssistantConfig>("/admin/assistant", {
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
  setCodexAutoCompact: (disabled: boolean) =>
    request<{ ok: boolean; message: string }>("/admin/codex/auto-compact", {
      method: "PUT",
      body: JSON.stringify({ disabled }),
    }),
  cancelAllTurns: () =>
    request<{ ok: boolean; message: string; count?: number }>("/admin/cancel-turns", {
      method: "POST",
    }),
  runDoctor: () => request<DoctorReport>("/admin/doctor"),
  listMcp: () => request<{ data: McpServer[] }>("/admin/mcp"),
  listSystemMcp: () => request<{ data: SystemMcpServer[] }>("/admin/mcp/system"),
  updateSystemMcp: (id: string, enabled: boolean) =>
    request<{ data: SystemMcpServer[] }>("/admin/mcp/system", {
      method: "PUT",
      body: JSON.stringify({ id, enabled }),
    }),
  checkMcpEnv: () => request<McpEnvCheck>("/admin/mcp/env-check"),
  upsertMcp: (server: McpServer) =>
    request<McpServer>("/admin/mcp", { method: "POST", body: JSON.stringify(server) }),
  deleteMcp: (name: string) =>
    request<{ ok: boolean; message: string }>(`/admin/mcp/${encodeURIComponent(name)}`, {
      method: "DELETE",
    }),
  toggleMcp: (name: string, enabled: boolean) =>
    request<McpServer>(`/admin/mcp/${encodeURIComponent(name)}/toggle`, {
      method: "PUT",
      body: JSON.stringify({ enabled }),
    }),
  setMcpPolicy: (name: string, policy: "ask" | "allow" | "deny") =>
    request<McpServer>(`/admin/mcp/${encodeURIComponent(name)}/policy`, {
      method: "PUT",
      body: JSON.stringify({ policy }),
    }),
  testMcp: (name: string) =>
    request<McpInspectResult>(`/admin/mcp/${encodeURIComponent(name)}/test`, { method: "POST" }),
  startMcpOAuth: (name: string, body?: McpOAuthStartRequest) =>
    request<McpOAuthStartResponse>(`/admin/mcp/${encodeURIComponent(name)}/oauth/start`, {
      method: "POST",
      body: JSON.stringify(body ?? { openBrowser: true }),
    }),
  getMcpOAuthStatus: (name: string) =>
    request<McpOAuthStatus>(`/admin/mcp/${encodeURIComponent(name)}/oauth/status`),
  completeMcpOAuth: (name: string, body: McpOAuthCompleteRequest) =>
    request<McpOAuthStatus>(`/admin/mcp/${encodeURIComponent(name)}/oauth/complete`, {
      method: "POST",
      body: JSON.stringify(body),
    }),
  logoutMcpOAuth: (name: string) =>
    request<{ ok: boolean; message: string }>(
      `/admin/mcp/${encodeURIComponent(name)}/oauth/logout`,
      { method: "POST" },
    ),
  importMcp: (rawJson: string) =>
    request<{ data: McpServer[] }>("/admin/mcp/import", {
      method: "POST",
      body: JSON.stringify({ rawJson }),
    }),
  listExternalMcpSources: () =>
    request<{ data: ExternalMcpSource[] }>("/admin/mcp/external-sources"),
  importMcpFromSource: (sourceId: string, serverNames?: string[]) =>
    request<{ data: McpServer[] }>("/admin/mcp/import-source", {
      method: "POST",
      body: JSON.stringify({ sourceId, serverNames: serverNames ?? null }),
    }),
  openMcpConfig: () =>
    request<{ ok: boolean; message: string }>("/admin/mcp/open-config", { method: "POST" }),
  openExternalUrl: (url: string) =>
    request<{ ok: boolean; message: string }>("/admin/open-url", {
      method: "POST",
      body: JSON.stringify({ url }),
    }),
  getPersonalization: () => request<PersonalizationConfig>("/admin/personalization"),
  savePersonalization: (cfg: PersonalizationConfig) =>
    request<PersonalizationConfig>("/admin/personalization", {
      method: "PUT",
      body: JSON.stringify(cfg),
    }),
  listSkills: (projectId?: string | null) => {
    const clean = projectId?.trim();
    const qs = clean ? `?projectId=${encodeURIComponent(clean)}` : "";
    return request<SkillsSnapshot>(`/admin/skills${qs}`);
  },
  toggleSkill: (skillId: string, enabled: boolean) =>
    request<SkillsSnapshot>("/admin/skills/toggle", {
      method: "PUT",
      body: JSON.stringify({ skillId, enabled }),
    }),
  manageSkillDir: (action: "add" | "remove", path: string) =>
    request<SkillsSnapshot>("/admin/skills/dirs", {
      method: "POST",
      body: JSON.stringify({ action, path }),
    }),
  syncBundledSkills: () =>
    request<{ ok: boolean; message: string; count?: number }>("/admin/skills/sync-bundled", {
      method: "POST",
    }),
  openSkillDir: (path: string) =>
    request<{ ok: boolean; message: string }>("/admin/skills/open-dir", {
      method: "POST",
      body: JSON.stringify({ path }),
    }),
  listAssistantThreads: (opts?: {
    source?: string;
    agentId?: string;
    q?: string;
    limit?: number;
  }) => {
    const params = new URLSearchParams();
    if (opts?.source && opts.source !== "all") params.set("source", opts.source);
    if (opts?.agentId && opts.agentId !== "all") params.set("agentId", opts.agentId);
    if (opts?.q && opts.q.trim()) params.set("q", opts.q.trim());
    if (opts?.limit) params.set("limit", String(opts.limit));
    const qs = params.toString();
    return request<{ data: AssistantThread[] }>(`/admin/assistant/threads${qs ? `?${qs}` : ""}`);
  },
  createAssistantThread: (payload: {
    title?: string;
    model?: string;
    reasoningEffort?: string | null;
    projectId?: string | null;
    agentId?: string | null;
  }) =>
    request<AssistantThread>("/admin/assistant/threads", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  updateAssistantThread: (
    threadId: string,
    payload: {
      title?: string;
      model?: string;
      reasoningEffort?: string | null;
      pinned?: boolean;
      projectId?: string | null;
      agentId?: string | null;
    },
  ) =>
    request<AssistantThread>(`/admin/assistant/threads/${encodeURIComponent(threadId)}`, {
      method: "PATCH",
      body: JSON.stringify(payload),
    }),
  listAssistantAgents: () =>
    request<{ object: string; data: AgentProfileItem[] }>("/admin/assistant/agents"),
  createAssistantAgent: (payload: UpsertAgentPayload) =>
    request<AgentProfileItem>("/admin/assistant/agents", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  updateAssistantAgent: (agentId: string, payload: UpsertAgentPayload) =>
    request<AgentProfileItem>(`/admin/assistant/agents/${encodeURIComponent(agentId)}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  deleteAssistantAgent: (agentId: string) =>
    request<{ ok: boolean; message: string }>(
      `/admin/assistant/agents/${encodeURIComponent(agentId)}`,
      { method: "DELETE" },
    ),
  forkAssistantThread: (
    threadId: string,
    payload?: { title?: string; upToMessageId?: number; model?: string },
  ) =>
    request<AssistantThread>(`/admin/assistant/threads/${encodeURIComponent(threadId)}/fork`, {
      method: "POST",
      body: JSON.stringify(payload ?? {}),
    }),
  promoteSideQuestion: (payload: PromoteSideQuestionPayload) =>
    request<AssistantThread>("/admin/assistant/side-question/promote", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  listProjects: () => request<{ object: string; data: AssistantProjectItem[] }>("/admin/projects"),
  createProject: (payload: {
    name?: string;
    rootPath: string;
    defaultModel?: string | null;
    defaultAgentId?: string | null;
  }) =>
    request<AssistantProjectItem>("/admin/projects", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  updateProject: (
    projectId: string,
    payload: {
      name?: string;
      pinned?: boolean;
      defaultModel?: string | null;
      defaultAgentId?: string | null;
    },
  ) =>
    request<AssistantProjectItem>(`/admin/projects/${encodeURIComponent(projectId)}`, {
      method: "PATCH",
      body: JSON.stringify(payload),
    }),
  deleteProject: (projectId: string) =>
    request<{ ok: boolean; message: string }>(`/admin/projects/${encodeURIComponent(projectId)}`, {
      method: "DELETE",
    }),
  getProjectTree: (
    projectId: string,
    opts?: string | { q?: string; dir?: string; maxEntries?: number },
    maxEntries = 500,
  ) => {
    const params = new URLSearchParams();
    if (typeof opts === "string") {
      if (opts.trim()) params.set("q", opts.trim());
      if (maxEntries) params.set("max_entries", String(maxEntries));
    } else if (opts) {
      if (opts.q && opts.q.trim()) params.set("q", opts.q.trim());
      if (opts.dir !== undefined) params.set("dir", opts.dir);
      if (opts.maxEntries) params.set("max_entries", String(opts.maxEntries));
    } else if (maxEntries) {
      params.set("max_entries", String(maxEntries));
    }
    const qs = params.toString();
    return request<ProjectTreeResponse>(
      `/admin/projects/${encodeURIComponent(projectId)}/tree${qs ? `?${qs}` : ""}`,
    );
  },
  readProjectFile: (projectId: string, filePath: string) =>
    request<ProjectFileResponse>(
      `/admin/projects/${encodeURIComponent(projectId)}/file?path=${encodeURIComponent(filePath)}`,
    ),
  openProjectInIde: (
    projectId: string,
    target: "vscode" | "cursor" | "finder",
    filePath?: string,
    line?: number,
  ) =>
    request<{ ok: boolean; message: string }>(
      `/admin/projects/${encodeURIComponent(projectId)}/open-ide`,
      {
        method: "POST",
        body: JSON.stringify({ target, path: filePath ?? null, line: line ?? null }),
      },
    ),
  deleteProjectFile: (projectId: string, filePath: string) =>
    request<{ ok: boolean; message: string; path: string }>(
      `/admin/projects/${encodeURIComponent(projectId)}/file-delete`,
      {
        method: "POST",
        body: JSON.stringify({ path: filePath }),
      },
    ),
  renameProjectFile: (projectId: string, filePath: string, newName: string) =>
    request<{ ok: boolean; message: string; path: string }>(
      `/admin/projects/${encodeURIComponent(projectId)}/file-rename`,
      {
        method: "POST",
        body: JSON.stringify({ path: filePath, newName }),
      },
    ),
  createProjectFile: (projectId: string, parentDir: string | null, name: string, isDir: boolean) =>
    request<{ ok: boolean; message: string; path: string }>(
      `/admin/projects/${encodeURIComponent(projectId)}/file-create`,
      {
        method: "POST",
        body: JSON.stringify({ parentDir: parentDir || null, name, isDir }),
      },
    ),
  getProjectGitDiff: (projectId: string) =>
    request<GitDiffResponse>(`/admin/projects/${encodeURIComponent(projectId)}/git-diff`),
  commitProjectChanges: (projectId: string, message: string, paths?: string[]) =>
    request<GitActionResponse>(`/admin/projects/${encodeURIComponent(projectId)}/git-commit`, {
      method: "POST",
      body: JSON.stringify({ message, paths: paths ?? [] }),
    }),
  discardProjectChange: (projectId: string, filePath: string) =>
    request<GitActionResponse>(`/admin/projects/${encodeURIComponent(projectId)}/git-discard`, {
      method: "POST",
      body: JSON.stringify({ path: filePath }),
    }),
  stopProjectTerminal: (projectId: string, runId: string) =>
    request<{ ok: boolean; message: string }>(
      `/admin/projects/${encodeURIComponent(projectId)}/terminal/stop`,
      {
        method: "POST",
        body: JSON.stringify({ runId }),
      },
    ),
  listAssistantMessages: (threadId: string, beforeId?: number, limit = 60) => {
    const params = new URLSearchParams();
    if (beforeId != null) params.set("before_id", String(beforeId));
    if (limit) params.set("limit", String(limit));
    const qs = params.toString();
    return request<{ data: AssistantMessageItem[] }>(
      `/admin/assistant/threads/${encodeURIComponent(threadId)}/messages${qs ? `?${qs}` : ""}`,
    );
  },
  stopAssistantChat: (turnId: string) =>
    request<{ ok: boolean; message: string; count?: number }>("/admin/assistant/chat/stop", {
      method: "POST",
      body: JSON.stringify({ turnId }),
    }),
  rememberAssistantNote: (note: string, tag?: string, agentId?: string | null) =>
    request<{ ok: boolean; message: string; count?: number }>("/admin/assistant/memory/remember", {
      method: "POST",
      body: JSON.stringify({
        note,
        tag: tag ?? null,
        agentId: agentId && agentId !== "shared" ? agentId : null,
      }),
    }),
  searchAssistantMemory: (
    q?: string,
    tab?: string,
    tag?: string,
    limit = 25,
    agentId?: string | null,
  ) => {
    const params = new URLSearchParams();
    if (q && q.trim()) params.set("q", q.trim());
    if (tab && tab !== "all") params.set("tab", tab);
    if (tag && tag.trim()) params.set("tag", tag.trim());
    if (agentId && agentId !== "all") params.set("agentId", agentId);
    if (limit) params.set("limit", String(limit));
    const qs = params.toString();
    return request<MemorySearchResponse>(`/admin/assistant/memory/search${qs ? `?${qs}` : ""}`);
  },
  listSchedules: () => request<{ data: ScheduleEntryItem[] }>("/admin/assistant/schedules"),
  createSchedule: (payload: UpsertSchedulePayload) =>
    request<ScheduleEntryItem>("/admin/assistant/schedules", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
  updateSchedule: (id: string, payload: UpsertSchedulePayload) =>
    request<ScheduleEntryItem>(`/admin/assistant/schedules/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  deleteSchedule: (id: string) =>
    request<{ ok: boolean; message: string }>(`/admin/assistant/schedules/${encodeURIComponent(id)}`, {
      method: "DELETE",
    }),
  toggleSchedule: (id: string, enabled: boolean) =>
    request<ScheduleEntryItem>(`/admin/assistant/schedules/${encodeURIComponent(id)}/toggle`, {
      method: "POST",
      body: JSON.stringify({ enabled }),
    }),
  runScheduleNow: (id: string) =>
    request<{ ok: boolean; message: string }>(`/admin/assistant/schedules/${encodeURIComponent(id)}/run`, {
      method: "POST",
    }),
  listAssistantAsyncJobs: (opts?: { threadId?: string; runningOnly?: boolean }) => {
    const params = new URLSearchParams();
    if (opts?.threadId) params.set("threadId", opts.threadId);
    if (opts?.runningOnly) params.set("runningOnly", "true");
    const qs = params.toString();
    return request<{ object: string; data: AsyncJobItem[] }>(
      `/admin/assistant/async-jobs${qs ? `?${qs}` : ""}`,
    );
  },
  cancelAssistantAsyncJob: (jobId: string) =>
    request<AsyncJobItem>(`/admin/assistant/async-jobs/${encodeURIComponent(jobId)}/cancel`, {
      method: "POST",
    }),
  deleteAssistantThread: (threadId: string) =>
    request<{ ok: boolean; message: string }>(
      `/admin/assistant/threads/${encodeURIComponent(threadId)}`,
      { method: "DELETE" },
    ),
  getAssistantMemory: (scope?: string | null) => {
    const clean = scope?.trim();
    const qs = clean ? `?scope=${encodeURIComponent(clean)}` : "";
    return request<AssistantMemoryFiles>(`/admin/assistant/memory${qs}`);
  },
  saveAssistantMemory: (
    tab: "profile" | "preferences" | "playbook" | "notes",
    content: string,
    scope?: string | null,
  ) =>
    request<AssistantMemoryFiles>("/admin/assistant/memory", {
      method: "PUT",
      body: JSON.stringify({ tab, content, scope: scope ?? null }),
    }),
  listAssistantAudit: () => request<{ data: AssistantAuditEntry[] }>("/admin/assistant/audit"),
  startTelegramPairing: () =>
    request<TelegramPairingState>("/admin/telegram/pair/start", { method: "POST" }),
  getTelegramPairingStatus: () => request<TelegramPairingState>("/admin/telegram/pair/status"),
  cancelTelegramPairing: () =>
    request<TelegramPairingState>("/admin/telegram/pair/cancel", { method: "POST" }),
  openDiagnosticTrace: (entryId: string) =>
    request<{ ok: boolean; message: string }>(
      `/admin/diagnostics/${encodeURIComponent(entryId)}/open-trace`,
      { method: "POST" },
    ),
  snoozeProfileRefreshReminder: (provider: string, profileId: string) =>
    request<{ ok: boolean; message: string }>(
      `/admin/profiles/${provider}/${profileId}/refresh-reminder`,
      { method: "POST" },
    ),
  getUiState: () => request<UiState>("/admin/ui-state"),
  getDashboardSnapshot: () => request<DashboardSnapshot>("/admin/dashboard/snapshot"),
  cancelTurn: (turnId: string) =>
    request<{ ok: boolean; message: string }>("/admin/cancel-turn", {
      method: "POST",
      body: JSON.stringify({ turnId }),
    }),
  saveUiState: (state: UiState) =>
    request<UiState>("/admin/ui-state", { method: "PUT", body: JSON.stringify(state) }),
  getUpdaterSettings: () => request<UpdaterSettings>("/admin/updater/settings"),
  saveUpdaterSettings: (settings: UpdaterSettings) =>
    request<UpdaterSettings>("/admin/updater/settings", {
      method: "PUT",
      body: JSON.stringify(settings),
    }),
  checkForUpdates: () =>
    request<UpdateCheckResult>("/admin/updater/check", { method: "POST" }),
  ignoreUpdateVersion: (version: string | null) =>
    request<UpdaterSettings>("/admin/updater/ignore", {
      method: "POST",
      body: JSON.stringify({ version }),
    }),
};

export interface UiState {
  language: "vi" | "en";
  onboardingCompleted: boolean;
  sidebarOpen: boolean;
  sidebarWidth: number;
  autoStart: boolean;
  themeMode?: "light" | "dark" | "system";
  accent?: "emerald" | "blue" | "indigo" | "rose" | "amber" | "graphite";
  surface?: "default" | "slate" | "warm";
  font?: "system" | "sans" | "mono";
  fontScale?: "compact" | "default" | "comfortable";
}

export interface UiStateUpdatedRealtimeEvent {
  themeMode?: "light" | "dark" | "system";
  accent?: "emerald" | "blue" | "indigo" | "rose" | "amber" | "graphite";
  surface?: "default" | "slate" | "warm";
  font?: "system" | "sans" | "mono";
  fontScale?: "compact" | "default" | "comfortable";
  language?: "vi" | "en";
  sidebarOpen?: boolean;
  sidebarWidth?: number;
}

export interface AgentsUpdatedRealtimeEvent {
  action: "created" | "updated" | "deleted" | string;
  agentId: string;
}

export interface UpdaterSettings {
  channel: "stable" | "beta" | string;
  autoCheck: boolean;
  ignoredVersion: string | null;
  repo: string;
  signingKeyConfigured: boolean;
}

export interface UpdateCheckResult {
  currentVersion: string;
  latestVersion: string | null;
  updateAvailable: boolean;
  ignored: boolean;
  channel: string;
  repo: string;
  releaseUrl: string | null;
  releaseNotes: string | null;
  checkedAtMs: number;
  signingKeyConfigured: boolean;
  statusMessage: string;
}

export interface AssistantConfig {
  enabled: boolean;
  defaultModel: string;
  defaultReasoningEffort?: string | null;
  personaPrompt: string | null;
  maxHistoryTurns: number;
  codexMcpEnabled?: boolean;
  memoryEnabled?: boolean;
  skillsEnabled?: boolean;
  learningToolsEnabled?: boolean;
  securityFullAccess?: boolean;
}

export interface AssistantMemoryFiles {
  profile: string;
  preferences: string;
  notes: string;
  archive?: string;
  scope?: string;
  memoryDir: string;
}

export interface AgentProfileItem {
  id: string;
  name: string;
  icon: string;
  handle: string;
  description: string;
  instructions: string;
  defaultModel?: string | null;
  defaultReasoningEffort?: string | null;
  allowExec: boolean;
  allowDelegate: boolean;
  enabledSkills?: string[] | null;
  enabledMcps?: string[] | null;
  isDefault: boolean;
  telegramDefault: boolean;
  useRootMemory?: boolean;
  builtin: boolean;
}

export interface UpsertAgentPayload {
  id?: string | null;
  name: string;
  icon?: string | null;
  handle?: string | null;
  description?: string | null;
  instructions?: string | null;
  defaultModel?: string | null;
  defaultReasoningEffort?: string | null;
  allowExec?: boolean;
  allowDelegate?: boolean;
  enabledSkills?: string[] | null;
  enabledMcps?: string[] | null;
  isDefault?: boolean;
  telegramDefault?: boolean;
}

export interface McpToolSummary {
  name: string;
  description: string;
}

export interface SystemMcpTool {
  name: string;
  description: string;
}

export interface SystemMcpServer {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  tools: SystemMcpTool[];
}

export interface McpEnvToolStatus {
  available: boolean;
  version?: string | null;
}

export interface McpEnvCheck {
  platform: string;
  node: McpEnvToolStatus;
  npx: McpEnvToolStatus;
  uvx: McpEnvToolStatus;
  git: McpEnvToolStatus;
}

export interface McpCachedInspect {
  ok: boolean;
  serverInfo: string | null;
  tools: McpToolSummary[];
  error: string | null;
  latencyMs: number;
  checkedAtMs: number;
}

export interface McpOAuthStatus {
  state: "none" | "not_logged_in" | "pending" | "connected" | "expired";
  expiresAtMs?: number | null;
  hasRefreshToken: boolean;
  scope?: string | null;
  authorizationServer?: string | null;
  pendingAuthUrl?: string | null;
  pendingRedirectUri?: string | null;
  lastError?: string | null;
}

export interface McpOAuthStartRequest {
  clientId?: string | null;
  clientSecret?: string | null;
  scopes?: string[] | null;
  openBrowser?: boolean;
}

export interface McpOAuthStartResponse {
  serverName: string;
  status: McpOAuthStatus;
  authUrl: string;
  redirectUri: string;
  browserOpened: boolean;
}

export interface McpOAuthCompleteRequest {
  callbackUrl?: string | null;
  code?: string | null;
  state?: string | null;
}

export interface McpServer {
  name: string;
  enabled: boolean;
  transport: "stdio" | "http";
  command: string | null;
  args: string[];
  cwd?: string | null;
  url: string | null;
  env: Record<string, string>;
  headers: Record<string, string>;
  bearerTokenEnvVar?: string | null;
  policy: "ask" | "allow" | "deny";
  timeoutSec: number | null;
  managedByHub: boolean;
  lastInspect?: McpCachedInspect | null;
  oauthStatus?: McpOAuthStatus | null;
}

export interface McpInspectResult {
  ok: boolean;
  serverName: string;
  transport: string;
  serverInfo: string | null;
  tools: string[];
  toolDetails?: McpToolSummary[];
  error: string | null;
  latencyMs: number;
}

export interface ExternalMcpSource {
  sourceId: string;
  label: string;
  path: string;
  servers: Array<{
    name: string;
    transport: "stdio" | "http";
    summary: string;
    alreadyInstalled: boolean;
  }>;
}

export interface PersonalizationConfig {
  userName: string;
  preferredLanguage: string;
  tone: string;
  customInstructions: string;
  memoryHint: string;
  memoryEnabled: boolean;
}

export interface SkillsSnapshot {
  skills: Array<{
    id: string;
    name: string;
    description: string;
    path: string;
    source: string;
    enabled: boolean;
    bundled: boolean;
  }>;
  extraDirs: string[];
  bundledDir: string;
  suggestedDirs?: Array<{
    path: string;
    expandedPath: string;
    skillCount: number;
    alreadyAdded: boolean;
  }>;
  promptPreview?: string;
}

export interface AssistantThread {
  threadId: string;
  title: string;
  source?: string;
  lastModel: string;
  reasoningEffort?: string | null;
  pinned?: boolean;
  messageCount: number;
  projectId?: string | null;
  parentThreadId?: string | null;
  forkedFromMessageId?: number | null;
  forkedFromModel?: string | null;
  agentId?: string | null;
  createdAtMs?: number;
  updatedAtMs: number;
}

export interface AssistantProjectItem {
  id: string;
  name: string;
  rootPath: string;
  defaultModel?: string | null;
  defaultAgentId?: string | null;
  pinned: boolean;
  exists: boolean;
  gitBranch?: string | null;
  dirtyCount: number;
  threadCount: number;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface ProjectTreeEntry {
  path: string;
  name: string;
  isDir: boolean;
  depth: number;
  sizeBytes: number;
  hasChildren?: boolean;
  muted?: boolean;
}

export interface ProjectTreeResponse {
  projectId: string;
  projectName: string;
  rootPath: string;
  truncated: boolean;
  entries: ProjectTreeEntry[];
}

export interface ProjectFileResponse {
  relativePath: string;
  absolutePath: string;
  fileName: string;
  language: string;
  mimeType?: string;
  content: string;
  lineCount: number;
  sizeBytes: number;
  truncated: boolean;
  isBinary: boolean;
}

export interface GitDiffFileItem {
  path: string;
  status: "M" | "A" | "D" | "R" | "?" | string;
  staged: boolean;
  added: number;
  deleted: number;
  diff: string;
}

export interface GitDiffResponse {
  isGitRepo: boolean;
  branch?: string | null;
  totalAdded: number;
  totalDeleted: number;
  files: GitDiffFileItem[];
}

export interface GitActionResponse {
  ok: boolean;
  message: string;
  output: string;
}

export interface TerminalStreamCallbacks {
  onMeta?: (meta: { runId: string; cwd: string }) => void;
  onStdout?: (line: string) => void;
  onStderr?: (line: string) => void;
  onExit?: (ev: { code: number | null; cancelled: boolean; timedOut: boolean; cwd: string }) => void;
  onError?: (message: string) => void;
}

export interface ChatAttachmentItem {
  relativePath: string;
  fileName: string;
  kind: "image" | "file" | string;
  mimeType: string;
  caption?: string | null;
  sizeBytes: number;
  /** URL preview cục bộ (data: / blob:) chỉ dùng ở client cho tin nhắn lạc quan. */
  previewUrl?: string | null;
}

export type StepChecklistStatus = "pending" | "in_progress" | "done" | "failed";

export interface StepChecklistItem {
  title: string;
  status: StepChecklistStatus;
  elapsedMs?: number | null;
  startedAtMs?: number | null;
}

export interface ToolExecutionEventItem {
  step: number;
  toolName: string;
  ok: boolean;
  summary: string;
  target?: string | null;
  checklistStepIndex?: number | null;
  durationMs?: number | null;
}

export interface AssistantMessageItem {
  id: number;
  threadId: string;
  role: "user" | "assistant" | string;
  source: string;
  content: string;
  toolSummary?: string | null;
  attachments: ChatAttachmentItem[];
  model?: string | null;
  reasoningEffort?: string | null;
  workedMs?: number | null;
  inputTokens?: number | null;
  outputTokens?: number | null;
  generationMs?: number | null;
  outputTokensPerSec?: number | null;
  createdAtMs: number;
  /** Trạng thái gửi cục bộ chỉ dùng ở client cho tin nhắn lạc quan. */
  sendStatus?: "sending" | "error";
  sendError?: string | null;
  retryPayload?: {
    message: string;
    images: DesktopImageInput[];
    skillNames: string[];
    referencedFiles?: string[];
    referencedThreads?: string[];
    quotes?: DesktopChatQuoteInput[];
  } | null;
}

export interface DesktopImageInput {
  name: string;
  mimeType?: string | null;
  dataUrl: string;
}

export interface DesktopChatQuoteInput {
  messageId?: number | null;
  role?: string | null;
  authorLabel?: string | null;
  text: string;
}

export interface DesktopChatSendPayload {
  threadId: string;
  message: string;
  model?: string | null;
  reasoningEffort?: string | null;
  skillNames?: string[];
  images?: DesktopImageInput[];
  projectId?: string | null;
  agentId?: string | null;
  referencedFiles?: string[];
  referencedThreads?: string[];
  quotes?: DesktopChatQuoteInput[];
}

export interface SideQuestionTurnItem {
  role: "user" | "assistant";
  content: string;
}

export interface DesktopSideQuestionPayload {
  threadId?: string | null;
  anchorMessageId?: number | null;
  selectedText: string;
  question: string;
  model?: string | null;
  reasoningEffort?: string | null;
  history?: SideQuestionTurnItem[];
}

export interface DesktopSideQuestionFinalEvent {
  turnId: string;
  content: string;
  model: string;
  reasoningEffort: string;
  workedMs: number;
  inputTokens?: number | null;
  outputTokens?: number | null;
  generationMs?: number | null;
  outputTokensPerSec?: number | null;
}

export interface DesktopSideQuestionStreamCallbacks {
  onMeta?: (meta: { turnId: string }) => void;
  onPhase?: (ev: { phase: string; label: string }) => void;
  onFinal?: (res: DesktopSideQuestionFinalEvent) => void;
  onError?: (message: string) => void;
}

export interface PromoteSideQuestionPayload {
  parentThreadId?: string | null;
  projectId?: string | null;
  anchorMessageId?: number | null;
  anchorAuthorLabel?: string | null;
  anchorRole?: string | null;
  selectedText: string;
  title?: string | null;
  model?: string | null;
  reasoningEffort?: string | null;
  turns: SideQuestionTurnItem[];
}

export interface DesktopChatFinalEvent {
  turnId: string;
  threadId: string;
  agentId?: string;
  userMessageId?: number | null;
  messageId?: number | null;
  content: string;
  model: string;
  reasoningEffort: string;
  workedMs: number;
  inputTokens?: number | null;
  outputTokens?: number | null;
  generationMs?: number | null;
  outputTokensPerSec?: number | null;
  attachments: ChatAttachmentItem[];
  toolEvents: ToolExecutionEventItem[];
  steps?: StepChecklistItem[];
}

export interface DesktopChatStreamCallbacks {
  onMeta?: (meta: { turnId: string; threadId: string }) => void;
  onPhase?: (ev: { phase: string; label: string }) => void;
  onFocus?: (ev: { text: string }) => void;
  onSteps?: (ev: { steps: StepChecklistItem[] }) => void;
  onToolStart?: (ev: {
    step: number;
    toolName: string;
    target?: string | null;
    checklistStepIndex?: number | null;
  }) => void;
  onToolDone?: (ev: ToolExecutionEventItem) => void;
  onUserAttachments?: (atts: ChatAttachmentItem[]) => void;
  onAttachment?: (att: ChatAttachmentItem) => void;
  onFinal?: (res: DesktopChatFinalEvent) => void;
  onError?: (message: string) => void;
}

export interface ActiveAssistantTurnItem {
  threadId: string;
  turnId: string;
  source: string;
  model: string;
  startedAtMs: number;
  phase?: string | null;
  focus?: string | null;
  steps: StepChecklistItem[];
  tools: ToolExecutionEventItem[];
  runningTool?: {
    step: number;
    toolName: string;
    target?: string | null;
    checklistStepIndex?: number | null;
  } | null;
  attachments: ChatAttachmentItem[];
}

export interface AsyncJobItem {
  id: string;
  threadId: string;
  originTurnId?: string;
  purpose?: string | null;
  cmd: string;
  workdir: string;
  pid?: number | null;
  status: "running" | "completed" | "failed" | "timed_out" | "canceled" | "interrupted" | string;
  exitCode?: number | null;
  outputTail: string;
  notifyEach?: boolean;
  startedAtMs: number;
  finishedAtMs?: number | null;
  elapsedMs?: number | null;
  timeoutSecs: number;
}

export interface AssistantRealtimeCallbacks {
  onSnapshot?: (ev: { activeTurns: ActiveAssistantTurnItem[]; asyncJobs: AsyncJobItem[] }) => void;
  onTurnStarted?: (ev: {
    threadId: string;
    turnId: string;
    source: string;
    model: string;
    startedAtMs: number;
    userMessage?: AssistantMessageItem | null;
    focus?: string | null;
  }) => void;
  onAsyncJobUpdated?: (ev: { job: AsyncJobItem }) => void;
  onUiStateUpdated?: (ev: UiStateUpdatedRealtimeEvent) => void;
  onAgentsUpdated?: (ev: AgentsUpdatedRealtimeEvent) => void;
  onNotificationsUpdated?: (ev: NotificationSettings) => void;
  onPhase?: (ev: { threadId: string; turnId: string; phase: string; label: string }) => void;
  onFocus?: (ev: { threadId: string; turnId: string; text: string }) => void;
  onSteps?: (ev: { threadId: string; turnId: string; steps: StepChecklistItem[] }) => void;
  onToolStart?: (ev: {
    threadId: string;
    turnId: string;
    step: number;
    toolName: string;
    target?: string | null;
    checklistStepIndex?: number | null;
  }) => void;
  onToolDone?: (
    ev: ToolExecutionEventItem & { threadId: string; turnId: string },
  ) => void;
  onAttachment?: (ev: { threadId: string; turnId: string; attachment: ChatAttachmentItem }) => void;
  onTurnFinished?: (ev: {
    threadId: string;
    turnId: string;
    source: string;
    ok: boolean;
    cancelled?: boolean;
    assistantMessage?: AssistantMessageItem | null;
    error?: string | null;
  }) => void;
  onState?: (state: DashboardStreamState) => void;
}

export interface MemorySearchHitItem {
  entryId: number;
  tab: string;
  tag: string;
  status: string;
  content: string;
  updatedAtMs: number;
}

export interface MemorySearchResponse {
  object: string;
  data: MemorySearchHitItem[];
  archive: string;
}

export interface ScheduleEntryItem {
  id: string;
  title: string;
  cronOrTime: string;
  timezone: string;
  prompt: string;
  enabled: boolean;
  model?: string | null;
  agentId?: string | null;
  preScript?: string | null;
  preCommand?: string | null;
  targetThreadId?: string | null;
  deliveryMode: "telegram" | "desktop_only" | string;
  deliveryChatId?: number | null;
  deliveryTopicId?: number | null;
  graceMinutes: number;
  allowExec: boolean;
  nextRunAtMs?: number | null;
  lastRunAtMs?: number | null;
  lastStatus?: string | null;
  lastError?: string | null;
  failureStreak: number;
  runCount: number;
}

export interface UpsertSchedulePayload {
  title: string;
  cronOrTime: string;
  timezone?: string | null;
  prompt: string;
  model?: string | null;
  agentId?: string | null;
  preScript?: string | null;
  preCommand?: string | null;
  targetThreadId?: string | null;
  deliveryMode?: string | null;
  deliveryChatId?: number | null;
  deliveryTopicId?: number | null;
  graceMinutes?: number | null;
  allowExec: boolean;
  enabled: boolean;
}

export interface AssistantAuditEntry {
  id: string;
  timestampMs: number;
  source: string;
  action: string;
  detail: string;
  ok: boolean;
}

export interface TelegramPairingState {
  active: boolean;
  code: string | null;
  expiresAtMs: number | null;
  pairedChatId: number | null;
}

export interface DoctorReport {
  ok: boolean;
  os: string;
  hubHome: string;
  browserCount: number;
  profileCount: number;
  codexConnected: boolean;
  codexConfigPath: string;
  activeTurns: number;
  warnings: string[];
}

export interface StorageReport {
  hubHome: string;
  totalBytes: number;
  profilesBytes: number;
  cacheBytes: number;
  logsBytes: number;
  browserBytes: number;
  sttModelsBytes?: number;
  ttsModelsBytes?: number;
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
  systemCpuPercent?: number;
  processCpuPercent?: number;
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
  avgOutputTokensPerSec?: number | null;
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

export interface DashboardGateway {
  status: string;
  port: number;
  uptimeSec: number;
  draining: boolean;
  startupError: string | null;
  codexConnected: boolean;
  codexBaseUrl: string | null;
  maxConcurrentTurnsPerProfile: number;
}

export interface DashboardAlert {
  code:
    | "port_conflict"
    | "chrome_missing"
    | "profile_blocked_captcha"
    | "profile_signed_out"
    | "profile_quota_exhausted"
    | "zombie_detected"
    | "high_cache"
    | "codex_disconnected"
    | string;
  severity: "error" | "warning" | string;
  message: string;
  provider: string | null;
  profileId: string | null;
  action:
    | "open_setup"
    | "install_browser"
    | "show_browser"
    | "sign_in"
    | "refresh_limits"
    | "clear_cache"
    | "connect_codex"
    | string;
}

export interface DashboardLiveTurn {
  turnId: string;
  provider: string;
  profileId: string;
  modelSlug: string;
  state:
    | "queued"
    | "acquiring"
    | "navigating"
    | "selecting_model"
    | "submitting"
    | "generating"
    | "extracting"
    | string;
  queuePosition: number | null;
  elapsedMs: number;
  acquireMs: number | null;
  modelSelectMs: number | null;
  startedAtMs: number;
  clientType: "codex" | "assistant" | "api" | string;
}

export interface DashboardProfileHealth {
  provider: string;
  id: string;
  status: string;
  resetAtMs: number | null;
  activeTabs: number;
  lastUsedAtMs: number | null;
  sessionRefreshDue: boolean;
  windowMode?: "headed" | "headless-new" | null;
  preferHeaded?: boolean;
  disableImageGeneration?: boolean;
}

export interface DashboardResources {
  rustRssMb: number;
  rustCpuPct: number;
  chromeRssMb: number;
  chromeCpuPct: number;
  chromeProcs: number;
  renderers: number;
  heavyRenderers: number;
  extensionProcs: number;
  defunctCount: number;
  cacheBytes: number;
  webviewRssMb?: number;
  webviewCpuPct?: number;
  webviewProcs?: number;
  webviewTabs?: number;
}

export interface DashboardTodayStats {
  totalTurns: number;
  okCount: number;
  errorCount: number;
  blockedCount: number;
  successRatePct: number;
  avgTotalTurnMs: number;
  totalTokens: number;
  chatRequests: number;
  imageRequests: number;
  ttsRequests: number;
}

export interface DashboardRecentEvent {
  timestampMs: number;
  rpId: string;
  status: string;
  category: string;
  provider: string;
  profileId: string;
  modelSlug: string;
  totalMs: number | null;
  extractionSource: string | null;
  hasEnvelope: boolean;
}

export interface DashboardAssistant {
  enabled: boolean;
  telegramRunning: boolean;
  threadsCount: number;
}

export interface DashboardSnapshot {
  generatedAtMs: number;
  gateway: DashboardGateway;
  alerts: DashboardAlert[];
  liveTurns: DashboardLiveTurn[];
  profiles: DashboardProfileHealth[];
  resources: DashboardResources;
  todayStats: DashboardTodayStats;
  recentEvents: DashboardRecentEvent[];
  assistant: DashboardAssistant;
}

export type DashboardStreamState = "connecting" | "live" | "polling" | "offline";

function sleepAbortable(ms: number, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const timer = window.setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    const onAbort = () => {
      window.clearTimeout(timer);
      resolve();
    };
    signal.addEventListener("abort", onAbort, { once: true });
  });
}

function parseSseFrames(buffer: string): { frames: Array<{ event: string; data: string }>; rest: string } {
  const frames: Array<{ event: string; data: string }> = [];
  let cursor = 0;
  while (cursor < buffer.length) {
    const lfSep = buffer.indexOf("\n\n", cursor);
    const crlfSep = buffer.indexOf("\r\n\r\n", cursor);
    let sepIdx = -1;
    let sepLen = 0;
    if (lfSep !== -1 && (crlfSep === -1 || lfSep < crlfSep)) {
      sepIdx = lfSep;
      sepLen = 2;
    } else if (crlfSep !== -1) {
      sepIdx = crlfSep;
      sepLen = 4;
    }
    if (sepIdx === -1) break;
    const rawFrame = buffer.slice(cursor, sepIdx);
    cursor = sepIdx + sepLen;
    let eventName = "message";
    const dataLines: string[] = [];
    for (const line of rawFrame.split(/\r?\n/)) {
      if (!line || line.startsWith(":")) continue;
      if (line.startsWith("event:")) {
        eventName = line.slice(6).trim();
      } else if (line.startsWith("data:")) {
        dataLines.push(line.slice(5).trimStart());
      }
    }
    if (dataLines.length > 0) {
      frames.push({ event: eventName, data: dataLines.join("\n") });
    }
  }
  return { frames, rest: buffer.slice(cursor) };
}

/**
 * Kết nối SSE `GET /admin/dashboard/events` qua `fetch` (hỗ trợ header `Authorization: Bearer`).
 * Tự động fallback sang poll nhẹ 5s + backoff thử nối lại khi stream rớt, và đóng sạch ngay khi `signal.aborted`.
 */
export function subscribeDashboardEvents(
  handlers: {
    onSnapshot: (snap: DashboardSnapshot) => void;
    onState?: (state: DashboardStreamState) => void;
  },
  signal: AbortSignal,
): void {
  const run = async () => {
    let backoffMs = 2000;
    while (!signal.aborted) {
      handlers.onState?.("connecting");
      let reader: ReadableStreamDefaultReader<Uint8Array> | null = null;
      const onAbort = () => {
        void reader?.cancel().catch(() => undefined);
      };
      signal.addEventListener("abort", onAbort, { once: true });
      try {
        const { baseUrl, controlToken } = await ensureGatewayInfo();
        if (signal.aborted) return;
        const headers: Record<string, string> = { accept: "text/event-stream" };
        if (controlToken) headers.authorization = `Bearer ${controlToken}`;
        const resp = await fetch(`${baseUrl}/admin/dashboard/events`, {
          method: "GET",
          headers,
          signal,
        });
        if (!resp.ok || !resp.body) {
          throw new Error(`HTTP ${resp.status}`);
        }
        handlers.onState?.("live");
        backoffMs = 2000;
        reader = resp.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        while (!signal.aborted) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          const parsed = parseSseFrames(buffer);
          buffer = parsed.rest;
          for (const frame of parsed.frames) {
            if (frame.event === "snapshot") {
              try {
                handlers.onSnapshot(JSON.parse(frame.data) as DashboardSnapshot);
              } catch {
                // Bỏ qua frame lỗi cú pháp.
              }
            }
          }
        }
      } catch {
        if (signal.aborted) return;
        handlers.onState?.("polling");
        try {
          const snap = await hubApi.getDashboardSnapshot();
          if (!signal.aborted) handlers.onSnapshot(snap);
        } catch {
          if (!signal.aborted) handlers.onState?.("offline");
        }
      } finally {
        signal.removeEventListener("abort", onAbort);
        try {
          reader?.releaseLock();
        } catch {
          // Reader đã hủy.
        }
      }
      if (signal.aborted) return;
      await sleepAbortable(Math.max(backoffMs, 5000), signal);
      backoffMs = Math.min(15000, backoffMs * 2);
    }
  };
  void run();
}

/**
 * Gửi câu hỏi bên lề (`Side Question`) qua SSE `POST /admin/assistant/side-question`.
 * Luôn chạy text-only và ephemeral trên backend để không làm bẩn luồng chính hay Web Recents.
 */
export async function streamAssistantSideQuestion(
  payload: DesktopSideQuestionPayload,
  callbacks: DesktopSideQuestionStreamCallbacks,
  signal?: AbortSignal,
): Promise<void> {
  const { baseUrl, controlToken } = await ensureGatewayInfo();
  const headers: Record<string, string> = {
    "content-type": "application/json",
    accept: "text/event-stream",
  };
  if (controlToken) headers.authorization = `Bearer ${controlToken}`;

  const resp = await fetch(`${baseUrl}/admin/assistant/side-question`, {
    method: "POST",
    headers,
    body: JSON.stringify(payload),
    signal,
  });
  if (!resp.ok || !resp.body) {
    let errText = `HTTP ${resp.status}`;
    try {
      const data = await resp.json();
      if (data?.error?.message) errText = data.error.message;
    } catch {
      // Giữ thông báo HTTP mặc định.
    }
    throw new Error(errText);
  }

  const reader = resp.body.getReader();
  const onAbort = () => {
    void reader.cancel().catch(() => undefined);
  };
  signal?.addEventListener("abort", onAbort, { once: true });
  const decoder = new TextDecoder();
  let buffer = "";
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const parsed = parseSseFrames(buffer);
      buffer = parsed.rest;
      for (const frame of parsed.frames) {
        try {
          const obj = JSON.parse(frame.data);
          switch (frame.event) {
            case "meta":
              callbacks.onMeta?.(obj);
              break;
            case "phase":
              callbacks.onPhase?.(obj);
              break;
            case "final":
              callbacks.onFinal?.(obj);
              break;
            case "error":
              callbacks.onError?.(obj?.message ?? "Lỗi xử lý câu hỏi bên lề.");
              break;
            default:
              break;
          }
        } catch {
          // Bỏ qua frame lỗi cú pháp JSON.
        }
      }
    }
  } finally {
    signal?.removeEventListener("abort", onAbort);
  }
}

/**
 * Gửi tin nhắn Desktop Chat qua SSE `POST /admin/assistant/chat/send` (kèm Bearer token).
 */
export async function streamAssistantChat(
  payload: DesktopChatSendPayload,
  callbacks: DesktopChatStreamCallbacks,
  signal?: AbortSignal,
): Promise<void> {
  const { baseUrl, controlToken } = await ensureGatewayInfo();
  const headers: Record<string, string> = {
    "content-type": "application/json",
    accept: "text/event-stream",
  };
  if (controlToken) headers.authorization = `Bearer ${controlToken}`;

  const resp = await fetch(`${baseUrl}/admin/assistant/chat/send`, {
    method: "POST",
    headers,
    body: JSON.stringify(payload),
    signal,
  });
  if (!resp.ok || !resp.body) {
    let errText = `HTTP ${resp.status}`;
    try {
      const data = await resp.json();
      if (data?.error?.message) errText = data.error.message;
    } catch {
      // Giữ thông báo HTTP mặc định.
    }
    throw new Error(errText);
  }

  const reader = resp.body.getReader();
  const onAbort = () => {
    void reader.cancel().catch(() => undefined);
  };
  signal?.addEventListener("abort", onAbort, { once: true });
  const decoder = new TextDecoder();
  let buffer = "";
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const parsed = parseSseFrames(buffer);
      buffer = parsed.rest;
      for (const frame of parsed.frames) {
        try {
          const obj = JSON.parse(frame.data);
          switch (frame.event) {
            case "meta":
              callbacks.onMeta?.(obj);
              break;
            case "phase":
              callbacks.onPhase?.(obj);
              break;
            case "focus":
              callbacks.onFocus?.(obj);
              break;
            case "steps":
              if (Array.isArray(obj?.steps)) {
                callbacks.onSteps?.({ steps: obj.steps });
              }
              break;
            case "tool_start":
              callbacks.onToolStart?.(obj);
              break;
            case "tool_done":
              callbacks.onToolDone?.(obj);
              break;
            case "user_attachments":
              if (Array.isArray(obj?.attachments)) {
                callbacks.onUserAttachments?.(obj.attachments);
              }
              break;
            case "attachment":
              callbacks.onAttachment?.(obj);
              break;
            case "final":
              callbacks.onFinal?.(obj);
              break;
            case "error":
              callbacks.onError?.(obj?.message ?? "Lỗi xử lý tin nhắn.");
              break;
            default:
              break;
          }
        } catch {
          // Bỏ qua frame lỗi cú pháp JSON.
        }
      }
    }
  } finally {
    signal?.removeEventListener("abort", onAbort);
    try {
      reader.releaseLock();
    } catch {
      // Reader đã hủy.
    }
  }
}

/**
 * Đăng ký SSE `GET /admin/assistant/events` để đồng bộ realtime tin nhắn và tiến độ
 * Telegram ↔ Desktop ↔ Cron. Tự động kết nối lại với backoff khi rớt mạng.
 */
export function subscribeAssistantEvents(
  callbacks: AssistantRealtimeCallbacks,
  signal: AbortSignal,
): void {
  const run = async () => {
    let backoffMs = 2000;
    while (!signal.aborted) {
      callbacks.onState?.("connecting");
      let reader: ReadableStreamDefaultReader<Uint8Array> | null = null;
      const onAbort = () => {
        void reader?.cancel().catch(() => undefined);
      };
      signal.addEventListener("abort", onAbort, { once: true });
      try {
        const { baseUrl, controlToken } = await ensureGatewayInfo();
        if (signal.aborted) return;
        const headers: Record<string, string> = { accept: "text/event-stream" };
        if (controlToken) headers.authorization = `Bearer ${controlToken}`;
        const resp = await fetch(`${baseUrl}/admin/assistant/events`, {
          method: "GET",
          headers,
          signal,
        });
        if (!resp.ok || !resp.body) {
          throw new Error(`HTTP ${resp.status}`);
        }
        callbacks.onState?.("live");
        backoffMs = 2000;
        reader = resp.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        while (!signal.aborted) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          const parsed = parseSseFrames(buffer);
          buffer = parsed.rest;
          for (const frame of parsed.frames) {
            try {
              const obj = JSON.parse(frame.data);
              switch (frame.event) {
                case "snapshot":
                  callbacks.onSnapshot?.({
                    activeTurns: Array.isArray(obj?.activeTurns) ? obj.activeTurns : [],
                    asyncJobs: Array.isArray(obj?.asyncJobs) ? obj.asyncJobs : [],
                  });
                  break;
                case "async_job_updated":
                  if (obj?.job) callbacks.onAsyncJobUpdated?.(obj);
                  break;
                case "turn_started":
                  callbacks.onTurnStarted?.(obj);
                  break;
                case "phase":
                  callbacks.onPhase?.(obj);
                  break;
                case "focus":
                  callbacks.onFocus?.(obj);
                  break;
                case "steps":
                  if (Array.isArray(obj?.steps)) callbacks.onSteps?.(obj);
                  break;
                case "tool_start":
                  callbacks.onToolStart?.(obj);
                  break;
                case "tool_done":
                  callbacks.onToolDone?.(obj);
                  break;
                case "attachment":
                  if (obj?.attachment) callbacks.onAttachment?.(obj);
                  break;
                case "turn_finished":
                  callbacks.onTurnFinished?.(obj);
                  break;
                case "ui_state_updated":
                  callbacks.onUiStateUpdated?.(obj as UiStateUpdatedRealtimeEvent);
                  window.dispatchEvent(new CustomEvent("codex-hub:ui-state-updated", { detail: obj }));
                  break;
                case "agents_updated":
                  callbacks.onAgentsUpdated?.(obj as AgentsUpdatedRealtimeEvent);
                  window.dispatchEvent(new CustomEvent("codex-hub:agents-updated", { detail: obj }));
                  break;
                case "notifications_updated":
                  callbacks.onNotificationsUpdated?.(obj as NotificationSettings);
                  window.dispatchEvent(
                    new CustomEvent("codex-hub:notifications-updated", { detail: obj }),
                  );
                  break;
                default:
                  break;
              }
            } catch {
              // Bỏ qua frame lỗi cú pháp JSON.
            }
          }
        }
      } catch {
        if (signal.aborted) return;
        callbacks.onState?.("offline");
      } finally {
        signal.removeEventListener("abort", onAbort);
        try {
          reader?.releaseLock();
        } catch {
          // Reader đã hủy.
        }
      }
      if (signal.aborted) return;
      await sleepAbortable(backoffMs, signal);
      backoffMs = Math.min(10000, Math.round(backoffMs * 1.6));
    }
  };
  void run();
}

/**
 * Tải tệp media từ `/admin/assistant/media` kèm Bearer token và trả về Object URL an toàn.
 * Caller chịu trách nhiệm gọi `URL.revokeObjectURL(url)` khi unmount.
 */
export async function fetchAssistantMediaBlobUrl(relativePath: string): Promise<string> {
  const { baseUrl, controlToken } = await ensureGatewayInfo();
  const headers: Record<string, string> = {};
  if (controlToken) headers.authorization = `Bearer ${controlToken}`;
  const resp = await fetch(
    `${baseUrl}/admin/assistant/media?path=${encodeURIComponent(relativePath)}`,
    { method: "GET", headers },
  );
  if (!resp.ok) {
    throw new Error(`HTTP ${resp.status}`);
  }
  const blob = await resp.blob();
  return URL.createObjectURL(blob);
}

/**
 * Tải tệp raw media/ảnh từ `/admin/projects/{id}/file-raw` kèm Bearer token và trả về Object URL.
 * Caller chịu trách nhiệm gọi `URL.revokeObjectURL(url)` khi đổi project hoặc unmount.
 */
export async function fetchProjectFileBlobUrl(
  projectId: string,
  relativePath: string,
): Promise<string> {
  const { baseUrl, controlToken } = await ensureGatewayInfo();
  const headers: Record<string, string> = {};
  if (controlToken) headers.authorization = `Bearer ${controlToken}`;
  const resp = await fetch(
    `${baseUrl}/admin/projects/${encodeURIComponent(projectId)}/file-raw?path=${encodeURIComponent(relativePath)}`,
    { method: "GET", headers },
  );
  if (!resp.ok) {
    throw new Error(`HTTP ${resp.status}`);
  }
  const blob = await resp.blob();
  return URL.createObjectURL(blob);
}

/**
 * Mở hộp thoại chọn thư mục gốc của hệ điều hành (Finder trên macOS).
 */
export async function pickProjectFolder(): Promise<string | null> {
  if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
    return null;
  }
  const picked = await invoke<string | null>("pick_project_folder");
  return picked && picked.trim() ? picked.trim() : null;
}

/**
 * Chạy lệnh terminal nhẹ trong thư mục project qua SSE `POST /admin/projects/{id}/terminal/run`.
 */
export async function openExternalUrl(url: string): Promise<void> {
  const trimmed = url.trim();
  if (!trimmed) return;
  try {
    await hubApi.openExternalUrl(trimmed);
  } catch {
    window.open(trimmed, "_blank", "noopener,noreferrer");
  }
}

export async function buildProjectTerminalWsUrl(
  projectId: string,
  opts?: { cols?: number; rows?: number; cwd?: string },
): Promise<string> {
  const { baseUrl, controlToken } = await ensureGatewayInfo();
  const wsBase = baseUrl.replace(/^https:\/\//i, "wss://").replace(/^http:\/\//i, "ws://");
  const params = new URLSearchParams();
  if (controlToken) params.set("token", controlToken);
  if (opts?.cols) params.set("cols", String(opts.cols));
  if (opts?.rows) params.set("rows", String(opts.rows));
  if (opts?.cwd && opts.cwd !== ".") params.set("cwd", opts.cwd);
  const qs = params.toString();
  return `${wsBase}/admin/projects/${encodeURIComponent(projectId)}/terminal/ws${qs ? `?${qs}` : ""}`;
}

export async function fetchTtsSpeechStream(
  body: {
    input: string;
    voice?: string;
    speed?: number;
    response_format?: "pcm" | "wav";
    stream?: boolean;
    preprocess_markdown?: boolean;
  },
  signal?: AbortSignal,
): Promise<Response> {
  const { baseUrl } = await ensureGatewayInfo();
  return fetch(`${baseUrl}/v1/audio/speech`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    signal,
  });
}

export async function buildSttStreamWsUrl(opts?: {
  lang?: string;
  projectId?: string | null;
  agentId?: string | null;
}): Promise<string> {
  const { baseUrl, controlToken } = await ensureGatewayInfo();
  const wsBase = baseUrl.replace(/^https:\/\//i, "wss://").replace(/^http:\/\//i, "ws://");
  const params = new URLSearchParams();
  if (controlToken) params.set("token", controlToken);
  if (opts?.lang) params.set("lang", opts.lang);
  if (opts?.projectId) params.set("project_id", opts.projectId);
  if (opts?.agentId) params.set("agent_id", opts.agentId);
  const qs = params.toString();
  return `${wsBase}/admin/stt/stream${qs ? `?${qs}` : ""}`;
}

export async function streamProjectTerminal(
  projectId: string,
  command: string,
  cwd: string | null,
  callbacks: TerminalStreamCallbacks,
  signal?: AbortSignal,
): Promise<void> {
  const { baseUrl, controlToken } = await ensureGatewayInfo();
  const headers: Record<string, string> = {
    "content-type": "application/json",
    accept: "text/event-stream",
  };
  if (controlToken) headers.authorization = `Bearer ${controlToken}`;

  const resp = await fetch(
    `${baseUrl}/admin/projects/${encodeURIComponent(projectId)}/terminal/run`,
    {
      method: "POST",
      headers,
      body: JSON.stringify({ command, cwd }),
      signal,
    },
  );
  if (!resp.ok || !resp.body) {
    let errText = `HTTP ${resp.status}`;
    try {
      const data = await resp.json();
      if (data?.error?.message) errText = data.error.message;
    } catch {
      // Giữ thông báo mặc định.
    }
    throw new Error(errText);
  }

  const reader = resp.body.getReader();
  const onAbort = () => {
    void reader.cancel().catch(() => undefined);
  };
  signal?.addEventListener("abort", onAbort, { once: true });
  const decoder = new TextDecoder();
  let buffer = "";
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const parsed = parseSseFrames(buffer);
      buffer = parsed.rest;
      for (const frame of parsed.frames) {
        try {
          const obj = JSON.parse(frame.data);
          switch (frame.event) {
            case "meta":
              callbacks.onMeta?.(obj);
              break;
            case "stdout":
              callbacks.onStdout?.(String(obj?.line ?? ""));
              break;
            case "stderr":
              callbacks.onStderr?.(String(obj?.line ?? ""));
              break;
            case "exit":
              callbacks.onExit?.(obj);
              break;
            case "error":
              callbacks.onError?.(String(obj?.message ?? "Lỗi thực thi lệnh."));
              break;
            default:
              break;
          }
        } catch {
          // Bỏ qua frame lỗi cú pháp JSON.
        }
      }
    }
  } finally {
    signal?.removeEventListener("abort", onAbort);
    try {
      reader.releaseLock();
    } catch {
      // Reader đã hủy.
    }
  }
}
