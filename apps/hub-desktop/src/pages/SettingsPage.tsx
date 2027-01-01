import { ReactNode, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  Bell,
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  Cpu,
  Download,
  Globe,
  Layers,
  Mic,
  Palette,
  Pause,
  Play,
  Plug,
  Puzzle,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  Server,
  SlidersHorizontal,
  Sparkles,
  Square,
  Stethoscope,
  Trash2,
  UserCog,
  Volume2,
  Wrench,
  X,
  XCircle,
} from "lucide-react";
import { relaunch } from "@tauri-apps/plugin-process";
import { check as checkTauriUpdate } from "@tauri-apps/plugin-updater";
import {
  DEFAULT_NOTIFICATION_SETTINGS,
  DEFAULT_STT_SETTINGS,
  DEFAULT_TTS_SETTINGS,
  DoctorReport,
  getNotificationPermission,
  HealthzResponse,
  hubApi,
  HubSettings,
  ModelItem,
  NotificationCompletionMode,
  NotificationSettings,
  NotificationSoundMode,
  openNotificationSystemSettings,
  requestNotificationPermission,
  sendTestNotification,
  StorageReport,
  SttSettings,
  SttStatus,
  TtsSettings,
  TtsStatus,
  UiState,
  UpdateCheckResult,
  UpdaterSettings,
} from "../lib/api";
import { LiveVoiceDictation } from "../lib/voiceRecorder";
import { StreamingTtsPlayer, TtsPlaybackState } from "../lib/ttsPlayer";
import { useI18n } from "../lib/i18n";
import {
  ACCENT_PRESETS,
  FontPreset,
  FontScale,
  SurfacePreset,
  ThemeMode,
  useAppearance,
} from "../lib/theme";
import { AssistantPage } from "./AssistantPage";
import type { AppRoute } from "./DashboardPage";
import { EcosystemPage } from "./EcosystemPage";
import { ProvidersPage } from "./ProvidersPage";

export type SettingsSectionId =
  | "general"
  | "appearance"
  | "notifications"
  | "voice"
  | "personalization"
  | "providers"
  | "profiles"
  | "models"
  | "assistant"
  | "mcp"
  | "skills"
  | "gateway"
  | "browser"
  | "integrations"
  | "updates";

function normalizeSectionId(id: SettingsSectionId): SettingsSectionId {
  return id === "profiles" || id === "models" ? "providers" : id;
}

function formatStorageBytes(b: number): string {
  if (b >= 1024 * 1024 * 1024) return `${(b / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  if (b >= 1024 * 1024) return `${(b / (1024 * 1024)).toFixed(1)} MB`;
  if (b >= 1024) return `${(b / 1024).toFixed(1)} KB`;
  return `${b} B`;
}

interface SearchIndexEntry {
  section: SettingsSectionId;
  titleVi: string;
  titleEn: string;
  descVi: string;
  descEn: string;
  keywords: string;
}

const SEARCH_INDEX: SearchIndexEntry[] = [
  {
    section: "general",
    titleVi: "Ngôn ngữ giao diện",
    titleEn: "Interface language",
    descVi: "Tiếng Việt / English",
    descEn: "Vietnamese / English",
    keywords: "language ngon ngu vi en tieng viet english",
  },
  {
    section: "general",
    titleVi: "Tự khởi động cùng hệ điều hành",
    titleEn: "Launch at OS login",
    descVi: "Bật/tắt autoStart khi mở máy",
    descEn: "Toggle gateway autoStart on boot",
    keywords: "autostart startup login boot khoi dong",
  },
  {
    section: "general",
    titleVi: "Mở lại Onboarding",
    titleEn: "Reopen Onboarding",
    descVi: "Chạy lại hướng dẫn 4 bước ban đầu",
    descEn: "Replay initial 4-step setup guide",
    keywords: "onboarding wizard guide huong dan",
  },
  {
    section: "general",
    titleVi: "Phím tắt",
    titleEn: "Keyboard shortcuts",
    descVi: "⌘B, ⌘\\, gõ / trong ô chat",
    descEn: "⌘B, ⌘\\, slash commands",
    keywords: "shortcut hotkey phim tat keyboard",
  },
  {
    section: "appearance",
    titleVi: "Chế độ màu (Color mode)",
    titleEn: "Color mode",
    descVi: "Hệ thống, Sáng hoặc Tối",
    descEn: "System, Light, or Dark",
    keywords: "theme color mode dark light system sang toi",
  },
  {
    section: "appearance",
    titleVi: "Màu nhấn (Accent color)",
    titleEn: "Accent color",
    descVi: "Emerald, Ocean Blue, Indigo, Rose, Amber, Graphite",
    descEn: "Emerald, Ocean Blue, Indigo, Rose, Amber, Graphite",
    keywords: "accent color mau nhan xanh tim vang do xam chatgpt",
  },
  {
    section: "appearance",
    titleVi: "Tông nền (Surface theme)",
    titleEn: "Surface theme",
    descVi: "Trung tính, Slate mát, hoặc Giấy ấm",
    descEn: "Default neutral, Slate, or Warm paper",
    keywords: "surface background nen mau nen slate warm",
  },
  {
    section: "appearance",
    titleVi: "Font chữ & Cỡ chữ",
    titleEn: "Font & text size",
    descVi: "System, Sans, Mono · Gọn, Mặc định, Thoải mái",
    descEn: "System, Sans, Mono · Compact, Default, Comfortable",
    keywords: "font size text co chu phong chu mono",
  },
  {
    section: "notifications",
    titleVi: "Thông báo trên máy tính",
    titleEn: "Desktop notifications",
    descVi: "Thông báo khi trả lời xong, lỗi, lịch chạy tự động, âm thanh & huy hiệu",
    descEn: "Turn completion, error alerts, scheduled jobs, sound & unread badge",
    keywords: "notification noti thong bao desktop banner sound am thanh badge unread dock cron",
  },
  {
    section: "voice",
    titleVi: "Giọng nói (STT)",
    titleEn: "Voice (STT)",
    descVi: "Nhận dạng giọng nói offline",
    descEn: "Offline speech recognition",
    keywords: "voice stt mic micro tinyasr giong noi whisper srt speech",
  },
  {
    section: "voice",
    titleVi: "Đọc phản hồi AI (TTS)",
    titleEn: "AI Read Aloud (TTS)",
    descVi: "Đọc câu trả lời AI offline bằng VieNeu-TTS-Rust 48 kHz",
    descEn: "Offline 48 kHz AI read-aloud powered by VieNeu-TTS-Rust",
    keywords: "voice tts read aloud vieneu doc giong noi speaker loa audio",
  },
  {
    section: "gateway",
    titleVi: "Trạng thái Gateway & Doctor",
    titleEn: "Gateway Status & Doctor",
    descVi: "Drain/Resume, Cancel all turns, kiểm tra sức khỏe",
    descEn: "Drain/Resume, Cancel all turns, health check",
    keywords: "gateway drain resume cancel doctor status suc khoe",
  },
  {
    section: "gateway",
    titleVi: "Cổng máy chủ (Server Port)",
    titleEn: "Server Port",
    descVi: "Cổng HTTP cục bộ (mặc định 17841)",
    descEn: "Local HTTP port (default 17841)",
    keywords: "port cong 17841 host server",
  },
  {
    section: "gateway",
    titleVi: "Model mặc định",
    titleEn: "Default Model",
    descVi: "Chọn model gốc cho mọi lượt mới",
    descEn: "Default model for new turns",
    keywords: "model default gemini chatgpt claude",
  },
  {
    section: "gateway",
    titleVi: "Tên Connector",
    titleEn: "Connector Name",
    descVi: "Tên hiển thị của Gateway",
    descEn: "Display name for the Gateway",
    keywords: "connector name",
  },
  {
    section: "gateway",
    titleVi: "Chế độ tiết kiệm tài nguyên",
    titleEn: "Low-resource mode",
    descVi: "Giới hạn tab Chrome, RAM trống tối thiểu, Stall Timeout",
    descEn: "Tab caps, min free RAM, stall timeout",
    keywords: "low resource ram tab idle timeout hieu nang",
  },
  {
    section: "gateway",
    titleVi: "Tắt âm trình duyệt",
    titleEn: "Mute browser audio",
    descVi: "Tắt âm toàn bộ tab chạy nền",
    descEn: "Mute audio in background tabs",
    keywords: "mute audio sound am thanh",
  },
  {
    section: "browser",
    titleVi: "Browser Engine",
    titleEn: "Browser Engine",
    descVi: "Native WebView, Tự động hoặc Chrome CDP",
    descEn: "Native WebView, Auto, or Chrome CDP",
    keywords: "browser engine webview chrome cdp",
  },
  {
    section: "browser",
    titleVi: "Số lượt chạy song song / profile",
    titleEn: "Max concurrent turns / profile",
    descVi: "Giới hạn 1–4 lượt đồng thời trên cùng profile",
    descEn: "Limit 1–4 concurrent turns per profile",
    keywords: "concurrent parallel song song profile",
  },
  {
    section: "browser",
    titleVi: "Hiện cửa sổ trình duyệt & Lưu lịch sử web",
    titleEn: "Show browser & Saved web chats",
    descVi: "Hiển thị cửa sổ khi chạy lượt, lưu chat trên web",
    descEn: "Show browser window during turns, keep web history",
    keywords: "show browser saved chats lich su web temporary incognito chat tam thoi an danh",
  },
  {
    section: "browser",
    titleVi: "Cờ thử nghiệm (Experimental)",
    titleEn: "Experimental flags",
    descVi: "Bigger context, Skill attachments, Fresh conversation",
    descEn: "Bigger context, Skill attachments, Fresh conversation",
    keywords: "experimental flag bigger context skill fresh thu nghiem",
  },
  {
    section: "integrations",
    titleVi: "Disable Codex auto-compact",
    titleEn: "Disable Codex auto-compact",
    descVi: "Đồng bộ model_auto_compact_token_limit = 0",
    descEn: "Sync model_auto_compact_token_limit = 0",
    keywords: "codex auto compact config toml",
  },
  {
    section: "integrations",
    titleVi: "Gỡ tích hợp Codex CLI",
    titleEn: "Uninstall Codex Integration",
    descVi: "Xóa cấu hình Codex Hub khỏi ~/.codex",
    descEn: "Remove Codex Hub config from ~/.codex",
    keywords: "uninstall disconnect remove codex go ket noi",
  },
  {
    section: "personalization",
    titleVi: "Cá nhân hóa (Personalization)",
    titleEn: "Personalization",
    descVi: "Chỉ dẫn tùy chỉnh, phong cách trả lời cho Codex & Assistant",
    descEn: "Custom instructions and tone for Codex & Assistant",
    keywords: "personalization persona custom prompt ca nhan hoa",
  },
  {
    section: "providers",
    titleVi: "Nhà cung cấp AI",
    titleEn: "AI Providers",
    descVi: "Quản lý tài khoản web AI, đăng nhập, model, Thinking, Failover và sao lưu",
    descEn: "Manage web AI accounts, sign-in, models, Thinking, Failover, and backup",
    keywords: "providers profiles models login account failover backup gemini chatgpt claude aistudio duck m365 thinking tai khoan",
  },
  {
    section: "browser",
    titleVi: "Dung lượng & Dọn Cache",
    titleEn: "Storage & Cache Cleanup",
    descVi: "Dọn cache trình duyệt (giữ nguyên cookie) và xóa thư mục mồ côi",
    descEn: "Clear browser caches (keeps cookies) and remove orphan folders",
    keywords: "storage cache cleanup orphan dung luong don dep",
  },
  {
    section: "integrations",
    titleVi: "Kết nối Codex CLI",
    titleEn: "Codex CLI Connection",
    descVi: "Gắn route ~/.codex/config.toml, chọn Subagents, ngắt kết nối",
    descEn: "Connect ~/.codex/config.toml route, subagents mode, disconnect",
    keywords: "codex cli connect config toml subagents route",
  },
  {
    section: "assistant",
    titleVi: "Cấu hình Trợ lý & Telegram",
    titleEn: "Assistant & Telegram Settings",
    descVi: "Bot token, pairing, model Telegram, quyền Full access & Audit",
    descEn: "Bot token, pairing, Telegram model, Full access & Audit",
    keywords: "assistant telegram bot token pairing audit full access",
  },
  {
    section: "mcp",
    titleVi: "MCP Servers",
    titleEn: "MCP Servers",
    descVi: "Thêm, chỉnh sửa, kiểm thử và bật/tắt MCP servers",
    descEn: "Add, edit, inspect, and toggle MCP servers",
    keywords: "mcp server stdio http tool policy",
  },
  {
    section: "skills",
    titleVi: "Kỹ năng (Skills)",
    titleEn: "Skills",
    descVi: "Quản lý thư mục SKILL.md, đồng bộ và bật/tắt kỹ năng",
    descEn: "Manage SKILL.md folders, sync, and toggle skills",
    keywords: "skills skill md ky nang bundled",
  },
  {
    section: "updates",
    titleVi: "Cập nhật phần mềm",
    titleEn: "Software updates",
    descVi: "Kiểm tra phiên bản mới, kênh stable/beta, GitHub repo",
    descEn: "Check for updates, channel, GitHub repo",
    keywords: "update version release github stable beta cap nhat",
  },
];

function ToggleSwitch({
  checked,
  disabled,
  label,
  onChange,
}: {
  checked: boolean;
  disabled?: boolean;
  label: string;
  onChange: (next: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      className={`ui-switch ${checked ? "checked" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span className="ui-switch-thumb" />
    </button>
  );
}

function SettingRow({
  title,
  desc,
  stacked,
  alignStart,
  children,
}: {
  title: string;
  desc?: string;
  stacked?: boolean;
  alignStart?: boolean;
  children: ReactNode;
}) {
  return (
    <div className={`settings-row ${stacked ? "stacked" : ""} ${alignStart ? "align-start" : ""}`}>
      <div className="settings-row-info">
        <div className="settings-row-title">{title}</div>
        {desc && <div className="settings-row-desc">{desc}</div>}
      </div>
      {stacked ? children : <div className="settings-row-control">{children}</div>}
    </div>
  );
}

function ColorModeCard({
  mode,
  label,
  active,
  onClick,
}: {
  mode: ThemeMode;
  label: string;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      className={`color-mode-card ${active ? "active" : ""}`}
      aria-pressed={active}
      onClick={onClick}
    >
      <span className={`color-mode-thumb ${mode}`} aria-hidden="true">
        {mode === "system" ? (
          <>
            <span className="cm-half light">
              <span className="cm-line short" />
              <span className="cm-line" />
              <span className="cm-line accent" />
            </span>
            <span className="cm-half dark">
              <span className="cm-line short" />
              <span className="cm-line" />
              <span className="cm-line accent" />
            </span>
          </>
        ) : (
          <span className={`cm-half ${mode}`}>
            <span className="cm-line short" />
            <span className="cm-line" />
            <span className="cm-line accent" />
          </span>
        )}
      </span>
      <span>{label}</span>
    </button>
  );
}

export function SettingsPage({
  notify,
  uiState,
  themeMode,
  initialSection,
  onConsumeInitialSection,
  gatewayStartupError,
  onOpenChatThread,
  onChangeThemeMode,
  onChangeUiState,
  onReopenOnboarding,
  onNavigate,
}: {
  notify: (msg: string) => void;
  uiState?: UiState;
  themeMode?: ThemeMode;
  initialSection?: SettingsSectionId | null;
  onConsumeInitialSection?: () => void;
  gatewayStartupError?: string | null;
  onOpenChatThread?: (threadId: string) => void;
  onChangeThemeMode?: (next: ThemeMode) => void;
  onChangeUiState?: (next: UiState) => void;
  onReopenOnboarding?: () => void;
  onNavigate?: (route: AppRoute) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const { appearance, updateAppearance, resetAppearance } = useAppearance();

  const [activeSection, setActiveSection] = useState<SettingsSectionId>("appearance");
  const [searchQuery, setSearchQuery] = useState("");
  const [expOpen, setExpOpen] = useState(false);
  const [confirmDisconnectCodex, setConfirmDisconnectCodex] = useState(false);

  useEffect(() => {
    if (!initialSection) return;
    setSearchQuery("");
    setActiveSection(normalizeSectionId(initialSection));
    onConsumeInitialSection?.();
  }, [initialSection, onConsumeInitialSection]);

  const [settings, setSettings] = useState<HubSettings | null>(null);
  const [savedSettings, setSavedSettings] = useState<HubSettings | null>(null);
  const [models, setModels] = useState<ModelItem[]>([]);
  const [health, setHealth] = useState<HealthzResponse | null>(null);
  const [storage, setStorage] = useState<StorageReport | null>(null);
  const [storageBusy, setStorageBusy] = useState<string | null>(null);
  const [codexStatus, setCodexStatus] = useState<{
    connected: boolean;
    configPath: string;
    currentBaseUrl: string | null;
    expectedBaseUrl: string;
    subagentProtocol: string;
    warning: string | null;
  } | null>(null);
  const [replaceRoute, setReplaceRoute] = useState(true);
  const [subagentMode, setSubagentMode] = useState("compatibility-v1");
  const [codexBusy, setCodexBusy] = useState<string | null>(null);
  const [doctor, setDoctor] = useState<DoctorReport | null>(null);
  const [updater, setUpdater] = useState<UpdaterSettings | null>(null);
  const [updateCheck, setUpdateCheck] = useState<UpdateCheckResult | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [downloadPct, setDownloadPct] = useState<number | null>(null);
  const [saving, setSaving] = useState(false);
  const [notiPermission, setNotiPermission] = useState<"granted" | "denied" | "prompt" | "unknown">("unknown");
  const [notiTesting, setNotiTesting] = useState(false);
  const [sttStatus, setSttStatus] = useState<SttStatus | null>(null);
  const [sttBusyPack, setSttBusyPack] = useState<string | null>(null);
  const [sttTesting, setSttTesting] = useState(false);
  const [sttTestText, setSttTestText] = useState<string>("");
  const sttRecorderRef = useRef<LiveVoiceDictation | null>(null);
  const sttCommittedRef = useRef<string>("");
  const [voiceSubTab, setVoiceSubTab] = useState<"stt" | "tts">(() => {
    try {
      const pending = window.sessionStorage.getItem("codex-hub:voice-tab");
      if (pending === "tts" || pending === "stt") {
        window.sessionStorage.removeItem("codex-hub:voice-tab");
        return pending;
      }
    } catch {
      // Bỏ qua nếu sessionStorage bị hạn chế.
    }
    return "stt";
  });
  const [ttsStatus, setTtsStatus] = useState<TtsStatus | null>(null);
  const [ttsBusy, setTtsBusy] = useState(false);
  const [ttsPreviewState, setTtsPreviewState] = useState<TtsPlaybackState>("idle");
  const ttsPlayerRef = useRef<StreamingTtsPlayer | null>(null);

  const refreshSttStatus = async () => {
    try {
      const s = await hubApi.getSttStatus();
      setSttStatus(s);
    } catch {
      // Giữ trạng thái cũ nếu gateway chưa phản hồi.
    }
  };

  const refreshTtsStatus = async () => {
    try {
      const s = await hubApi.getTtsStatus();
      setTtsStatus(s);
    } catch {
      // Giữ trạng thái cũ nếu gateway chưa phản hồi.
    }
  };

  useEffect(() => {
    void refreshSttStatus();
    void refreshTtsStatus();
    return () => {
      sttRecorderRef.current?.cancel();
      sttRecorderRef.current = null;
      ttsPlayerRef.current?.stop();
      ttsPlayerRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (activeSection === "voice") {
      try {
        const pending = window.sessionStorage.getItem("codex-hub:voice-tab");
        if (pending === "tts" || pending === "stt") {
          window.sessionStorage.removeItem("codex-hub:voice-tab");
          setVoiceSubTab(pending);
        }
      } catch {
        // Bỏ qua nếu không đọc được sessionStorage.
      }
      void refreshSttStatus();
      void refreshTtsStatus();
    }
  }, [activeSection]);

  useEffect(() => {
    if (!ttsBusy) return;
    const id = window.setInterval(() => {
      void refreshTtsStatus();
    }, 700);
    return () => window.clearInterval(id);
  }, [ttsBusy]);

  const currentStt: SttSettings = useMemo(
    () => ({
      ...DEFAULT_STT_SETTINGS,
      ...(settings?.stt ?? {}),
    }),
    [settings?.stt],
  );

  const currentTts: TtsSettings = useMemo(
    () => ({
      ...DEFAULT_TTS_SETTINGS,
      ...(settings?.tts ?? {}),
    }),
    [settings?.tts],
  );

  const saveTtsPatch = async (patch: Partial<TtsSettings>) => {
    if (!settings) return;
    const nextTts: TtsSettings = { ...currentTts, ...patch };
    const nextSettings: HubSettings = { ...settings, tts: nextTts };
    setSettings(nextSettings);
    try {
      const saved = await hubApi.saveSettings(nextSettings);
      setSettings(saved);
      setSavedSettings(saved);
      await refreshTtsStatus();
    } catch (e) {
      setSettings(settings);
      notify((e as Error).message);
    }
  };

  const handleInstallTts = async () => {
    setTtsBusy(true);
    try {
      const res = await hubApi.installTts({ model: currentTts.model || "q8", enable: true });
      setTtsStatus(res.status);
      if (settings) {
        const nextTts: TtsSettings = { ...currentTts, model: res.model, enabled: true };
        setSettings({ ...settings, tts: nextTts });
        setSavedSettings((prev) => (prev ? { ...prev, tts: nextTts } : prev));
      }
      notify(t("settings.voice.ttsInstalledToast"));
    } catch (e) {
      notify((e as Error).message);
      await refreshTtsStatus();
    } finally {
      setTtsBusy(false);
    }
  };

  const handleUninstallTts = async () => {
    ttsPlayerRef.current?.stop();
    setTtsPreviewState("idle");
    setTtsBusy(true);
    try {
      await hubApi.uninstallTts();
      if (settings) {
        const nextTts: TtsSettings = { ...currentTts, enabled: false };
        setSettings({ ...settings, tts: nextTts });
        setSavedSettings((prev) => (prev ? { ...prev, tts: nextTts } : prev));
      }
      await refreshTtsStatus();
      notify(t("settings.voice.ttsUninstalledToast"));
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setTtsBusy(false);
    }
  };

  const handleToggleTtsPreview = async () => {
    if (!ttsPlayerRef.current) {
      ttsPlayerRef.current = new StreamingTtsPlayer();
    }
    if (ttsPreviewState !== "idle") {
      ttsPlayerRef.current.stop();
      setTtsPreviewState("idle");
      return;
    }
    await ttsPlayerRef.current.playVieNeu({
      text: t("settings.voice.ttsPreviewText"),
      voice: currentTts.voice,
      speed: currentTts.speed,
      onStateChange: setTtsPreviewState,
      onError: (msg) => notify(msg),
    });
  };

  const saveSttPatch = async (patch: Partial<SttSettings>) => {
    if (!settings) return;
    const nextStt: SttSettings = { ...currentStt, ...patch };
    const nextSettings: HubSettings = { ...settings, stt: nextStt };
    setSettings(nextSettings);
    try {
      const saved = await hubApi.saveSettings(nextSettings);
      setSettings(saved);
      setSavedSettings(saved);
      await refreshSttStatus();
    } catch (e) {
      setSettings(settings);
      notify((e as Error).message);
    }
  };

  const handleDownloadSttPacks = async (packs?: string[], autoEnable?: boolean) => {
    setSttBusyPack(packs && packs.length === 1 ? packs[0] : "all");
    try {
      const res = await hubApi.downloadSttModels({
        packs,
        enable: autoEnable,
      });
      setSttStatus(res.status);
      if (autoEnable && settings) {
        const nextStt: SttSettings = { ...currentStt, enabled: true };
        setSettings({ ...settings, stt: nextStt });
        setSavedSettings((prev) => (prev ? { ...prev, stt: nextStt } : prev));
      }
      notify(t("settings.voice.downloadedToast"));
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setSttBusyPack(null);
    }
  };

  const handleDeleteSttPack = async (packId: string) => {
    setSttBusyPack(packId);
    try {
      await hubApi.deleteSttPack(packId);
      await refreshSttStatus();
      notify(`${t("settings.voice.deletedToast")}: ${packId}`);
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setSttBusyPack(null);
    }
  };

  const handleToggleTestMic = async () => {
    if (sttTesting && sttRecorderRef.current) {
      const rec = sttRecorderRef.current;
      await rec.finish();
      sttRecorderRef.current = null;
      setSttTesting(false);
      return;
    }
    sttCommittedRef.current = "";
    setSttTestText(t("settings.voice.micListening"));
    setSttTesting(true);
    const rec = new LiveVoiceDictation({
      onPartial: (open, tail) => {
        const draft = [sttCommittedRef.current, open, tail]
          .map((x) => x.trim())
          .filter(Boolean)
          .join(" ");
        setSttTestText(draft || t("settings.voice.micListening"));
      },
      onCommit: (text) => {
        sttCommittedRef.current = [sttCommittedRef.current, text.trim()]
          .filter(Boolean)
          .join(" ");
        setSttTestText(`${t("settings.voice.micResult")}: "${sttCommittedRef.current}"`);
      },
      onError: (msg) => {
        setSttTestText(msg);
        setSttTesting(false);
        sttRecorderRef.current = null;
      },
      onStateChange: (st) => {
        if (st === "idle") {
          setSttTesting(false);
          if (sttCommittedRef.current) {
            setSttTestText(`${t("settings.voice.micResult")}: "${sttCommittedRef.current}"`);
          }
        }
      },
    });
    sttRecorderRef.current = rec;
    await rec.start({ lang: currentStt.defaultLanguage });
  };

  const refreshNotiPermission = async () => {
    setNotiPermission(await getNotificationPermission());
  };

  useEffect(() => {
    void refreshNotiPermission();
    const onFocus = () => void refreshNotiPermission();
    const onNotiUpdated = (ev: Event) => {
      const detail = (ev as CustomEvent<NotificationSettings>).detail;
      if (!detail) return;
      setSettings((prev) => (prev ? { ...prev, notifications: detail } : prev));
      setSavedSettings((prev) => (prev ? { ...prev, notifications: detail } : prev));
    };
    window.addEventListener("focus", onFocus);
    window.addEventListener("codex-hub:notifications-updated", onNotiUpdated);
    return () => {
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("codex-hub:notifications-updated", onNotiUpdated);
    };
  }, []);

  const currentNoti: NotificationSettings = useMemo(
    () => ({
      ...DEFAULT_NOTIFICATION_SETTINGS,
      ...(settings?.notifications ?? {}),
    }),
    [settings?.notifications],
  );

  const saveNotificationsPatch = async (patch: Partial<NotificationSettings>) => {
    if (!settings) return;
    const nextNoti: NotificationSettings = { ...currentNoti, ...patch };
    const nextSettings: HubSettings = { ...settings, notifications: nextNoti };
    setSettings(nextSettings);
    try {
      const saved = await hubApi.saveSettings(nextSettings);
      setSettings(saved);
      setSavedSettings(saved);
    } catch (e) {
      setSettings(settings);
      notify(t("settings.saveErr").replace("{e}", (e as Error).message));
    }
  };

  const load = async () => {
    try {
      const [s, h, u, m, st, cs] = await Promise.all([
        hubApi.getSettings(),
        hubApi.healthz(),
        hubApi.getUpdaterSettings().catch(() => null),
        hubApi.listModels().catch(() => null),
        hubApi.getStorage().catch(() => null),
        hubApi.getCodexStatus().catch(() => null),
      ]);
      setSettings(s);
      setSavedSettings(s);
      setHealth(h);
      if (u) setUpdater(u);
      if (m?.data) setModels(m.data);
      if (st) setStorage(st);
      if (cs) {
        setCodexStatus(cs);
        setSubagentMode(cs.subagentProtocol || "compatibility-v1");
      }
    } catch (e) {
      notify(t("settings.loadErr").replace("{e}", (e as Error).message));
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const isDirty = useMemo(() => {
    if (!settings || !savedSettings) return false;
    return JSON.stringify(settings) !== JSON.stringify(savedSettings);
  }, [settings, savedSettings]);

  const handleSave = async () => {
    if (!settings) return;
    setSaving(true);
    try {
      const saved = await hubApi.saveSettings(settings);
      setSettings(saved);
      setSavedSettings(saved);
      notify(t("settings.saved"));
    } catch (e) {
      notify(t("settings.saveErr").replace("{e}", (e as Error).message));
    } finally {
      setSaving(false);
    }
  };

  const handleInstallUpdate = async () => {
    setInstallingUpdate(true);
    setDownloadPct(0);
    try {
      const update = await checkTauriUpdate();
      if (!update) {
        notify(t("settings.updaterNoAsset"));
        return;
      }
      let downloaded = 0;
      let total = 0;
      await update.downloadAndInstall((event) => {
        if (event.event === "Started") {
          total = event.data.contentLength ?? 0;
          downloaded = 0;
          setDownloadPct(0);
        } else if (event.event === "Progress") {
          downloaded += event.data.chunkLength;
          if (total > 0) {
            setDownloadPct(Math.min(100, Math.round((downloaded / total) * 100)));
          }
        } else if (event.event === "Finished") {
          setDownloadPct(100);
        }
      });
      notify(t("settings.updaterInstalled"));
      await relaunch();
    } catch (e) {
      notify(t("settings.updateErr").replace("{e}", (e as Error).message));
    } finally {
      setInstallingUpdate(false);
      setDownloadPct(null);
    }
  };

  const enabledModels = useMemo(() => {
    const list = models.filter((m) => m.enabled);
    if (settings?.defaultModel && !list.some((m) => m.id === settings.defaultModel)) {
      list.unshift({
        id: settings.defaultModel,
        owned_by: settings.defaultModel.split("/")[0] || "custom",
        display_name: settings.defaultModel,
        priority: 0,
        supports_reasoning: true,
        enabled: true,
      });
    }
    return list;
  }, [models, settings?.defaultModel]);

  const navGroups: Array<{
    label: string;
    items: Array<{ id: SettingsSectionId; label: string; icon: ReactNode }>;
  }> = [
    {
      label: t("settings.group.app"),
      items: [
        { id: "general", label: t("settings.nav.general"), icon: <SlidersHorizontal size={15} /> },
        { id: "appearance", label: t("settings.nav.appearance"), icon: <Palette size={15} /> },
        { id: "notifications", label: t("settings.nav.notifications"), icon: <Bell size={15} /> },
        { id: "voice", label: t("settings.nav.voice"), icon: <Mic size={15} /> },
        {
          id: "personalization",
          label: t("settings.nav.personalization"),
          icon: <UserCog size={15} />,
        },
      ],
    },
    {
      label: t("settings.group.ai"),
      items: [
        { id: "providers", label: t("settings.nav.providers"), icon: <Layers size={15} /> },
        { id: "assistant", label: t("settings.nav.assistant"), icon: <Bot size={15} /> },
      ],
    },
    {
      label: t("settings.group.extensions"),
      items: [
        { id: "mcp", label: t("settings.nav.mcp"), icon: <Wrench size={15} /> },
        { id: "skills", label: t("settings.nav.skills"), icon: <Puzzle size={15} /> },
      ],
    },
    {
      label: t("settings.group.system"),
      items: [
        { id: "gateway", label: t("settings.nav.gateway"), icon: <Server size={15} /> },
        { id: "browser", label: t("settings.nav.browser"), icon: <Globe size={15} /> },
        { id: "integrations", label: t("settings.nav.integrations"), icon: <Plug size={15} /> },
        { id: "updates", label: t("settings.nav.updates"), icon: <Download size={15} /> },
      ],
    },
  ];

  const sectionLabelMap: Record<SettingsSectionId, string> = {
    general: t("settings.nav.general"),
    appearance: t("settings.nav.appearance"),
    notifications: t("settings.nav.notifications"),
    voice: t("settings.nav.voice"),
    personalization: t("settings.nav.personalization"),
    providers: t("settings.nav.providers"),
    profiles: t("settings.nav.providers"),
    models: t("settings.nav.providers"),
    assistant: t("settings.nav.assistant"),
    mcp: t("settings.nav.mcp"),
    skills: t("settings.nav.skills"),
    gateway: t("settings.nav.gateway"),
    browser: t("settings.nav.browser"),
    integrations: t("settings.nav.integrations"),
    updates: t("settings.nav.updates"),
  };

  const isWideSection =
    activeSection === "providers" ||
    activeSection === "profiles" ||
    activeSection === "models" ||
    activeSection === "assistant" ||
    activeSection === "mcp" ||
    activeSection === "skills";

  const trimmedQuery = searchQuery.trim().toLowerCase();
  const searchResults = useMemo(() => {
    if (!trimmedQuery) return [];
    return SEARCH_INDEX.filter((it) => {
      const hay = `${it.titleVi} ${it.titleEn} ${it.descVi} ${it.descEn} ${it.keywords}`.toLowerCase();
      return hay.includes(trimmedQuery);
    });
  }, [trimmedQuery]);

  const resolvedIsDark =
    themeMode === "dark" ||
    (themeMode === "system" &&
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-color-scheme: dark)").matches);

  const isDefaultAppearance =
    appearance.accent === "emerald" &&
    appearance.surface === "default" &&
    appearance.font === "system" &&
    appearance.fontScale === "default";

  return (
    <div className="settings-layout">
      {/* Sidebar trái kiểu ChatGPT */}
      <aside className="settings-sidebar" aria-label={t("settings.title")}>
        {onNavigate && (
          <button
            type="button"
            className="settings-back-btn"
            onClick={() => onNavigate("chat")}
          >
            <ArrowLeft size={15} />
            <span>{t("settings.backToChat")}</span>
          </button>
        )}

        <div className="settings-search-wrap">
          <Search size={13} className="settings-search-icon" />
          <input
            className="input settings-search-input"
            placeholder={t("settings.searchPlaceholder")}
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
          />
          {searchQuery && (
            <button
              type="button"
              className="settings-search-clear"
              aria-label="Clear search"
              onClick={() => setSearchQuery("")}
            >
              <X size={12} />
            </button>
          )}
        </div>

        <nav className="settings-nav-groups">
          {navGroups.map((group) => (
            <div key={group.label} className="settings-nav-group">
              <div className="settings-nav-group-label">{group.label}</div>
              {group.items.map((item) => {
                const active = !trimmedQuery && activeSection === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    className={`settings-nav-item ${active ? "active" : ""}`}
                    aria-current={active ? "true" : undefined}
                    onClick={() => {
                      setSearchQuery("");
                      setActiveSection(item.id);
                    }}
                  >
                    {item.icon}
                    <span>{item.label}</span>
                  </button>
                );
              })}
            </div>
          ))}
        </nav>
      </aside>

      {/* Cột nội dung phải căn giữa max-width 680px */}
      <section className="settings-main">
        {!settings ? (
          <div className="settings-content">
            <div className="settings-page-desc">{t("settings.loadingCfg")}</div>
          </div>
        ) : trimmedQuery ? (
          <div className="settings-content">
            <div className="settings-page-head">
              <h1 className="settings-page-title">{t("settings.searchResultsTitle")}</h1>
              <p className="settings-page-desc">
                {searchResults.length > 0
                  ? `${searchResults.length} ${isVi ? "kết quả cho" : "match(es) for"} “${searchQuery.trim()}”`
                  : t("settings.searchEmpty")}
              </p>
            </div>
            <div className="settings-search-results">
              {searchResults.map((hit) => (
                <button
                  key={`${hit.section}-${hit.titleEn}`}
                  type="button"
                  className="settings-search-hit"
                  onClick={() => {
                    setActiveSection(hit.section);
                    setSearchQuery("");
                  }}
                >
                  <div className="settings-row-info">
                    <div className="settings-row-title">{isVi ? hit.titleVi : hit.titleEn}</div>
                    <div className="settings-row-desc">{isVi ? hit.descVi : hit.descEn}</div>
                  </div>
                  <span className="badge neutral">{sectionLabelMap[hit.section]}</span>
                </button>
              ))}
            </div>
          </div>
        ) : (
          <div className={`settings-content ${isWideSection ? "wide" : ""}`}>
            {/* Cá nhân hóa (nhúng từ EcosystemPage) */}
            {activeSection === "personalization" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.personalization")}</h1>
                  <p className="settings-page-desc">{t("settings.personalizationDesc")}</p>
                </div>
                <EcosystemPage notify={notify} embeddedSection="personalization" />
              </>
            )}

            {/* Nhà cung cấp AI (Hợp nhất Profiles + Models — Master–Detail) */}
            {(activeSection === "providers" ||
              activeSection === "profiles" ||
              activeSection === "models") && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.providers")}</h1>
                  <p className="settings-page-desc">{t("settings.providersDesc")}</p>
                </div>
                <ProvidersPage notify={notify} gatewayStartupError={gatewayStartupError} />
              </>
            )}

            {/* Trợ lý & Telegram (nhúng từ AssistantPage mode="settings") */}
            {activeSection === "assistant" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.assistant")}</h1>
                  <p className="settings-page-desc">{t("settings.assistantDesc")}</p>
                </div>
                <AssistantPage
                  mode="settings"
                  notify={notify}
                  onOpenChatThread={onOpenChatThread}
                />
              </>
            )}

            {/* MCP Servers */}
            {activeSection === "mcp" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.mcp")}</h1>
                  <p className="settings-page-desc">{t("settings.mcpDesc")}</p>
                </div>
                <EcosystemPage notify={notify} embeddedSection="mcp" />
              </>
            )}

            {/* Skills */}
            {activeSection === "skills" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.skills")}</h1>
                  <p className="settings-page-desc">{t("settings.skillsDesc")}</p>
                </div>
                <EcosystemPage notify={notify} embeddedSection="skills" />
              </>
            )}

            {/* 1. Chung */}
            {activeSection === "general" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.general")}</h1>
                  <p className="settings-page-desc">{t("settings.generalDesc")}</p>
                </div>

                <div className="settings-section">
                  <div className="settings-section-label">{t("settings.generalSectionApp")}</div>
                  {uiState && onChangeUiState && (
                    <>
                      <SettingRow title={t("settings.language")}>
                        <select
                          className="select settings-control-select"
                          value={uiState.language}
                          onChange={(e) =>
                            onChangeUiState({
                              ...uiState,
                              language: e.target.value === "en" ? "en" : "vi",
                            })
                          }
                        >
                          <option value="vi">Tiếng Việt</option>
                          <option value="en">English</option>
                        </select>
                      </SettingRow>

                      <SettingRow
                        title={t("settings.autoStart")}
                        desc={t("settings.autoStartDesc")}
                      >
                        <ToggleSwitch
                          checked={uiState.autoStart}
                          label={t("settings.autoStart")}
                          onChange={(next) => onChangeUiState({ ...uiState, autoStart: next })}
                        />
                      </SettingRow>
                    </>
                  )}

                  {onReopenOnboarding && (
                    <SettingRow
                      title={t("settings.reopenOnboarding")}
                      desc={t("settings.reopenOnboardingDesc")}
                    >
                      <button type="button" className="btn" onClick={onReopenOnboarding}>
                        <Sparkles size={13} /> {t("settings.reopenOnboarding")}
                      </button>
                    </SettingRow>
                  )}
                </div>

                <div className="settings-section">
                  <div className="settings-section-label">{t("settings.shortcutsTitle")}</div>
                  <div className="settings-kbd-list">
                    <SettingRow title={t("settings.shortcutSidebar")}>
                      <span className="settings-kbd">⌘B / Ctrl+B</span>
                    </SettingRow>
                    <SettingRow title={t("settings.shortcutSidePane")}>
                      <span className="settings-kbd">⌘\ / Ctrl+\</span>
                    </SettingRow>
                    <SettingRow title={t("settings.shortcutSlash")}>
                      <span className="settings-kbd">/</span>
                    </SettingRow>
                  </div>
                </div>
              </>
            )}

            {/* Giọng nói (2 sub-tabs: STT tinyasr & TTS VieNeu-TTS-Rust) */}
            {activeSection === "voice" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.voice")}</h1>
                  <p className="settings-page-desc">{t("settings.voice.desc")}</p>
                </div>

                <div className="asst-settings-tabs" role="tablist" aria-label={t("settings.nav.voice")}>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={voiceSubTab === "stt"}
                    className={`asst-settings-tab ${voiceSubTab === "stt" ? "active" : ""}`}
                    onClick={() => setVoiceSubTab("stt")}
                  >
                    <Mic size={13} />
                    <span>{t("settings.voice.tabStt")}</span>
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={voiceSubTab === "tts"}
                    className={`asst-settings-tab ${voiceSubTab === "tts" ? "active" : ""}`}
                    onClick={() => setVoiceSubTab("tts")}
                  >
                    <Volume2 size={13} />
                    <span>{t("settings.voice.tabTts")}</span>
                  </button>
                </div>

                {voiceSubTab === "stt" && (
                  <>
                    <div className="settings-section">
                      <div className="settings-section-label">{t("settings.voice.sectionGeneral")}</div>

                  <SettingRow title={t("settings.voice.enable")}>
                    <ToggleSwitch
                      checked={Boolean(currentStt.enabled)}
                      label={t("settings.voice.enable")}
                      onChange={(enabled) => void saveSttPatch({ enabled })}
                    />
                  </SettingRow>

                  <SettingRow title={t("settings.voice.defaultLanguage")}>
                    <select
                      className="select settings-control-select"
                      value={currentStt.defaultLanguage}
                      onChange={(e) => void saveSttPatch({ defaultLanguage: e.target.value })}
                    >
                      <option value="auto">{t("settings.voice.langAuto")}</option>
                      <option value="vi">{t("settings.voice.langVi")}</option>
                      <option value="en">{t("settings.voice.langEn")}</option>
                    </select>
                  </SettingRow>

                  <SettingRow title={t("settings.voice.telegramEcho")}>
                    <ToggleSwitch
                      checked={Boolean(currentStt.telegramEchoTranscript)}
                      label={t("settings.voice.telegramEcho")}
                      onChange={(telegramEchoTranscript) =>
                        void saveSttPatch({ telegramEchoTranscript })
                      }
                    />
                  </SettingRow>
                </div>

                <div className="settings-section">
                  <div className="settings-section-label settings-section-label-row">
                    <span>{t("settings.voice.sectionModels")}</span>
                    {(sttStatus?.packs ?? []).some((p) => !p.installed) && (
                      <button
                        type="button"
                        className="btn primary stt-nowrap-btn"
                        disabled={sttBusyPack !== null}
                        onClick={() => void handleDownloadSttPacks(undefined, true)}
                      >
                        {sttBusyPack === "all"
                          ? t("settings.voice.downloading")
                          : t("settings.voice.downloadDefaults")}
                      </button>
                    )}
                  </div>

                  {(sttStatus?.packs ?? []).map((pack) => {
                    const label =
                      pack.id === "core"
                        ? t("settings.voice.packCore")
                        : pack.id === "vi"
                          ? t("settings.voice.packVi")
                          : pack.id === "en"
                            ? t("settings.voice.packEn")
                            : pack.displayName;
                    const sizeText =
                      pack.installed && pack.sizeBytes > 0
                        ? formatStorageBytes(pack.sizeBytes)
                        : `${pack.estimatedDownloadMb} MB`;
                    const isBusy = sttBusyPack === pack.id || sttBusyPack === "all";
                    return (
                      <div key={pack.id} className="settings-row">
                        <div className="settings-row-info">
                          <div className="settings-stt-pack-title">
                            <span>{label}</span>
                            <span className="settings-stt-pack-size">{sizeText}</span>
                            <span
                              className={`badge stt-nowrap-badge ${pack.installed ? "ready" : "warning"}`}
                            >
                              {pack.installed
                                ? t("settings.voice.installed")
                                : t("settings.voice.notInstalled")}
                            </span>
                          </div>
                        </div>
                        <div className="settings-row-control">
                          {pack.installed ? (
                            pack.required ? (
                              <span className="badge neutral stt-nowrap-badge">
                                {t("settings.voice.required")}
                              </span>
                            ) : (
                              <button
                                type="button"
                                className="btn danger stt-nowrap-btn"
                                disabled={isBusy}
                                onClick={() => void handleDeleteSttPack(pack.id)}
                              >
                                {t("settings.voice.delete")}
                              </button>
                            )
                          ) : (
                            <button
                              type="button"
                              className="btn stt-nowrap-btn"
                              disabled={isBusy}
                              onClick={() =>
                                void handleDownloadSttPacks([pack.id], pack.id !== "core" ? true : undefined)
                              }
                            >
                              {isBusy
                                ? t("settings.voice.downloading")
                                : t("settings.voice.download")}
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>

                    <div className="settings-section">
                      <div className="settings-section-label">{t("settings.voice.sectionMic")}</div>
                      <SettingRow
                        title={t("settings.voice.testMicLabel")}
                        desc={sttTestText || undefined}
                      >
                        <button
                          type="button"
                          className={`btn stt-nowrap-btn ${sttTesting ? "danger" : ""}`}
                          disabled={!sttStatus?.ready}
                          onClick={() => void handleToggleTestMic()}
                        >
                          {sttTesting ? <Square size={12} /> : <Mic size={13} />}
                          {sttTesting ? t("settings.voice.stopMic") : t("settings.voice.testMic")}
                        </button>
                      </SettingRow>
                    </div>
                  </>
                )}

                {voiceSubTab === "tts" && (
                  <>
                    <div className="settings-section">
                      <div className="settings-section-label">{t("settings.voice.sectionGeneral")}</div>

                      <SettingRow title={t("settings.voice.ttsEnable")}>
                        <ToggleSwitch
                          checked={Boolean(currentTts.enabled)}
                          label={t("settings.voice.ttsEnable")}
                          onChange={(enabled) => void saveTtsPatch({ enabled })}
                        />
                      </SettingRow>

                      <SettingRow title={t("settings.voice.ttsVoice")}>
                        <div className="tts-voice-row-ctrl">
                          <select
                            className="select settings-control-select"
                            value={currentTts.voice}
                            onChange={(e) => void saveTtsPatch({ voice: e.target.value })}
                          >
                            {(ttsStatus?.voices?.length ?? 0) > 0 ? (
                              ttsStatus!.voices.map((v) => (
                                <option key={v.id} value={v.name}>
                                  {v.description ? `${v.name} · ${v.description}` : v.name}
                                </option>
                              ))
                            ) : (
                              <option value={currentTts.voice || "Hải Đăng"}>
                                {currentTts.voice || "Hải Đăng"}
                              </option>
                            )}
                          </select>
                          <button
                            type="button"
                            className={`btn stt-nowrap-btn ${ttsPreviewState !== "idle" ? "danger" : ""}`}
                            disabled={!ttsStatus?.ready || ttsBusy}
                            onClick={() => void handleToggleTtsPreview()}
                          >
                            {ttsPreviewState !== "idle" ? (
                              <Square size={12} />
                            ) : (
                              <Volume2 size={13} />
                            )}
                            {ttsPreviewState !== "idle"
                              ? t("settings.voice.ttsStopPreview")
                              : t("settings.voice.ttsPreview")}
                          </button>
                        </div>
                      </SettingRow>

                      <SettingRow title={t("settings.voice.ttsSpeed")}>
                        <select
                          className="select settings-control-select"
                          value={String(currentTts.speed)}
                          onChange={(e) =>
                            void saveTtsPatch({ speed: Number(e.target.value) || 1.0 })
                          }
                        >
                          <option value="0.85">{t("settings.voice.ttsSpeedSlow")}</option>
                          <option value="1">{t("settings.voice.ttsSpeedNormal")}</option>
                          <option value="1.25">{t("settings.voice.ttsSpeedMedium")}</option>
                          <option value="1.5">{t("settings.voice.ttsSpeedFast")}</option>
                        </select>
                      </SettingRow>
                    </div>

                    <div className="settings-section">
                      <div className="settings-section-label settings-section-label-row">
                        <span>{t("settings.voice.ttsSectionEngine")}</span>
                        <span className="badge neutral stt-nowrap-badge">
                          {t("settings.voice.ttsAutoIdleBadge")}
                        </span>
                      </div>

                      <div className="settings-row align-start">
                        <div className="settings-row-info">
                          <div className="settings-stt-pack-title">
                            <span>{t("settings.voice.ttsPackName")}</span>
                            <span className="settings-stt-pack-size">
                              {ttsStatus?.ready && (ttsStatus.totalDiskBytes ?? 0) > 0
                                ? formatStorageBytes(ttsStatus.totalDiskBytes)
                                : "~198 MB"}
                            </span>
                            <span
                              className={`badge stt-nowrap-badge ${
                                ttsStatus?.ready ? "ready" : "warning"
                              }`}
                            >
                              {ttsStatus?.ready
                                ? t("settings.voice.installed")
                                : t("settings.voice.notInstalled")}
                            </span>
                          </div>
                          <div className="settings-row-desc">
                            {ttsBusy && ttsStatus?.installMessage
                              ? ttsStatus.installMessage
                              : ttsStatus?.ready
                                ? t("settings.voice.ttsPackReadyDesc")
                                : t("settings.voice.ttsPackDesc")}
                          </div>
                          {ttsStatus?.lastError && !ttsBusy && !ttsStatus?.ready && (
                            <div className="settings-row-desc" style={{ color: "var(--danger)" }}>
                              {ttsStatus.lastError}
                            </div>
                          )}
                          {ttsBusy && (
                            <div className="tts-progress-wrap" aria-label="Tiến độ cài đặt TTS">
                              <div
                                className="tts-progress-bar"
                                style={{
                                  width: `${Math.max(6, Math.min(100, ttsStatus?.installProgressPct ?? 8))}%`,
                                }}
                              />
                            </div>
                          )}
                        </div>
                        <div className="settings-row-control">
                          {ttsStatus?.ready ? (
                            <button
                              key="tts-uninstall"
                              type="button"
                              className="btn danger stt-nowrap-btn"
                              disabled={ttsBusy}
                              onClick={() => void handleUninstallTts()}
                            >
                              {t("settings.voice.ttsUninstallBtn")}
                            </button>
                          ) : (
                            <button
                              key="tts-install"
                              type="button"
                              className="btn primary stt-nowrap-btn"
                              disabled={ttsBusy}
                              onClick={() => void handleInstallTts()}
                            >
                              {ttsBusy
                                ? t("settings.voice.ttsInstallingBtn")
                                : t("settings.voice.ttsInstallBtn")}
                            </button>
                          )}
                        </div>
                      </div>
                    </div>
                  </>
                )}
              </>
            )}

            {/* 2. Giao diện (Appearance) */}
            {activeSection === "notifications" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.notifications")}</h1>
                  <p className="settings-page-desc">{t("settings.notifications.desc")}</p>
                </div>

                <div className="settings-section">
                  <div className="settings-section-label settings-section-label-row">
                    <span>{t("settings.notifications.sectionDesktop")}</span>
                    {notiPermission !== "denied" && notiPermission !== "prompt" && (
                      <button
                        type="button"
                        className="settings-inline-pill-btn"
                        disabled={notiTesting}
                        onClick={async () => {
                          setNotiTesting(true);
                          try {
                            await sendTestNotification();
                            notify(t("settings.notifications.testSent"));
                          } catch (e) {
                            notify(
                              t("settings.notifications.testErr").replace(
                                "{e}",
                                (e as Error).message,
                              ),
                            );
                          } finally {
                            setNotiTesting(false);
                          }
                        }}
                      >
                        {t("settings.notifications.test")}
                      </button>
                    )}
                  </div>

                  {(notiPermission === "denied" || notiPermission === "prompt") && (
                    <SettingRow
                      title={t("settings.notifications.offTitle")}
                      desc={t("settings.notifications.offDesc")}
                    >
                      {notiPermission === "prompt" ? (
                        <button
                          type="button"
                          className="btn"
                          onClick={async () => {
                            const next = await requestNotificationPermission();
                            setNotiPermission(next);
                          }}
                        >
                          {t("settings.notifications.allowBtn")}
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn"
                          onClick={async () => {
                            try {
                              await openNotificationSystemSettings();
                            } catch (e) {
                              notify(
                                t("settings.notifications.openSystemSettingsErr").replace(
                                  "{e}",
                                  (e as Error).message,
                                ),
                              );
                            }
                          }}
                        >
                          {t("settings.notifications.openSystemSettings")}
                        </button>
                      )}
                    </SettingRow>
                  )}

                  <div
                    className={`settings-noti-options ${
                      notiPermission === "denied" || notiPermission === "prompt" ? "is-muted" : ""
                    }`}
                  >
                    <SettingRow
                      title={t("settings.notifications.completionTitle")}
                      desc={t("settings.notifications.completionDesc")}
                    >
                      <select
                        className="select settings-control-select"
                        value={currentNoti.completionMode}
                        onChange={(e) =>
                          void saveNotificationsPatch({
                            completionMode: e.target.value as NotificationCompletionMode,
                          })
                        }
                      >
                        <option value="unfocused">
                          {t("settings.notifications.completionUnfocused")}
                        </option>
                        <option value="always">
                          {t("settings.notifications.completionAlways")}
                        </option>
                        <option value="never">
                          {t("settings.notifications.completionNever")}
                        </option>
                      </select>
                    </SettingRow>

                    <SettingRow
                      title={t("settings.notifications.errorsTitle")}
                      desc={t("settings.notifications.errorsDesc")}
                    >
                      <ToggleSwitch
                        checked={currentNoti.onErrorOrAlert}
                        label={t("settings.notifications.errorsTitle")}
                        onChange={(next) =>
                          void saveNotificationsPatch({ onErrorOrAlert: next })
                        }
                      />
                    </SettingRow>

                    <SettingRow
                      title={t("settings.notifications.cronTitle")}
                      desc={t("settings.notifications.cronDesc")}
                    >
                      <ToggleSwitch
                        checked={currentNoti.onCronComplete}
                        label={t("settings.notifications.cronTitle")}
                        onChange={(next) =>
                          void saveNotificationsPatch({ onCronComplete: next })
                        }
                      />
                    </SettingRow>

                    <SettingRow
                      title={t("settings.notifications.badgeTitle")}
                      desc={t("settings.notifications.badgeDesc")}
                    >
                      <ToggleSwitch
                        checked={currentNoti.unreadBadge}
                        label={t("settings.notifications.badgeTitle")}
                        onChange={(next) =>
                          void saveNotificationsPatch({ unreadBadge: next })
                        }
                      />
                    </SettingRow>

                    <SettingRow
                      title={t("settings.notifications.soundTitle")}
                      desc={t("settings.notifications.soundDesc")}
                    >
                      <select
                        className="select settings-control-select"
                        value={currentNoti.sound}
                        onChange={(e) =>
                          void saveNotificationsPatch({
                            sound: e.target.value as NotificationSoundMode,
                          })
                        }
                      >
                        <option value="default">
                          {t("settings.notifications.soundDefault")}
                        </option>
                        <option value="none">
                          {t("settings.notifications.soundNone")}
                        </option>
                      </select>
                    </SettingRow>
                  </div>
                </div>
              </>
            )}

            {/* 2. Giao diện (Appearance) */}
            {activeSection === "appearance" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.appearance")}</h1>
                  <p className="settings-page-desc">{t("settings.appearanceDesc")}</p>
                </div>

                <div className="settings-section">
                  <div className="settings-section-label">{t("settings.visualStyle")}</div>

                  {onChangeThemeMode && (
                    <SettingRow
                      title={t("settings.colorMode")}
                      desc={t("settings.colorModeDesc")}
                    >
                      <div className="color-mode-grid">
                        <ColorModeCard
                          mode="system"
                          label={t("theme.system")}
                          active={themeMode === "system"}
                          onClick={() => onChangeThemeMode("system")}
                        />
                        <ColorModeCard
                          mode="light"
                          label={t("theme.light")}
                          active={themeMode === "light"}
                          onClick={() => onChangeThemeMode("light")}
                        />
                        <ColorModeCard
                          mode="dark"
                          label={t("theme.dark")}
                          active={themeMode === "dark"}
                          onClick={() => onChangeThemeMode("dark")}
                        />
                      </div>
                    </SettingRow>
                  )}

                  <SettingRow
                    title={t("settings.accentColor")}
                    desc={t("settings.accentColorDesc")}
                  >
                    <div className="accent-picker-row" role="radiogroup" aria-label={t("settings.accentColor")}>
                      {ACCENT_PRESETS.map((preset) => {
                        const active = appearance.accent === preset.id;
                        const fill = resolvedIsDark ? preset.swatchDark : preset.swatchLight;
                        const checkColor =
                          resolvedIsDark && (preset.id === "graphite" || preset.id === "amber")
                            ? "#141414"
                            : "#ffffff";
                        return (
                          <button
                            key={preset.id}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            className={`accent-swatch-btn ${active ? "active" : ""}`}
                            title={isVi ? preset.labelVi : preset.labelEn}
                            aria-label={isVi ? preset.labelVi : preset.labelEn}
                            onClick={() => updateAppearance({ accent: preset.id })}
                          >
                            <span className="accent-swatch-fill" style={{ background: fill }}>
                              {active && <Check size={11} strokeWidth={3} color={checkColor} />}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </SettingRow>

                  <SettingRow
                    title={t("settings.surfaceTheme")}
                    desc={t("settings.surfaceThemeDesc")}
                  >
                    <select
                      className="select settings-control-select"
                      value={appearance.surface}
                      onChange={(e) =>
                        updateAppearance({ surface: e.target.value as SurfacePreset })
                      }
                    >
                      <option value="default">{t("settings.surfaceDefault")}</option>
                      <option value="slate">{t("settings.surfaceSlate")}</option>
                      <option value="warm">{t("settings.surfaceWarm")}</option>
                    </select>
                  </SettingRow>

                  <SettingRow title={t("settings.fontPreset")} desc={t("settings.fontPresetDesc")}>
                    <select
                      className="select settings-control-select"
                      value={appearance.font}
                      onChange={(e) => updateAppearance({ font: e.target.value as FontPreset })}
                    >
                      <option value="system">{t("settings.fontSystem")}</option>
                      <option value="sans">{t("settings.fontSans")}</option>
                      <option value="mono">{t("settings.fontMono")}</option>
                    </select>
                  </SettingRow>

                  <SettingRow title={t("settings.fontScale")} desc={t("settings.fontScaleDesc")}>
                    <select
                      className="select settings-control-select"
                      value={appearance.fontScale}
                      onChange={(e) =>
                        updateAppearance({ fontScale: e.target.value as FontScale })
                      }
                    >
                      <option value="compact">{t("settings.scaleCompact")}</option>
                      <option value="default">{t("settings.scaleDefault")}</option>
                      <option value="comfortable">{t("settings.scaleComfortable")}</option>
                    </select>
                  </SettingRow>

                  {!isDefaultAppearance && (
                    <SettingRow
                      title={t("settings.resetAppearance")}
                      desc={t("settings.resetAppearanceDesc")}
                    >
                      <button type="button" className="btn" onClick={resetAppearance}>
                        <RotateCcw size={13} /> {t("settings.resetBtn")}
                      </button>
                    </SettingRow>
                  )}
                </div>
              </>
            )}

            {/* 3. Gateway & Hiệu năng */}
            {activeSection === "gateway" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.gateway")}</h1>
                  <p className="settings-page-desc">{t("settings.gatewayDesc")}</p>
                </div>

                <div className="settings-section">
                  <div className="settings-section-label">{t("settings.gatewayStatus")}</div>
                  <SettingRow
                    title={`http://${settings.host}:${settings.port}`}
                    desc={`activeTurns=${health?.activeTurns ?? 0} · httpActiveTurns=${health?.httpActiveTurns ?? 0}`}
                    stacked
                  >
                    <div className="settings-status-line">
                      <span className={`badge ${health?.draining ? "cooldown" : "ready"}`}>
                        {health?.draining ? t("settings.draining") : t("settings.running")}
                      </span>
                      <button
                        type="button"
                        className="btn"
                        onClick={async () => {
                          if (health?.draining) await hubApi.resume();
                          else await hubApi.drain();
                          await load();
                        }}
                      >
                        {health?.draining ? <Play size={13} /> : <Pause size={13} />}
                        {health?.draining ? t("settings.resume") : t("settings.drain")}
                      </button>
                      <button
                        type="button"
                        className="btn danger"
                        onClick={async () => {
                          const res = await hubApi.cancelAllTurns();
                          notify(res.message);
                          await load();
                        }}
                      >
                        <XCircle size={13} /> {t("settings.cancelAllTurns")}
                      </button>
                      <button
                        type="button"
                        className="btn"
                        onClick={async () => {
                          try {
                            const rep = await hubApi.runDoctor();
                            setDoctor(rep);
                            notify(rep.ok ? t("settings.doctorOk") : t("settings.doctorWarn"));
                          } catch (e) {
                            notify(t("settings.doctorErr").replace("{e}", (e as Error).message));
                          }
                        }}
                      >
                        <Stethoscope size={13} /> {t("settings.doctor")}
                      </button>
                    </div>
                    {doctor && (
                      <div className="settings-inline-box">
                        <div>
                          <strong>{t("settings.doctorReport")}</strong>{" "}
                          <span className={`badge ${doctor.ok ? "ready" : "cooldown"}`}>
                            {doctor.ok
                              ? "OK"
                              : t("settings.doctorWarnings").replace(
                                  "{n}",
                                  String(doctor.warnings.length),
                                )}
                          </span>
                        </div>
                        <div className="mono">
                          OS: {doctor.os} · Browsers: {doctor.browserCount} · Profiles:{" "}
                          {doctor.profileCount} · Codex:{" "}
                          {doctor.codexConnected ? "Connected" : "Disconnected"}
                        </div>
                        {doctor.warnings.map((w) => (
                          <div key={w} style={{ color: "var(--danger)" }}>
                            - {w}
                          </div>
                        ))}
                      </div>
                    )}
                  </SettingRow>

                  <SettingRow title={t("settings.serverPort")}>
                    <input
                      className="input settings-control-number"
                      type="number"
                      value={settings.port}
                      onChange={(e) =>
                        setSettings({ ...settings, port: Number(e.target.value) || 17841 })
                      }
                    />
                  </SettingRow>

                  <SettingRow title={t("settings.defaultModel")}>
                    <select
                      className="select settings-control-select"
                      value={settings.defaultModel}
                      onChange={(e) =>
                        setSettings({ ...settings, defaultModel: e.target.value })
                      }
                    >
                      {enabledModels.length > 0 ? (
                        enabledModels.map((m) => (
                          <option key={m.id} value={m.id}>
                            {m.display_name || m.id}
                          </option>
                        ))
                      ) : (
                        <option value={settings.defaultModel}>{settings.defaultModel}</option>
                      )}
                    </select>
                  </SettingRow>

                  <SettingRow title={t("settings.connectorName")}>
                    <input
                      className="input settings-control-input"
                      value={settings.connectorName ?? "Codex Hub"}
                      onChange={(e) =>
                        setSettings({ ...settings, connectorName: e.target.value })
                      }
                    />
                  </SettingRow>
                </div>

                <div className="settings-section">
                  <div className="settings-section-label">{t("settings.performanceLabel")}</div>
                  <SettingRow
                    title={t("settings.lowResource")}
                    desc={t("settings.lowResourceDesc")}
                  >
                    <ToggleSwitch
                      checked={settings.lowResource.enabled}
                      label={t("settings.lowResource")}
                      onChange={(enabled) =>
                        setSettings({
                          ...settings,
                          lowResource: { ...settings.lowResource, enabled },
                        })
                      }
                    />
                  </SettingRow>

                  <SettingRow title={t("settings.resourceLimitsTitle")} stacked>
                    <div className="settings-param-grid">
                      <label className="settings-param-field">
                        <span className="settings-param-label">{t("settings.maxTotalTabs")}</span>
                        <input
                          className="input"
                          type="number"
                          min={1}
                          max={16}
                          value={settings.lowResource.maxTotalTabs}
                          onChange={(e) =>
                            setSettings({
                              ...settings,
                              lowResource: {
                                ...settings.lowResource,
                                maxTotalTabs: Number(e.target.value) || 3,
                              },
                            })
                          }
                        />
                      </label>
                      <label className="settings-param-field">
                        <span className="settings-param-label">{t("settings.maxIdleTabs")}</span>
                        <input
                          className="input"
                          type="number"
                          min={0}
                          max={16}
                          value={settings.lowResource.maxIdleTabs}
                          onChange={(e) =>
                            setSettings({
                              ...settings,
                              lowResource: {
                                ...settings.lowResource,
                                maxIdleTabs: Number(e.target.value) || 2,
                              },
                            })
                          }
                        />
                      </label>
                      <label className="settings-param-field">
                        <span className="settings-param-label">{t("settings.minFreeRam")}</span>
                        <input
                          className="input"
                          type="number"
                          min={256}
                          value={settings.lowResource.minFreeRamMb}
                          onChange={(e) =>
                            setSettings({
                              ...settings,
                              lowResource: {
                                ...settings.lowResource,
                                minFreeRamMb: Number(e.target.value) || 1024,
                              },
                            })
                          }
                        />
                      </label>
                      <label className="settings-param-field">
                        <span className="settings-param-label">{t("settings.stallTimeout")}</span>
                        <input
                          className="input"
                          type="number"
                          min={30}
                          max={1800}
                          value={settings.stallTimeoutSec}
                          onChange={(e) =>
                            setSettings({
                              ...settings,
                              stallTimeoutSec: Number(e.target.value) || 180,
                            })
                          }
                        />
                      </label>
                    </div>
                  </SettingRow>

                  <SettingRow
                    title={t("settings.muteAudio")}
                    desc={t("settings.muteAudioDesc")}
                  >
                    <ToggleSwitch
                      checked={settings.muteBrowserAudio}
                      label={t("settings.muteAudio")}
                      onChange={(muteBrowserAudio) =>
                        setSettings({ ...settings, muteBrowserAudio })
                      }
                    />
                  </SettingRow>
                </div>
              </>
            )}

            {/* 4. Trình duyệt & Nâng cao */}
            {activeSection === "browser" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.browser")}</h1>
                  <p className="settings-page-desc">{t("settings.browserDesc")}</p>
                </div>

                <div className="settings-section">
                  <div className="settings-section-label">{t("settings.browserSectionLabel")}</div>
                  <SettingRow
                    title={t("settings.browserEngine")}
                    desc={t("settings.browserEngineHint")}
                  >
                    <select
                      className="select settings-control-select"
                      value={settings.browserEngine ?? "webview"}
                      onChange={(e) =>
                        setSettings({
                          ...settings,
                          browserEngine: e.target.value as "auto" | "webview" | "chrome",
                        })
                      }
                    >
                      <option value="webview">{t("settings.browserEngineWebview")}</option>
                      <option value="auto">{t("settings.browserEngineAuto")}</option>
                      <option value="chrome">{t("settings.browserEngineChrome")}</option>
                    </select>
                  </SettingRow>

                  <SettingRow
                    title={t("settings.maxConcurrentTurns")}
                    desc={t("settings.maxConcurrentTurnsHint")}
                  >
                    <select
                      className="select settings-control-select"
                      value={String(settings.maxConcurrentTurnsPerProfile ?? 1)}
                      onChange={(e) =>
                        setSettings({
                          ...settings,
                          maxConcurrentTurnsPerProfile: Math.min(
                            4,
                            Math.max(1, Number(e.target.value) || 1),
                          ),
                        })
                      }
                    >
                      <option value="1">{t("settings.maxConcurrentTurnsOpt1")}</option>
                      <option value="2">{t("settings.maxConcurrentTurnsOpt2")}</option>
                      <option value="3">{t("settings.maxConcurrentTurnsOpt3")}</option>
                      <option value="4">{t("settings.maxConcurrentTurnsOpt4")}</option>
                    </select>
                  </SettingRow>

                  <SettingRow title={t("settings.showBrowserDuringTurns")}>
                    <ToggleSwitch
                      checked={Boolean(settings.showBrowserDuringTurns)}
                      label={t("settings.showBrowserDuringTurns")}
                      onChange={(showBrowserDuringTurns) =>
                        setSettings({ ...settings, showBrowserDuringTurns })
                      }
                    />
                  </SettingRow>

                  <SettingRow
                    title={t("settings.useSavedChats")}
                    desc={t("settings.useSavedChatsDesc")}
                  >
                    <ToggleSwitch
                      checked={settings.useSavedChats ?? true}
                      label={t("settings.useSavedChats")}
                      onChange={(useSavedChats) => setSettings({ ...settings, useSavedChats })}
                    />
                  </SettingRow>
                </div>

                {/* Khối gập Experimental giống Advanced > của ChatGPT */}
                <div className="settings-section">
                  <button
                    type="button"
                    className="settings-collapsible-head"
                    aria-expanded={expOpen}
                    onClick={() => setExpOpen((prev) => !prev)}
                  >
                    {expOpen ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                    <span>{t("settings.experimentalToggle")}</span>
                  </button>

                  {expOpen && (
                    <>
                      <SettingRow title={t("settings.expBiggerContext")}>
                        <ToggleSwitch
                          checked={Boolean(settings.experimentalBiggerContext)}
                          label={t("settings.expBiggerContext")}
                          onChange={(experimentalBiggerContext) =>
                            setSettings({ ...settings, experimentalBiggerContext })
                          }
                        />
                      </SettingRow>
                      <SettingRow title={t("settings.expSkillAttachments")}>
                        <ToggleSwitch
                          checked={Boolean(settings.experimentalSkillAttachments)}
                          label={t("settings.expSkillAttachments")}
                          onChange={(experimentalSkillAttachments) =>
                            setSettings({ ...settings, experimentalSkillAttachments })
                          }
                        />
                      </SettingRow>
                      <SettingRow title={t("settings.expFreshConversation")}>
                        <ToggleSwitch
                          checked={Boolean(settings.experimentalFreshConversationPerTurn)}
                          label={t("settings.expFreshConversation")}
                          onChange={(experimentalFreshConversationPerTurn) =>
                            setSettings({ ...settings, experimentalFreshConversationPerTurn })
                          }
                        />
                      </SettingRow>
                    </>
                  )}
                </div>

                {storage && (
                  <div className="settings-section">
                    <div className="settings-section-head">
                      <div className="settings-section-label">{t("setup.storageTitle")}</div>
                      <span className="badge neutral">
                        {t("setup.storageTotal")}: {formatStorageBytes(storage.totalBytes)}
                      </span>
                    </div>
                    <div className="stats-grid" style={{ marginBottom: 8 }}>
                      <div className="stat-card">
                        <div className="stat-label">{t("setup.storageProfiles")}</div>
                        <div className="stat-value">{formatStorageBytes(storage.profilesBytes)}</div>
                      </div>
                      <div className="stat-card">
                        <div className="stat-label">{t("setup.storageCache")}</div>
                        <div className="stat-value">{formatStorageBytes(storage.cacheBytes)}</div>
                      </div>
                      <div className="stat-card">
                        <div className="stat-label">{t("setup.storageLogs")}</div>
                        <div className="stat-value">{formatStorageBytes(storage.logsBytes)}</div>
                      </div>
                      <div className="stat-card">
                        <div className="stat-label">{t("setup.storageOrphans")}</div>
                        <div className="stat-value">{storage.orphans.length}</div>
                      </div>
                      {(storage.sttModelsBytes ?? 0) > 0 && (
                        <div className="stat-card">
                          <div className="stat-label">STT Models</div>
                          <div className="stat-value">
                            {formatStorageBytes(storage.sttModelsBytes ?? 0)}
                          </div>
                        </div>
                      )}
                      {(storage.ttsModelsBytes ?? 0) > 0 && (
                        <div className="stat-card">
                          <div className="stat-label">TTS Models</div>
                          <div className="stat-value">
                            {formatStorageBytes(storage.ttsModelsBytes ?? 0)}
                          </div>
                        </div>
                      )}
                    </div>
                    <SettingRow
                      title={t("setup.clearCache")}
                      desc={t("setup.storageDesc")}
                    >
                      <button
                        type="button"
                        className="btn"
                        disabled={storageBusy === "clear-cache"}
                        onClick={async () => {
                          setStorageBusy("clear-cache");
                          try {
                            const res = await hubApi.clearStorageCaches();
                            notify(
                              `Đã giải phóng ${formatStorageBytes(res.freedBytes)} (${res.removedEntries} thư mục cache).`,
                            );
                            await load();
                          } catch (e) {
                            notify(`Lỗi dọn cache: ${(e as Error).message}`);
                          } finally {
                            setStorageBusy(null);
                          }
                        }}
                      >
                        {t("setup.clearCache")}
                      </button>
                    </SettingRow>
                    <SettingRow
                      title={`${t("setup.removeOrphans")} (${storage.orphans.length})`}
                      desc={
                        lang === "vi"
                          ? "Xóa thư mục profile không còn được tham chiếu."
                          : "Delete unreferenced orphan profile directories."
                      }
                    >
                      <button
                        type="button"
                        className="btn danger"
                        disabled={storage.orphans.length === 0 || storageBusy === "rm-orphans"}
                        onClick={async () => {
                          setStorageBusy("rm-orphans");
                          try {
                            const res = await hubApi.removeOrphanStorage();
                            notify(
                              `Đã xóa ${res.removedEntries} thư mục mồ côi (${formatStorageBytes(res.freedBytes)}).`,
                            );
                            await load();
                          } catch (e) {
                            notify(`Lỗi xóa orphan: ${(e as Error).message}`);
                          } finally {
                            setStorageBusy(null);
                          }
                        }}
                      >
                        <Trash2 size={13} /> {t("setup.removeOrphans")}
                      </button>
                    </SettingRow>
                  </div>
                )}
              </>
            )}

            {/* 5. Tích hợp & Codex */}
            {activeSection === "integrations" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.integrations")}</h1>
                  <p className="settings-page-desc">{t("settings.integrationsDesc")}</p>
                </div>

                <div className="settings-section">
                  <div className="settings-section-head">
                    <div className="settings-section-label">{t("settings.codexSectionLabel")}</div>
                    {codexStatus && (
                      <span className={`badge ${codexStatus.connected ? "ready" : "paused"}`}>
                        {codexStatus.connected
                          ? t("setup.codexConnected")
                          : t("setup.codexDisconnected")}
                      </span>
                    )}
                  </div>

                  {codexStatus && (
                    <SettingRow
                      title={t("setup.codexTitle")}
                      desc={`${codexStatus.configPath} → ${codexStatus.currentBaseUrl ?? t("setup.codexDefault")}`}
                    >
                      {codexStatus.connected ? (
                        <button
                          type="button"
                          className="btn"
                          disabled={codexBusy === "disc"}
                          onClick={async () => {
                            setCodexBusy("disc");
                            try {
                              await hubApi.disconnectCodex();
                              notify(t("setup.codexDisconnectOk"));
                              await load();
                            } catch (e) {
                              notify((e as Error).message);
                            } finally {
                              setCodexBusy(null);
                            }
                          }}
                        >
                          {t("setup.codexDisconnect")}
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn primary"
                          disabled={codexBusy === "conn"}
                          onClick={async () => {
                            setCodexBusy("conn");
                            try {
                              await hubApi.connectCodex(replaceRoute, subagentMode);
                              notify(t("setup.codexConnectOk"));
                              await load();
                            } catch (e) {
                              notify((e as Error).message);
                            } finally {
                              setCodexBusy(null);
                            }
                          }}
                        >
                          {t("setup.codexConnect")}
                        </button>
                      )}
                    </SettingRow>
                  )}

                  {codexStatus?.warning && (
                    <div style={{ fontSize: 12, color: "var(--warning, #d97706)", padding: "0 4px 6px" }}>
                      {codexStatus.warning}
                    </div>
                  )}

                  <SettingRow title="Subagents protocol">
                    <select
                      className="select settings-control-select"
                      value={subagentMode}
                      onChange={(e) => setSubagentMode(e.target.value)}
                    >
                      <option value="compatibility-v1">compatibility-v1</option>
                      <option value="native">native</option>
                    </select>
                  </SettingRow>

                  <SettingRow title={t("setup.codexReplaceRoute")}>
                    <ToggleSwitch
                      checked={replaceRoute}
                      label={t("setup.codexReplaceRoute")}
                      onChange={setReplaceRoute}
                    />
                  </SettingRow>

                  <SettingRow
                    title={t("settings.disableAutoCompact")}
                    desc={t("settings.disableAutoCompactDesc")}
                  >
                    <ToggleSwitch
                      checked={Boolean(settings.disableCodexAutoCompact)}
                      label={t("settings.disableAutoCompact")}
                      onChange={async (disabled) => {
                        setSettings({ ...settings, disableCodexAutoCompact: disabled });
                        setSavedSettings((prev) =>
                          prev ? { ...prev, disableCodexAutoCompact: disabled } : prev,
                        );
                        try {
                          const res = await hubApi.setCodexAutoCompact(disabled);
                          notify(res.message);
                        } catch (err) {
                          notify(t("settings.autoCompactErr").replace("{e}", (err as Error).message));
                        }
                      }}
                    />
                  </SettingRow>

                  <SettingRow
                    title={t("settings.uninstallCodex")}
                    desc={t("settings.uninstallCodexDesc")}
                  >
                    {confirmDisconnectCodex ? (
                      <div className="row" style={{ gap: 6 }}>
                        <button
                          type="button"
                          className="btn"
                          onClick={() => setConfirmDisconnectCodex(false)}
                        >
                          {t("settings.cancelBtn")}
                        </button>
                        <button
                          type="button"
                          className="btn danger"
                          onClick={async () => {
                            try {
                              const res = await hubApi.disconnectCodex();
                              notify(res.message);
                            } catch (e) {
                              notify(
                                t("settings.uninstallCodexErr").replace(
                                  "{e}",
                                  (e as Error).message,
                                ),
                              );
                            } finally {
                              setConfirmDisconnectCodex(false);
                            }
                          }}
                        >
                          <Trash2 size={13} /> {t("settings.confirmBtn")}
                        </button>
                      </div>
                    ) : (
                      <button
                        type="button"
                        className="btn danger"
                        onClick={() => setConfirmDisconnectCodex(true)}
                      >
                        <Trash2 size={13} /> {t("settings.uninstallCodex")}
                      </button>
                    )}
                  </SettingRow>
                </div>

                <div className="settings-section">
                  <div className="settings-section-label">{t("settings.quickLinksLabel")}</div>
                  <button
                    type="button"
                    className="settings-link-row"
                    onClick={() => setActiveSection("providers")}
                  >
                    <div className="settings-row-info">
                      <div className="settings-row-title">{t("settings.linkSetupTitle")}</div>
                      <div className="settings-row-desc">{t("settings.linkSetupDesc")}</div>
                    </div>
                    <ChevronRight size={15} className="settings-link-row-arrow" />
                  </button>

                  <button
                    type="button"
                    className="settings-link-row"
                    onClick={() => setActiveSection("mcp")}
                  >
                    <div className="settings-row-info">
                      <div className="settings-row-title">{t("settings.linkEcoTitle")}</div>
                      <div className="settings-row-desc">{t("settings.linkEcoDesc")}</div>
                    </div>
                    <ChevronRight size={15} className="settings-link-row-arrow" />
                  </button>

                  <button
                    type="button"
                    className="settings-link-row"
                    onClick={() => setActiveSection("assistant")}
                  >
                    <div className="settings-row-info">
                      <div className="settings-row-title">{t("settings.linkAsstTitle")}</div>
                      <div className="settings-row-desc">{t("settings.linkAsstDesc")}</div>
                    </div>
                    <ChevronRight size={15} className="settings-link-row-arrow" />
                  </button>
                </div>
              </>
            )}

            {/* 6. Cập nhật */}
            {activeSection === "updates" && (
              <>
                <div className="settings-page-head">
                  <h1 className="settings-page-title">{t("settings.nav.updates")}</h1>
                  <p className="settings-page-desc">{t("settings.updaterTitle")}</p>
                </div>

                {!updater ? (
                  <div className="settings-row-desc">{t("settings.loadingCfg")}</div>
                ) : (
                  <div className="settings-section">
                    <div className="settings-section-label">
                      <span className="row" style={{ gap: 6 }}>
                        <Cpu size={13} />
                        <span>Codex Hub v{health?.version ?? "1.8.29"}</span>
                      </span>
                    </div>

                    <SettingRow
                      title={t("settings.updaterCheck")}
                      desc={
                        updater.signingKeyConfigured
                          ? t("settings.updaterSignedReady")
                          : t("settings.updaterNoKey")
                      }
                    >
                      <button
                        type="button"
                        className="btn primary"
                        disabled={checkingUpdate}
                        onClick={async () => {
                          setCheckingUpdate(true);
                          try {
                            const res = await hubApi.checkForUpdates();
                            setUpdateCheck(res);
                            notify(res.statusMessage);
                          } catch (e) {
                            notify(t("settings.updateErr").replace("{e}", (e as Error).message));
                          } finally {
                            setCheckingUpdate(false);
                          }
                        }}
                      >
                        <RefreshCw size={13} />{" "}
                        {checkingUpdate ? t("common.loading") : t("settings.updaterCheck")}
                      </button>
                    </SettingRow>

                    <SettingRow title={t("settings.updaterChannel")}>
                      <select
                        className="select settings-control-select"
                        value={updater.channel}
                        onChange={async (e) => {
                          const next = { ...updater, channel: e.target.value };
                          setUpdater(await hubApi.saveUpdaterSettings(next));
                        }}
                      >
                        <option value="stable">stable</option>
                        <option value="beta">beta</option>
                      </select>
                    </SettingRow>

                    <SettingRow title={t("settings.updateRepo")}>
                      <input
                        className="input settings-control-input"
                        value={updater.repo}
                        onChange={(e) => setUpdater({ ...updater, repo: e.target.value })}
                        onBlur={async () => {
                          const saved = await hubApi.saveUpdaterSettings(updater);
                          setUpdater(saved);
                        }}
                      />
                    </SettingRow>

                    <SettingRow title={t("settings.updaterAutoCheck")}>
                      <ToggleSwitch
                        checked={updater.autoCheck}
                        label={t("settings.updaterAutoCheck")}
                        onChange={async (autoCheck) => {
                          const next = { ...updater, autoCheck };
                          setUpdater(await hubApi.saveUpdaterSettings(next));
                        }}
                      />
                    </SettingRow>

                    {updateCheck && (
                      <div className="settings-inline-box">
                        <div className="between">
                          <span className="mono">
                            v{updateCheck.currentVersion} → {updateCheck.latestVersion ?? "—"}
                          </span>
                          <span
                            className={`badge ${updateCheck.updateAvailable ? "cooldown" : "ready"}`}
                          >
                            {updateCheck.signingKeyConfigured ? "Signed" : "Manual"}
                          </span>
                        </div>
                        <div>{updateCheck.statusMessage}</div>
                        <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
                          {updater.signingKeyConfigured && updateCheck.updateAvailable && (
                            <button
                              type="button"
                              className="btn primary"
                              disabled={installingUpdate}
                              onClick={() => void handleInstallUpdate()}
                            >
                              <Download size={13} />{" "}
                              {installingUpdate
                                ? t("settings.updaterDownloading").replace(
                                    "{p}",
                                    String(downloadPct ?? 0),
                                  )
                                : t("settings.updaterInstallNow")}
                            </button>
                          )}
                          {updateCheck.releaseUrl && (
                            <a
                              className="btn"
                              href={updateCheck.releaseUrl}
                              target="_blank"
                              rel="noreferrer"
                              style={{ textDecoration: "none" }}
                            >
                              GitHub Releases
                            </a>
                          )}
                          {updateCheck.latestVersion && updateCheck.updateAvailable && (
                            <button
                              type="button"
                              className="btn"
                              onClick={async () => {
                                const saved = await hubApi.ignoreUpdateVersion(
                                  updateCheck.latestVersion,
                                );
                                setUpdater(saved);
                                setUpdateCheck({
                                  ...updateCheck,
                                  ignored: true,
                                  updateAvailable: false,
                                });
                                notify(t("settings.updateIgnored"));
                              }}
                            >
                              {t("settings.updaterIgnore")}
                            </button>
                          )}
                        </div>
                      </div>
                    )}
                  </div>
                )}
              </>
            )}
          </div>
        )}

        {/* Thanh nổi khi có thay đổi chưa lưu */}
        {isDirty && settings && savedSettings && (
          <div className="settings-dirty-bar" role="status" aria-live="polite">
            <span className="settings-dirty-text">{t("settings.unsavedChanges")}</span>
            <div className="settings-dirty-actions">
              <button
                type="button"
                className="btn"
                disabled={saving}
                onClick={() => setSettings(savedSettings)}
              >
                {t("settings.cancelBtn")}
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={saving}
                onClick={() => void handleSave()}
              >
                <Save size={13} /> {saving ? t("common.loading") : t("settings.saveChanges")}
              </button>
            </div>
          </div>
        )}
      </section>
    </div>
  );
}
