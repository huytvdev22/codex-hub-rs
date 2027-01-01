import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Download,
  Eye,
  EyeOff,
  FileArchive,
  FileInput,
  FileOutput,
  Image as ImageIcon,
  ImageOff,
  LogIn,
  MoreHorizontal,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Shuffle,
  Trash2,
  X,
} from "lucide-react";
import {
  DetectedBrowser,
  FailoverSettings,
  hubApi,
  InspectProfileItem,
  InspectProfilesResponse,
  ModelItem,
  ModelsScanReport,
  ProfileItem,
  ProfileScanResult,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

const PROVIDERS = [
  { id: "gemini", shortName: "Gemini", name: "Google Gemini" },
  { id: "chatgpt", shortName: "ChatGPT", name: "ChatGPT Web" },
  { id: "claude", shortName: "Claude", name: "Claude Web" },
  { id: "ai-studio", shortName: "AI Studio", name: "Google AI Studio" },
  { id: "duck-ai", shortName: "Duck.ai", name: "Duck.ai" },
  { id: "m365-copilot", shortName: "M365 Copilot", name: "M365 Copilot" },
];

const FAILOVER_KEY = "__failover__";

function getModelProvider(model: ModelItem): string {
  const owned = model.owned_by?.trim().toLowerCase();
  if (owned) return owned;
  const slashIdx = model.id.indexOf("/");
  return slashIdx > 0 ? model.id.slice(0, slashIdx).toLowerCase() : "";
}

function isProfileSignedIn(p: ProfileItem): boolean {
  return (
    (p.authStatus === "signed_in" || p.authStatus === "signedin") &&
    p.status !== "signed_out" &&
    p.status !== "needs_sign_in"
  );
}

function formatScanLevels(levels: string[] | undefined): string {
  if (!levels || levels.length === 0) return "";
  const map: Record<string, string> = {
    minimal: "Min",
    low: "Low",
    medium: "Med",
    high: "High",
    xhigh: "XHigh",
  };
  return levels.map((lvl) => map[lvl.toLowerCase()] ?? lvl).join(" · ");
}

function formatDurationMs(ms: number): string {
  if (!Number.isFinite(ms) || ms < 1000) return `${Math.max(0, Math.round(ms))}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

function formatScanClock(ms: number): string {
  const d = new Date(ms || Date.now());
  const hh = d.getHours().toString().padStart(2, "0");
  const mm = d.getMinutes().toString().padStart(2, "0");
  const ss = d.getSeconds().toString().padStart(2, "0");
  return `${hh}:${mm}:${ss}`;
}

function shortModelLabel(displayName: string, slug: string): string {
  const clean = (displayName || slug || "").trim();
  const parts = clean.split(" - ");
  if (parts.length >= 2 && /web|copilot|studio|duck/i.test(parts[0])) {
    return parts.slice(1).join(" - ").trim() || slug;
  }
  return clean || slug;
}

function ProfileOverflowMenu({
  anchorRect,
  profile,
  isHeaded,
  isVi,
  busyKey,
  onClose,
  onToggleBrowser,
  onFetchModels,
  onToggleImageGen,
  onDelete,
}: {
  anchorRect: DOMRect;
  profile: ProfileItem;
  isHeaded: boolean;
  isVi: boolean;
  busyKey: string | null;
  onClose: () => void;
  onToggleBrowser: () => void;
  onFetchModels: () => void;
  onToggleImageGen: () => void;
  onDelete: () => void;
}) {
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({
    left: anchorRect.right - 220,
    top: anchorRect.bottom + 6,
  });
  const [confirmDelete, setConfirmDelete] = useState(false);

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    if (anchorRect.width === 0 && anchorRect.height === 0) {
      setPos({
        left: Math.max(pad, Math.min(anchorRect.left, vw - rect.width - pad)),
        top: Math.max(pad, Math.min(anchorRect.top, vh - rect.height - pad)),
      });
      return;
    }
    const left = Math.max(pad, Math.min(anchorRect.right - rect.width, vw - rect.width - pad));
    const preferTop = anchorRect.bottom + 6;
    const top =
      preferTop + rect.height > vh - pad
        ? Math.max(pad, anchorRect.top - rect.height - 6)
        : preferTop;
    setPos({ left, top });
  }, [anchorRect]);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    const onScrollOrResize = () => onClose();
    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", onScrollOrResize);
    window.addEventListener("scroll", onScrollOrResize, true);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", onScrollOrResize);
      window.removeEventListener("scroll", onScrollOrResize, true);
    };
  }, [onClose]);

  const key = `${profile.provider}/${profile.id}`;
  return createPortal(
    <div
      ref={menuRef}
      className="thread-ctx-menu"
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onContextMenu={(e) => e.preventDefault()}
      onMouseDown={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        disabled={busyKey === `mode:${key}`}
        onClick={() => {
          onToggleBrowser();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          {isHeaded ? <EyeOff size={14} /> : <Eye size={14} />}
          <span>
            {isHeaded
              ? isVi
                ? "Ẩn trình duyệt"
                : "Hide browser"
              : isVi
                ? "Mở trình duyệt"
                : "Show browser"}
          </span>
        </span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        disabled={busyKey === `fetch:${key}`}
        onClick={() => {
          onFetchModels();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <RefreshCw size={14} />
          <span>{isVi ? "Quét model cho tài khoản này" : "Fetch models for account"}</span>
        </span>
      </button>

      {profile.provider === "gemini" && (
        <button
          type="button"
          role="menuitem"
          className="thread-ctx-item"
          disabled={busyKey === `img:${key}`}
          onClick={() => {
            onToggleImageGen();
            onClose();
          }}
        >
          <span className="thread-ctx-item-left">
            {profile.disableImageGeneration ? <ImageIcon size={14} /> : <ImageOff size={14} />}
            <span>
              {profile.disableImageGeneration
                ? isVi
                  ? "Cho phép tạo ảnh"
                  : "Allow image generation"
                : isVi
                  ? "Tắt tạo ảnh"
                  : "Disable image generation"}
            </span>
          </span>
        </button>
      )}

      <div className="thread-ctx-sep" role="separator" />

      <button
        type="button"
        role="menuitem"
        className={`thread-ctx-item is-danger ${confirmDelete ? "is-confirm" : ""}`}
        disabled={busyKey === `del:${key}`}
        onClick={() => {
          if (!confirmDelete) {
            setConfirmDelete(true);
            return;
          }
          onDelete();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Trash2 size={14} />
          <span>
            {confirmDelete
              ? isVi
                ? "Bấm lại để xóa"
                : "Click again to delete"
              : isVi
                ? "Xóa tài khoản"
                : "Delete account"}
          </span>
        </span>
      </button>
    </div>,
    document.body,
  );
}

export function ProvidersPage({
  notify,
  gatewayStartupError,
}: {
  notify: (msg: string) => void;
  gatewayStartupError?: string | null;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";

  const [selectedKey, setSelectedKey] = useState<string>("gemini");
  const [profiles, setProfiles] = useState<ProfileItem[]>([]);
  const [models, setModels] = useState<ModelItem[]>([]);
  const [providerEnabled, setProviderEnabled] = useState<Record<string, boolean>>({});
  const [browsers, setBrowsers] = useState<DetectedBrowser[]>([]);
  const [headedMap, setHeadedMap] = useState<Record<string, boolean>>({});
  const [failover, setFailover] = useState<FailoverSettings | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const [showAddForm, setShowAddForm] = useState(false);
  const [newId, setNewId] = useState("");
  const [newName, setNewName] = useState("");
  const [modelSearch, setModelSearch] = useState("");
  const [scanReportsByProvider, setScanReportsByProvider] = useState<
    Record<string, ModelsScanReport>
  >({});
  const [scannedProfilesSession, setScannedProfilesSession] = useState<
    Record<string, ProfileScanResult>
  >({});
  const [scanOnlyIssuesByProvider, setScanOnlyIssuesByProvider] = useState<Record<string, boolean>>(
    {},
  );
  const [scanCollapsedByProvider, setScanCollapsedByProvider] = useState<Record<string, boolean>>(
    {},
  );

  const [menuState, setMenuState] = useState<{
    key: string;
    rect: DOMRect;
  } | null>(null);

  const [backupModalMode, setBackupModalMode] = useState<null | "export" | "import">(null);
  const [exportStep, setExportStep] = useState<"select" | "password">("select");
  const [importStep, setImportStep] = useState<"file" | "unlock" | "preview">("file");
  const [exportPass, setExportPass] = useState("");
  const [exportPassConfirm, setExportPassConfirm] = useState("");
  const [showExportPass, setShowExportPass] = useState(false);
  const [showExportPassConfirm, setShowExportPassConfirm] = useState(false);
  const [importPass, setImportPass] = useState("");
  const [showImportPass, setShowImportPass] = useState(false);
  const [importFile, setImportFile] = useState<File | null>(null);
  const [importDragOver, setImportDragOver] = useState(false);
  const [importPreview, setImportPreview] = useState<InspectProfilesResponse | null>(null);
  const [selectedImportKeys, setSelectedImportKeys] = useState<string[]>([]);
  const [backupInlineError, setBackupInlineError] = useState<string | null>(null);
  const [overwriteImport, setOverwriteImport] = useState(false);
  const [includeChromeUserData, setIncludeChromeUserData] = useState(true);
  const [selectedExportKeys, setSelectedExportKeys] = useState<string[]>([]);

  const closeBackupModal = useCallback(() => {
    setBackupModalMode(null);
    setExportStep("select");
    setImportStep("file");
    setExportPass("");
    setExportPassConfirm("");
    setShowExportPass(false);
    setShowExportPassConfirm(false);
    setImportPass("");
    setShowImportPass(false);
    setImportFile(null);
    setImportDragOver(false);
    setImportPreview(null);
    setSelectedImportKeys([]);
    setBackupInlineError(null);
    setOverwriteImport(false);
  }, []);

  const openExportModal = useCallback(() => {
    setBackupInlineError(null);
    setExportPass("");
    setExportPassConfirm("");
    setShowExportPass(false);
    setShowExportPassConfirm(false);
    setExportStep("select");
    setSelectedExportKeys(profiles.map((p) => `${p.provider}/${p.id}`));
    setBackupModalMode("export");
  }, [profiles]);

  const openImportModal = useCallback(() => {
    setBackupInlineError(null);
    setImportPass("");
    setShowImportPass(false);
    setImportFile(null);
    setImportDragOver(false);
    setImportPreview(null);
    setSelectedImportKeys([]);
    setOverwriteImport(false);
    setImportStep("file");
    setBackupModalMode("import");
  }, []);

  const formatBytesLabel = (bytes: number) => {
    const kb = bytes / 1024;
    return kb >= 1024 ? `${(kb / 1024).toFixed(2)} MB` : `${kb.toFixed(1)} KB`;
  };

  const backupProfileGroups = useMemo(() => {
    return PROVIDERS.map((prov) => ({
      provider: prov,
      items: profiles.filter((p) => p.provider === prov.id),
    })).filter((g) => g.items.length > 0);
  }, [profiles]);

  const importPreviewGroups = useMemo(() => {
    const list: InspectProfileItem[] = importPreview?.profiles ?? [];
    return PROVIDERS.map((prov) => ({
      provider: prov,
      items: list.filter((p) => p.provider === prov.id),
    })).filter((g) => g.items.length > 0);
  }, [importPreview]);

  const selectedImportConflictCount = useMemo(() => {
    if (!importPreview) return 0;
    return importPreview.profiles.filter(
      (p) => p.exists && selectedImportKeys.includes(`${p.provider}/${p.profileId}`),
    ).length;
  }, [importPreview, selectedImportKeys]);

  const previewNewCount = useMemo(() => {
    if (!importPreview) return 0;
    return importPreview.profiles.filter((p) => !p.exists).length;
  }, [importPreview]);

  const previewExistsCount = useMemo(() => {
    if (!importPreview) return 0;
    return importPreview.profiles.filter((p) => p.exists).length;
  }, [importPreview]);

  const toggleExportProfileKey = useCallback((key: string) => {
    setSelectedExportKeys((prev) =>
      prev.includes(key) ? prev.filter((item) => item !== key) : [...prev, key],
    );
  }, []);

  const toggleExportProviderGroup = useCallback((keys: string[]) => {
    setSelectedExportKeys((prev) => {
      const allSelected = keys.every((k) => prev.includes(k));
      if (allSelected) {
        return prev.filter((k) => !keys.includes(k));
      }
      const next = new Set(prev);
      for (const k of keys) next.add(k);
      return Array.from(next);
    });
  }, []);

  const toggleImportProfileKey = useCallback((key: string) => {
    setSelectedImportKeys((prev) =>
      prev.includes(key) ? prev.filter((item) => item !== key) : [...prev, key],
    );
  }, []);

  const toggleImportProviderGroup = useCallback((keys: string[]) => {
    setSelectedImportKeys((prev) => {
      const allSelected = keys.every((k) => prev.includes(k));
      if (allSelected) {
        return prev.filter((k) => !keys.includes(k));
      }
      const next = new Set(prev);
      for (const k of keys) next.add(k);
      return Array.from(next);
    });
  }, []);

  const handleSelectImportFile = useCallback((file: File | null | undefined) => {
    if (!file) return;
    setBackupInlineError(null);
    setImportPreview(null);
    setSelectedImportKeys([]);
    setImportPass("");
    setImportFile(file);
    setImportStep("unlock");
  }, []);

  const applyCatalogResponse = (res: {
    data: ModelItem[];
    providerEnabled?: Record<string, boolean>;
  }) => {
    setModels(res.data);
    if (res.providerEnabled) setProviderEnabled(res.providerEnabled);
  };

  const prevLoginStateRef = useRef<
    Record<string, { loginInProgress: boolean; signedIn: boolean }>
  >({});
  const browserBtnGuardUntilRef = useRef<Record<string, number>>({});

  const load = useCallback(async () => {
    try {
      const [pRes, mRes, bRes, fRes] = await Promise.all([
        hubApi.listProfiles(),
        hubApi.listModels(),
        hubApi.listBrowsers(),
        hubApi.getFailover().catch(() => null),
      ]);
      const now = Date.now();
      const nextLoginState: Record<string, { loginInProgress: boolean; signedIn: boolean }> = {};
      for (const p of pRes.data) {
        const key = `${p.provider}/${p.id}`;
        const signedIn = isProfileSignedIn(p);
        const loginInProgress = Boolean(p.loginInProgress);
        const prev = prevLoginStateRef.current[key];
        if (prev && ((prev.loginInProgress && !loginInProgress) || (!prev.signedIn && signedIn))) {
          browserBtnGuardUntilRef.current[key] = now + 900;
        }
        nextLoginState[key] = { loginInProgress, signedIn };
      }
      prevLoginStateRef.current = nextLoginState;
      setProfiles(pRes.data);
      setHeadedMap(
        Object.fromEntries(
          pRes.data.map((p) => [`${p.provider}/${p.id}`, p.windowMode === "headed"]),
        ),
      );
      applyCatalogResponse(mRes);
      setBrowsers(bRes.data);
      if (fRes) setFailover(fRes);
    } catch (e) {
      notify(isVi ? `Lỗi nạp dữ liệu: ${(e as Error).message}` : `Load failed: ${(e as Error).message}`);
    }
  }, [isVi, notify]);

  useEffect(() => {
    void load();
  }, [load]);

  const lastFocusRef = useRef(0);
  useEffect(() => {
    const onFocus = () => {
      const now = Date.now();
      if (now - lastFocusRef.current < 5000) return;
      lastFocusRef.current = now;
      void load();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [load]);

  const hasLoginInProgress = profiles.some((p) => p.loginInProgress);
  useEffect(() => {
    if (!hasLoginInProgress) return;
    const timer = window.setInterval(() => void load(), 2500);
    return () => window.clearInterval(timer);
  }, [hasLoginInProgress, load]);

  useEffect(() => {
    if (!backupModalMode) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeBackupModal();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [backupModalMode, closeBackupModal]);

  const runAction = async (key: string, fn: () => Promise<unknown>, okMsg: string) => {
    setBusy(key);
    try {
      await fn();
      notify(okMsg);
      await load();
    } catch (e) {
      notify(isVi ? `Lỗi: ${(e as Error).message}` : `Error: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  };

  const isFailoverView = selectedKey === FAILOVER_KEY;
  const activeProviderMeta = useMemo(
    () => PROVIDERS.find((p) => p.id === selectedKey) ?? PROVIDERS[0],
    [selectedKey],
  );
  const isProviderOn = providerEnabled[activeProviderMeta.id] ?? true;

  const providerProfiles = useMemo(
    () => profiles.filter((p) => p.provider === activeProviderMeta.id),
    [profiles, activeProviderMeta.id],
  );

  const providerModelsAll = useMemo(
    () => models.filter((m) => getModelProvider(m) === activeProviderMeta.id),
    [models, activeProviderMeta.id],
  );

  const catalogProfileSummary = useMemo(() => {
    const map: Record<string, { count: number; summaryLines: string[] }> = {};
    for (const m of providerModelsAll) {
      const pids = new Set<string>(m.supported_profiles ?? []);
      if (m.profile_reasoning_levels) {
        for (const pid of Object.keys(m.profile_reasoning_levels)) {
          pids.add(pid);
        }
      }
      const slug = m.id.includes("/") ? m.id.split("/").slice(1).join("/") : m.id;
      const label = shortModelLabel(m.display_name, slug);
      for (const pid of pids) {
        if (!map[pid]) map[pid] = { count: 0, summaryLines: [] };
        map[pid].count += 1;
        const lvls = m.profile_reasoning_levels?.[pid];
        const lvlText = formatScanLevels(lvls);
        map[pid].summaryLines.push(lvlText ? `${label} (${lvlText})` : label);
      }
    }
    return map;
  }, [providerModelsAll]);

  const visibleModels = useMemo(() => {
    const q = modelSearch.trim().toLowerCase();
    if (!q) return providerModelsAll;
    return providerModelsAll.filter(
      (m) => m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q),
    );
  }, [providerModelsAll, modelSearch]);

  const statusInfo = (p: ProfileItem): { label: string; cls: string } => {
    if (p.loginInProgress || p.status === "signing_in") {
      return { label: isVi ? "Đang đăng nhập..." : "Signing in...", cls: "cooldown" };
    }
    if (p.status === "paused") return { label: "Paused", cls: "paused" };
    if (p.status === "blocked") return { label: "Blocked", cls: "error" };
    if (p.status === "signed_out") return { label: "Signed out", cls: "signed_out" };
    if (p.status === "needs_sign_in") {
      return { label: t("setup.statusNeedsSignIn"), cls: "cooldown" };
    }
    if (p.status === "cooldown") {
      if (p.resetAtMs) {
        const d = new Date(p.resetAtMs);
        const now = new Date();
        const hhmm = `${d.getHours().toString().padStart(2, "0")}:${d.getMinutes().toString().padStart(2, "0")}`;
        const label =
          d.toDateString() !== now.toDateString()
            ? `Cooldown · ${hhmm} (${d.getDate().toString().padStart(2, "0")}/${(d.getMonth() + 1).toString().padStart(2, "0")})`
            : `Cooldown · ${hhmm}`;
        return { label, cls: "cooldown" };
      }
      return { label: "Cooldown", cls: "cooldown" };
    }
    return { label: "Ready", cls: "ready" };
  };

  const handleSelectProvider = (id: string) => {
    setSelectedKey(id);
    setShowAddForm(false);
    setModelSearch("");
    setMenuState(null);
  };

  const handleAddProfile = async (e: React.FormEvent) => {
    e.preventDefault();
    const id = newId.trim().toLowerCase();
    if (!id) return;
    await runAction(
      "create",
      () => hubApi.createProfile(activeProviderMeta.id, id, newName.trim() || undefined),
      isVi
        ? `Đã tạo tài khoản ${activeProviderMeta.id}/${id}`
        : `Created account ${activeProviderMeta.id}/${id}`,
    );
    setNewId("");
    setNewName("");
    setShowAddForm(false);
  };

  const handleToggleProvider = async () => {
    const next = !isProviderOn;
    try {
      await hubApi.toggleProvider(activeProviderMeta.id, next);
      setProviderEnabled((prev) => ({ ...prev, [activeProviderMeta.id]: next }));
      await load();
      notify(
        t(next ? "models.toggleOkOn" : "models.toggleOkOff").replace(
          "{p}",
          activeProviderMeta.id,
        ),
      );
    } catch (e) {
      notify(t("models.toggleErr").replace("{e}", (e as Error).message));
    }
  };

  const mergeProfilesIntoReport = (
    providerId: string,
    incomingProfiles: ProfileScanResult[],
    fallbackDurationMs: number,
  ) => {
    setScanReportsByProvider((prev) => {
      const existing = prev[providerId];
      const baseProfiles = existing
        ? existing.profiles.filter((p) => p.profileId !== providerId)
        : [];
      const nextProfiles = [...baseProfiles];
      for (const incoming of incomingProfiles) {
        const idx = nextProfiles.findIndex((p) => p.profileId === incoming.profileId);
        if (idx >= 0) {
          nextProfiles[idx] = incoming;
        } else {
          nextProfiles.push(incoming);
        }
      }
      const totalDuration =
        nextProfiles.length > 0
          ? nextProfiles.reduce((acc, item) => acc + item.durationMs, 0)
          : fallbackDurationMs;
      return {
        ...prev,
        [providerId]: {
          provider: providerId,
          scannedAtMs: Date.now(),
          durationMs: totalDuration,
          profiles: nextProfiles,
        },
      };
    });
    setScannedProfilesSession((prev) => {
      const next = { ...prev };
      for (const item of incomingProfiles) {
        if (item.profileId !== providerId) {
          next[`${providerId}/${item.profileId}`] = item;
        }
      }
      return next;
    });
    setScanCollapsedByProvider((prev) => ({ ...prev, [providerId]: false }));
  };

  const handleRefreshProviderModels = async () => {
    const providerId = activeProviderMeta.id;
    const startedAt = Date.now();
    setBusy(`refresh:${providerId}`);
    try {
      const res = await hubApi.refreshModels(providerId);
      applyCatalogResponse(res);
      const elapsed = Date.now() - startedAt;
      if (res.scanReport && res.scanReport.profiles.length > 0) {
        mergeProfilesIntoReport(
          providerId,
          res.scanReport.profiles,
          res.scanReport.durationMs ?? elapsed,
        );
      } else {
        const provModels = res.data.filter((m) => getModelProvider(m) === providerId);
        mergeProfilesIntoReport(
          providerId,
          [
            {
              profileId: providerId,
              status: provModels.length > 0 ? "ok" : "warning",
              durationMs: elapsed,
              models: provModels.map((m) => ({
                id: m.id,
                slug: m.id.includes("/") ? m.id.split("/").slice(1).join("/") : m.id,
                displayName: m.display_name,
                supportsReasoning: m.supports_reasoning,
                supportedReasoningLevels: m.supported_reasoning_levels ?? [],
              })),
              warnings:
                provModels.length > 0
                  ? []
                  : [isVi ? "Không tìm thấy model nào." : "No models found."],
            },
          ],
          elapsed,
        );
      }
      setScanOnlyIssuesByProvider((prev) => ({ ...prev, [providerId]: false }));
      await load();
      notify(t("models.refreshOk").replace("{p}", providerId));
    } catch (e) {
      const errMsg = (e as Error).message;
      const elapsed = Date.now() - startedAt;
      mergeProfilesIntoReport(
        providerId,
        [
          {
            profileId: providerId,
            status: "error",
            durationMs: elapsed,
            models: [],
            error: errMsg,
            warnings: [],
          },
        ],
        elapsed,
      );
      await load();
      notify(
        t("models.refreshErr")
          .replace("{p}", providerId)
          .replace("{e}", errMsg),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleRefreshSingleProfileModels = async (providerId: string, profileId: string) => {
    const key = `${providerId}/${profileId}`;
    const startedAt = Date.now();
    setBusy(`fetch:${key}`);
    try {
      const res = await hubApi.refreshModels(providerId, profileId);
      applyCatalogResponse(res);
      const elapsed = Date.now() - startedAt;
      const singleProfile =
        res.scanReport?.profiles[0] ??
        ({
          profileId,
          status: "ok",
          durationMs: elapsed,
          models: res.data
            .filter((m) => getModelProvider(m) === providerId)
            .map((m) => ({
              id: m.id,
              slug: m.id.includes("/") ? m.id.split("/").slice(1).join("/") : m.id,
              displayName: m.display_name,
              supportsReasoning: m.supports_reasoning,
              supportedReasoningLevels: m.supported_reasoning_levels ?? [],
            })),
          warnings: [],
        } satisfies ProfileScanResult);
      mergeProfilesIntoReport(
        providerId,
        [singleProfile],
        res.scanReport?.durationMs ?? elapsed,
      );
      await load();
      notify(isVi ? `Đã quét danh sách model cho ${key}` : `Fetched models for ${key}`);
    } catch (e) {
      const errMsg = (e as Error).message;
      const elapsed = Date.now() - startedAt;
      mergeProfilesIntoReport(
        providerId,
        [
          {
            profileId,
            status: "error",
            durationMs: elapsed,
            models: [],
            error: errMsg,
            warnings: [],
          },
        ],
        elapsed,
      );
      await load();
      notify(isVi ? `Lỗi: ${errMsg}` : `Error: ${errMsg}`);
    } finally {
      setBusy(null);
    }
  };

  const handleOverrideModel = async (id: string, enabled: boolean, reasoningOverride?: string) => {
    try {
      await hubApi.overrideModel(id, enabled, reasoningOverride ?? "");
      await load();
      notify(t("models.overrideOk").replace("{id}", id));
    } catch (e) {
      notify(t("models.overrideErr").replace("{e}", (e as Error).message));
    }
  };

  const handleResetModels = async () => {
    try {
      const res = await hubApi.resetModels();
      applyCatalogResponse(res);
      notify(t("models.resetOk"));
    } catch (e) {
      notify(t("models.resetErr").replace("{e}", (e as Error).message));
    }
  };

  const toggleProviderInList = (list: string[], id: string) =>
    list.includes(id) ? list.filter((x) => x !== id) : [...list, id];

  const activeMenuProfile = menuState
    ? profiles.find((p) => `${p.provider}/${p.id}` === menuState.key) ?? null
    : null;

  const activeScanReport = !isFailoverView
    ? scanReportsByProvider[activeProviderMeta.id] ?? null
    : null;
  const activeScanOnlyIssues = Boolean(scanOnlyIssuesByProvider[activeProviderMeta.id]);
  const activeScanCollapsed = Boolean(scanCollapsedByProvider[activeProviderMeta.id]);

  return (
    <div className="providers-container">
      {/* Thanh tác vụ gọn đầu trang */}
      <div className="providers-top-actions">
        <button type="button" className="btn" onClick={openExportModal}>
          <FileOutput size={14} />
          <span>{t("setup.backupExportBtn")}</span>
        </button>
        <button type="button" className="btn" onClick={openImportModal}>
          <FileInput size={14} />
          <span>{t("setup.backupImportBtn")}</span>
        </button>
        <button
          type="button"
          className="btn"
          onClick={() => void handleResetModels()}
        >
          <RotateCcw size={13} />
          <span>{isVi ? "Khôi phục model" : "Reset models"}</span>
        </button>
      </div>

      {!gatewayStartupError && browsers.length === 0 && (
        <div className="banner-warn">
          <div className="row">
            <AlertTriangle size={15} />
            <span>{t("setup.noBrowserBanner")}</span>
          </div>
          <button
            type="button"
            className="btn primary"
            disabled={busy === "install-browser"}
            onClick={() =>
              void runAction(
                "install-browser",
                () => hubApi.installBrowser(),
                t("setup.installCftOk"),
              )
            }
          >
            <Download size={13} />{" "}
            {busy === "install-browser" ? t("setup.installing") : t("setup.installCft")}
          </button>
        </div>
      )}

      {/* Bố cục Master–Detail kiểu Cherry Studio V2 */}
      <div className="providers-shell">
        <aside className="providers-rail" aria-label={isVi ? "Danh sách nhà cung cấp" : "Providers"}>
          <div className="providers-rail-group">
            {PROVIDERS.map((prov) => {
              const pList = profiles.filter((p) => p.provider === prov.id);
              const readyCount = pList.filter((p) => !p.disabled && p.status === "ready").length;
              const totalCount = pList.length;
              const mCount = models.filter((m) => getModelProvider(m) === prov.id).length;
              const enabled = providerEnabled[prov.id] ?? true;
              const dotCls = !enabled
                ? "off"
                : readyCount > 0
                  ? "ready"
                  : totalCount > 0
                    ? "warn"
                    : "off";
              const isActive = selectedKey === prov.id;
              return (
                <button
                  key={prov.id}
                  type="button"
                  className={`providers-rail-item ${isActive ? "active" : ""} ${!enabled ? "dim" : ""}`}
                  onClick={() => handleSelectProvider(prov.id)}
                >
                  <span className={`providers-rail-dot ${dotCls}`} aria-hidden="true" />
                  <span className="providers-rail-info">
                    <span className="providers-rail-name">{prov.shortName}</span>
                    <span className="providers-rail-meta mono">
                      {readyCount}/{totalCount} {isVi ? "tk" : "acc"} · {mCount} model
                    </span>
                  </span>
                </button>
              );
            })}
          </div>

          <div className="providers-rail-sep" />

          <button
            type="button"
            className={`providers-rail-item ${isFailoverView ? "active" : ""}`}
            onClick={() => handleSelectProvider(FAILOVER_KEY)}
          >
            <Shuffle size={14} className="providers-rail-icon" />
            <span className="providers-rail-info">
              <span className="providers-rail-name">
                {isVi ? "Điều phối & Failover" : "Failover & Balance"}
              </span>
              <span className="providers-rail-meta">
                {isVi ? "Auto-Switch · Load Balance" : "Auto-Switch · Load Balance"}
              </span>
            </span>
          </button>
        </aside>

        <section className="providers-detail">
          {isFailoverView ? (
            <>
              <div className="providers-detail-head">
                <div className="providers-detail-head-info">
                  <h2 className="providers-detail-title">{t("setup.failoverTitle")}</h2>
                  <p className="providers-detail-desc">{t("setup.failoverDesc")}</p>
                </div>
                {failover && (
                  <button
                    type="button"
                    className="btn primary"
                    style={{ flexShrink: 0 }}
                    disabled={busy === "failover"}
                    onClick={() =>
                      void runAction(
                        "failover",
                        () => hubApi.saveFailover(failover),
                        t("setup.failoverSaved"),
                      )
                    }
                  >
                    {t("common.save")}
                  </button>
                )}
              </div>

              {!failover ? (
                <div className="providers-empty">{t("common.loading")}</div>
              ) : (
                <div className="providers-failover-body">
                  <div className="settings-section">
                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-title">{t("setup.failoverQuota")}</div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "Tự chuyển sang tài khoản dự phòng khi tài khoản hiện tại chạm giới hạn."
                            : "Automatically switch to a standby account when quota is exhausted."}
                        </div>
                      </div>
                      <div className="settings-row-control">
                        <button
                          type="button"
                          role="switch"
                          aria-checked={failover.autoSwitchOnQuota}
                          aria-label={t("setup.failoverQuota")}
                          className={`ui-switch ${failover.autoSwitchOnQuota ? "checked" : ""}`}
                          onClick={() =>
                            setFailover({
                              ...failover,
                              autoSwitchOnQuota: !failover.autoSwitchOnQuota,
                            })
                          }
                        >
                          <span className="ui-switch-thumb" />
                        </button>
                      </div>
                    </div>

                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-title">{t("setup.failoverAuth")}</div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "Bỏ qua tài khoản hết hạn phiên đăng nhập khi định tuyến lượt mới."
                            : "Skip signed-out accounts when routing new turns."}
                        </div>
                      </div>
                      <div className="settings-row-control">
                        <button
                          type="button"
                          role="switch"
                          aria-checked={failover.autoSwitchOnAuth}
                          aria-label={t("setup.failoverAuth")}
                          className={`ui-switch ${failover.autoSwitchOnAuth ? "checked" : ""}`}
                          onClick={() =>
                            setFailover({
                              ...failover,
                              autoSwitchOnAuth: !failover.autoSwitchOnAuth,
                            })
                          }
                        >
                          <span className="ui-switch-thumb" />
                        </button>
                      </div>
                    </div>

                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-title">{t("setup.failoverLb")}</div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "San tải các luồng mới sang tài khoản rảnh hơn trong cùng nhà cung cấp."
                            : "Distribute new threads to idle accounts within the same provider."}
                        </div>
                      </div>
                      <div className="settings-row-control">
                        <button
                          type="button"
                          role="switch"
                          aria-checked={failover.loadBalance}
                          aria-label={t("setup.failoverLb")}
                          className={`ui-switch ${failover.loadBalance ? "checked" : ""}`}
                          onClick={() =>
                            setFailover({ ...failover, loadBalance: !failover.loadBalance })
                          }
                        >
                          <span className="ui-switch-thumb" />
                        </button>
                      </div>
                    </div>
                  </div>

                  <div className="providers-section-block">
                    <div className="providers-section-head">
                      <span className="providers-section-label">{t("setup.failoverAsProviders")}</span>
                      <span className="providers-section-hint">
                        {failover.autoSwitchProviders.length === 0
                          ? isVi
                            ? "Mặc định: tất cả"
                            : "Default: all"
                          : isVi
                            ? `Đã chọn ${failover.autoSwitchProviders.length}/${PROVIDERS.length}`
                            : `Selected ${failover.autoSwitchProviders.length}/${PROVIDERS.length}`}
                      </span>
                    </div>
                    <div className="models-provider-pills">
                      {PROVIDERS.map((p) => {
                        const active = failover.autoSwitchProviders.includes(p.id);
                        return (
                          <button
                            key={`as-${p.id}`}
                            type="button"
                            aria-pressed={active}
                            className={`providers-select-chip ${active ? "is-selected" : ""}`}
                            onClick={() =>
                              setFailover({
                                ...failover,
                                autoSwitchProviders: toggleProviderInList(
                                  failover.autoSwitchProviders,
                                  p.id,
                                ),
                              })
                            }
                          >
                            <span className="providers-select-check" aria-hidden="true">
                              {active && <Check size={10} strokeWidth={3} />}
                            </span>
                            <span>{p.shortName}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <div className="providers-section-block">
                    <div className="providers-section-head">
                      <span className="providers-section-label">{t("setup.failoverLbProviders")}</span>
                      <span className="providers-section-hint">
                        {failover.loadBalanceProviders.length === 0
                          ? isVi
                            ? "Mặc định: tất cả"
                            : "Default: all"
                          : isVi
                            ? `Đã chọn ${failover.loadBalanceProviders.length}/${PROVIDERS.length}`
                            : `Selected ${failover.loadBalanceProviders.length}/${PROVIDERS.length}`}
                      </span>
                    </div>
                    <div className="models-provider-pills">
                      {PROVIDERS.map((p) => {
                        const active = failover.loadBalanceProviders.includes(p.id);
                        return (
                          <button
                            key={`lb-${p.id}`}
                            type="button"
                            aria-pressed={active}
                            className={`providers-select-chip ${active ? "is-selected" : ""}`}
                            onClick={() =>
                              setFailover({
                                ...failover,
                                loadBalanceProviders: toggleProviderInList(
                                  failover.loadBalanceProviders,
                                  p.id,
                                ),
                              })
                            }
                          >
                            <span className="providers-select-check" aria-hidden="true">
                              {active && <Check size={10} strokeWidth={3} />}
                            </span>
                            <span>{p.shortName}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </div>
              )}
            </>
          ) : (
            <>
              {/* Header của provider đang chọn */}
              <div className="providers-detail-head">
                <div className="providers-detail-title-wrap">
                  <h2 className="providers-detail-title">{activeProviderMeta.name}</h2>
                  <span className={`badge ${isProviderOn ? "ready" : "paused"}`}>
                    {isProviderOn ? t("models.providerOn") : t("models.providerOff")}
                  </span>
                </div>
                <div className="providers-detail-actions">
                  <button
                    type="button"
                    className="btn"
                    disabled={busy === `refresh:${activeProviderMeta.id}`}
                    onClick={() => void handleRefreshProviderModels()}
                  >
                    <RefreshCw
                      size={13}
                      className={busy === `refresh:${activeProviderMeta.id}` ? "chat-spin" : ""}
                    />
                    <span>
                      {busy === `refresh:${activeProviderMeta.id}`
                        ? t("models.scanning")
                        : isVi
                          ? "Quét model"
                          : "Fetch models"}
                    </span>
                  </button>
                  <button
                    type="button"
                    className="btn primary"
                    onClick={() => setShowAddForm((prev) => !prev)}
                  >
                    <Plus size={13} />
                    <span>{isVi ? "Thêm tài khoản" : "Add account"}</span>
                  </button>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={isProviderOn}
                    aria-label={`${activeProviderMeta.name} toggle`}
                    className={`ui-switch ${isProviderOn ? "checked" : ""}`}
                    onClick={() => void handleToggleProvider()}
                  >
                    <span className="ui-switch-thumb" />
                  </button>
                </div>
              </div>

              {/* Panel kết quả quét model (dùng chung cả 6 provider) */}
              {activeScanReport && (() => {
                const okCount = activeScanReport.profiles.filter((p) => p.status === "ok").length;
                const warnCount = activeScanReport.profiles.filter((p) => p.status === "warning").length;
                const errCount = activeScanReport.profiles.filter((p) => p.status === "error").length;
                const summaryParts: string[] = [];
                if (okCount > 0) summaryParts.push(`${okCount} OK`);
                if (warnCount > 0) {
                  summaryParts.push(`${warnCount} ${isVi ? "cảnh báo" : "warn"}`);
                }
                if (errCount > 0) {
                  summaryParts.push(`${errCount} ${isVi ? "lỗi" : "err"}`);
                }
                const summaryCls = errCount > 0 ? "error" : warnCount > 0 ? "warning" : "ready";
                const isSingle = activeScanReport.profiles.length === 1;
                const filteredProfiles =
                  activeScanOnlyIssues && !isSingle
                    ? activeScanReport.profiles.filter((p) => p.status !== "ok")
                    : activeScanReport.profiles;

                return (
                  <section
                    className="providers-scan-report"
                    aria-label={isVi ? "Kết quả quét model" : "Model scan results"}
                  >
                    <div className="providers-scan-head">
                      <div className="providers-scan-head-left">
                        <span className="providers-scan-title">
                          {isSingle
                            ? isVi
                              ? `Kết quả quét · ${activeProviderMeta.id}/${activeScanReport.profiles[0].profileId}`
                              : `Scan result · ${activeProviderMeta.id}/${activeScanReport.profiles[0].profileId}`
                            : isVi
                              ? `Kết quả quét model · ${activeProviderMeta.name} (${activeScanReport.profiles.length})`
                              : `Model scan results · ${activeProviderMeta.name} (${activeScanReport.profiles.length})`}
                        </span>
                        <span className={`badge ${summaryCls}`}>
                          {summaryParts.join(" · ") || "0"}
                        </span>
                        <span className="providers-scan-meta mono">
                          {formatScanClock(activeScanReport.scannedAtMs)} ·{" "}
                          {formatDurationMs(activeScanReport.durationMs)}
                        </span>
                      </div>

                      <div className="providers-scan-head-actions">
                        {!isSingle && (
                          <button
                            type="button"
                            className={`providers-scan-filter-btn ${activeScanOnlyIssues ? "is-active" : ""}`}
                            onClick={() =>
                              setScanOnlyIssuesByProvider((prev) => ({
                                ...prev,
                                [activeProviderMeta.id]: !prev[activeProviderMeta.id],
                              }))
                            }
                          >
                            {isVi ? "Chỉ hiện cảnh báo/lỗi" : "Issues only"}
                          </button>
                        )}
                        <button
                          type="button"
                          className="providers-scan-filter-btn"
                          onClick={() =>
                            setScanCollapsedByProvider((prev) => ({
                              ...prev,
                              [activeProviderMeta.id]: !prev[activeProviderMeta.id],
                            }))
                          }
                        >
                          {activeScanCollapsed
                            ? isVi
                              ? "Mở rộng"
                              : "Expand"
                            : isVi
                              ? "Thu gọn"
                              : "Collapse"}
                        </button>
                        <button
                          type="button"
                          className="providers-scan-close-btn"
                          aria-label={isVi ? "Đóng kết quả quét" : "Close scan results"}
                          onClick={() =>
                            setScanReportsByProvider((prev) => {
                              const next = { ...prev };
                              delete next[activeProviderMeta.id];
                              return next;
                            })
                          }
                        >
                          <X size={13} />
                        </button>
                      </div>
                    </div>

                    {!activeScanCollapsed && (
                      <div className="providers-scan-rows">
                        {filteredProfiles.length === 0 ? (
                          <div className="providers-scan-empty">
                            {isVi
                              ? "Không có tài khoản nào gặp cảnh báo hay lỗi."
                              : "No accounts with warnings or errors."}
                          </div>
                        ) : (
                          filteredProfiles.map((prof) => {
                            const stCls =
                              prof.status === "ok"
                                ? "ready"
                                : prof.status === "warning"
                                  ? "warning"
                                  : "error";
                            const stLabel =
                              prof.status === "ok"
                                ? "OK"
                                : prof.status === "warning"
                                  ? isVi
                                    ? "Cảnh báo"
                                    : "Warning"
                                  : isVi
                                    ? "Lỗi"
                                    : "Error";
                            const retryTarget = providerProfiles.find(
                              (p) => p.id === prof.profileId,
                            );
                            const retryBusyKey = retryTarget
                              ? `fetch:${activeProviderMeta.id}/${prof.profileId}`
                              : `refresh:${activeProviderMeta.id}`;

                            return (
                              <div key={prof.profileId} className="providers-scan-row">
                                <div className="providers-scan-row-head">
                                  <div className="providers-scan-row-meta">
                                    <span className="providers-scan-profile-id mono">
                                      {prof.profileId}
                                    </span>
                                    <span className={`badge ${stCls}`}>{stLabel}</span>
                                    <span className="providers-scan-meta">
                                      {prof.models.length} model ·{" "}
                                      {formatDurationMs(prof.durationMs)}
                                    </span>
                                  </div>
                                  {prof.status !== "ok" && (
                                    <button
                                      type="button"
                                      className="providers-scan-retry-btn"
                                      disabled={busy === retryBusyKey}
                                      onClick={() => {
                                        if (retryTarget) {
                                          void handleRefreshSingleProfileModels(
                                            activeProviderMeta.id,
                                            prof.profileId,
                                          );
                                        } else {
                                          void handleRefreshProviderModels();
                                        }
                                      }}
                                    >
                                      {busy === retryBusyKey
                                        ? isVi
                                          ? "Đang quét..."
                                          : "Scanning..."
                                        : isVi
                                          ? "Quét lại"
                                          : "Retry"}
                                    </button>
                                  )}
                                </div>

                                {prof.models.length > 0 && (
                                  <div className="providers-scan-models">
                                    {prof.models.map((m) => {
                                      const isAuto = m.slug.toLowerCase() === "auto";
                                      const label = shortModelLabel(m.displayName, m.slug);
                                      const levelsText = formatScanLevels(
                                        m.supportedReasoningLevels,
                                      );
                                      if (levelsText) {
                                        return (
                                          <span key={m.id} className="providers-scan-chip">
                                            <span className="providers-scan-chip-name">{label}</span>
                                            <span className="providers-scan-thinking mono">
                                              {levelsText}
                                            </span>
                                          </span>
                                        );
                                      }
                                      if (isAuto) {
                                        return (
                                          <span
                                            key={m.id}
                                            className="providers-scan-chip is-auto"
                                          >
                                            <span>{label}</span>
                                          </span>
                                        );
                                      }
                                      return (
                                        <span key={m.id} className="providers-scan-chip">
                                          <span className="providers-scan-chip-name">{label}</span>
                                          <span className="providers-scan-no-thinking">
                                            {isVi ? "Không Thinking" : "No Thinking"}
                                          </span>
                                        </span>
                                      );
                                    })}
                                  </div>
                                )}

                                {prof.warnings.map((w, wi) => (
                                  <div key={wi} className="providers-scan-warn">
                                    {w}
                                  </div>
                                ))}
                                {prof.error && (
                                  <div className="providers-scan-err">{prof.error}</div>
                                )}
                              </div>
                            );
                          })
                        )}
                      </div>
                    )}
                  </section>
                );
              })()}

              {/* Khu vực 1: Tài khoản (Flat Divider Rows) */}
              <div className="providers-section-block">
                <div className="providers-section-head">
                  <span className="providers-section-label">
                    {isVi ? "Tài khoản" : "Accounts"} ({providerProfiles.length})
                  </span>
                </div>

                {showAddForm && (
                  <form className="providers-add-inline" onSubmit={(e) => void handleAddProfile(e)}>
                    <input
                      className="input mono"
                      placeholder={t("setup.profileIdPlaceholder")}
                      value={newId}
                      autoFocus
                      onChange={(e) => setNewId(e.target.value)}
                    />
                    <input
                      className="input"
                      placeholder={t("setup.displayNamePlaceholder")}
                      value={newName}
                      onChange={(e) => setNewName(e.target.value)}
                    />
                    <button
                      type="submit"
                      className="btn primary"
                      disabled={!newId.trim() || busy === "create"}
                    >
                      {isVi ? "Tạo" : "Create"}
                    </button>
                    <button
                      type="button"
                      className="btn"
                      onClick={() => {
                        setShowAddForm(false);
                        setNewId("");
                        setNewName("");
                      }}
                    >
                      {isVi ? "Hủy" : "Cancel"}
                    </button>
                  </form>
                )}

                <div className="providers-flat-list">
                  {providerProfiles.length === 0 ? (
                    <div className="providers-empty">
                      {t("setup.emptyProfiles")} ({activeProviderMeta.shortName})
                    </div>
                  ) : (
                    providerProfiles.map((p) => {
                      const key = `${p.provider}/${p.id}`;
                      const isHeaded = Boolean(headedMap[key]);
                      const st = statusInfo(p);
                      const signedIn = isProfileSignedIn(p);
                      const sessionScan = scannedProfilesSession[key];
                      const catalogScan = catalogProfileSummary[p.id];

                      const sessionScanTooltip = sessionScan
                        ? sessionScan.error
                          ? sessionScan.error
                          : [
                              ...sessionScan.models.map((m) => {
                                const lbl = shortModelLabel(m.displayName, m.slug);
                                const lvls = formatScanLevels(m.supportedReasoningLevels);
                                return lvls ? `${lbl} (${lvls})` : lbl;
                              }),
                              ...sessionScan.warnings,
                            ].join(" · ")
                        : "";

                      return (
                        <div
                          key={key}
                          className={`providers-account-row${p.disabled ? " is-paused" : ""}`}
                          onContextMenu={(e) => {
                            e.preventDefault();
                            setMenuState({
                              key,
                              rect: new DOMRect(e.clientX, e.clientY, 0, 0),
                            });
                          }}
                        >
                          <div className="providers-account-main">
                            <div className="providers-account-info">
                              <div className="providers-account-title-line">
                                <span className="providers-account-name">{p.displayName}</span>
                                <span className={`badge ${st.cls}`}>{st.label}</span>
                                {busy === `fetch:${key}` ? (
                                  <span className="badge neutral">
                                    {isVi ? "Đang quét..." : "Scanning..."}
                                  </span>
                                ) : sessionScan ? (
                                  <span
                                    className={`providers-scanned-tag ${
                                      sessionScan.status === "ok"
                                        ? "is-fresh"
                                        : sessionScan.status === "warning"
                                          ? "is-warn"
                                          : "is-err"
                                    }`}
                                    title={sessionScanTooltip}
                                  >
                                    {sessionScan.status === "ok" && (
                                      <Check size={10} strokeWidth={2.8} />
                                    )}
                                    <span>
                                      {sessionScan.status === "error"
                                        ? isVi
                                          ? "Quét lỗi"
                                          : "Scan failed"
                                        : isVi
                                          ? `Đã quét · ${sessionScan.models.length} model`
                                          : `Scanned · ${sessionScan.models.length}`}
                                    </span>
                                  </span>
                                ) : catalogScan && catalogScan.count > 0 ? (
                                  <span
                                    className="providers-scanned-tag"
                                    title={catalogScan.summaryLines.join(" · ")}
                                  >
                                    <span>
                                      {isVi
                                        ? `Đã quét · ${catalogScan.count} model`
                                        : `Scanned · ${catalogScan.count}`}
                                    </span>
                                  </span>
                                ) : null}
                                {p.provider === "gemini" && p.disableImageGeneration && (
                                  <span className="badge neutral">
                                    {isVi ? "Không tạo ảnh" : "No images"}
                                  </span>
                                )}
                                {p.preferHeaded && (
                                  <span className="badge neutral" style={{ fontSize: 10 }}>
                                    Headed
                                  </span>
                                )}
                              </div>
                              <div className="providers-account-sub mono">{key}</div>
                            </div>

                            <div className="providers-account-actions">
                              {p.loginInProgress ? (
                                <button
                                  key="login-done"
                                  type="button"
                                  className="btn primary"
                                  disabled={busy === `login-done:${key}`}
                                  onClick={() => {
                                    browserBtnGuardUntilRef.current[key] = Date.now() + 900;
                                    void runAction(
                                      `login-done:${key}`,
                                      async () => {
                                        await hubApi.completeLogin(p.provider, p.id);
                                        browserBtnGuardUntilRef.current[key] = Date.now() + 900;
                                        try {
                                          await hubApi.refreshModels(p.provider, p.id);
                                        } catch {
                                          // Bỏ qua lỗi fetch model nhẹ để không làm hỏng bước lưu phiên.
                                        }
                                      },
                                      isVi
                                        ? `Đã hoàn tất đăng nhập cho ${key}.`
                                        : `Completed sign-in for ${key}.`,
                                    );
                                  }}
                                >
                                  <CheckCircle2 size={13} />
                                  <span>{isVi ? "Hoàn tất" : "Finish"}</span>
                                </button>
                              ) : !signedIn ? (
                                <button
                                  key="sign-in"
                                  type="button"
                                  className="btn primary"
                                  disabled={busy === `login:${key}`}
                                  onClick={() =>
                                    void runAction(
                                      `login:${key}`,
                                      () => hubApi.loginProfile(p.provider, p.id),
                                      isVi
                                        ? `Đã mở cửa sổ đăng nhập cho ${key}.`
                                        : `Opened sign-in window for ${key}.`,
                                    )
                                  }
                                >
                                  <LogIn size={13} />
                                  <span>{t("setup.signIn")}</span>
                                </button>
                              ) : p.sessionRefreshDue ? (
                                <button
                                  key="sign-in-again"
                                  type="button"
                                  className="btn primary"
                                  disabled={busy === `login:${key}`}
                                  onClick={() =>
                                    void runAction(
                                      `login:${key}`,
                                      () => hubApi.loginProfile(p.provider, p.id),
                                      isVi
                                        ? `Đã mở cửa sổ đăng nhập lại cho ${key}.`
                                        : `Opened re-sign-in window for ${key}.`,
                                    )
                                  }
                                >
                                  <LogIn size={13} />
                                  <span>{t("setup.signInAgain")}</span>
                                </button>
                              ) : !p.disabled ? (
                                <button
                                  key="browser-toggle"
                                  type="button"
                                  className={`btn providers-browser-btn ${isHeaded ? "is-open" : ""}`}
                                  disabled={busy === `mode:${key}`}
                                  onClick={() => {
                                    if ((browserBtnGuardUntilRef.current[key] ?? 0) > Date.now()) {
                                      return;
                                    }
                                    const nextMode = isHeaded ? "headless-new" : "headed";
                                    void runAction(
                                      `mode:${key}`,
                                      async () => {
                                        await hubApi.setWindowMode(p.provider, p.id, nextMode);
                                        setHeadedMap((m) => ({
                                          ...m,
                                          [key]: nextMode === "headed",
                                        }));
                                      },
                                      isVi
                                        ? `Đã chuyển ${key} sang ${nextMode}`
                                        : `Switched ${key} to ${nextMode}`,
                                    );
                                  }}
                                >
                                  {isHeaded ? <EyeOff size={13} /> : <Eye size={13} />}
                                  <span>
                                    {isHeaded ? t("setup.hideBrowser") : t("setup.showBrowser")}
                                  </span>
                                </button>
                              ) : null}

                              <button
                                type="button"
                                role="switch"
                                aria-checked={!p.disabled}
                                aria-label={
                                  p.disabled
                                    ? isVi
                                      ? `Bật tài khoản ${p.displayName}`
                                      : `Enable account ${p.displayName}`
                                    : isVi
                                      ? `Tắt tài khoản ${p.displayName}`
                                      : `Disable account ${p.displayName}`
                                }
                                title={
                                  p.disabled
                                    ? isVi
                                      ? "Bật lại tài khoản"
                                      : "Enable account"
                                    : isVi
                                      ? "Tắt tài khoản (giữ phiên đăng nhập)"
                                      : "Disable account (keep session)"
                                }
                                className={`ui-switch ${!p.disabled ? "checked" : ""}`}
                                disabled={busy === `toggle:${key}`}
                                onClick={() =>
                                  void runAction(
                                    `toggle:${key}`,
                                    () =>
                                      p.disabled
                                        ? hubApi.resumeProfile(p.provider, p.id)
                                        : hubApi.pauseProfile(p.provider, p.id),
                                    p.disabled
                                      ? isVi
                                        ? `Đã bật lại ${key}`
                                        : `Enabled ${key}`
                                      : isVi
                                        ? `Đã tắt ${key} (giữ phiên)`
                                        : `Disabled ${key} (session kept)`,
                                  )
                                }
                              >
                                <span className="ui-switch-thumb" />
                              </button>

                              <button
                                type="button"
                                className="btn providers-more-btn"
                                aria-label={isVi ? "Thao tác khác" : "More actions"}
                                aria-haspopup="menu"
                                aria-expanded={menuState?.key === key}
                                onClick={(e) => {
                                  const rect = e.currentTarget.getBoundingClientRect();
                                  setMenuState((prev) =>
                                    prev?.key === key ? null : { key, rect },
                                  );
                                }}
                              >
                                <MoreHorizontal size={15} />
                              </button>
                            </div>
                          </div>

                          {p.sessionRefreshDue && !p.loginInProgress && (
                            <div className="providers-inline-note">
                              <span>{t("setup.sessionDue")}</span>
                              <button
                                type="button"
                                className="btn providers-note-btn"
                                disabled={busy === `snooze:${key}`}
                                onClick={() =>
                                  void runAction(
                                    `snooze:${key}`,
                                    () => hubApi.snoozeProfileRefreshReminder(p.provider, p.id),
                                    isVi
                                      ? `Đã gia hạn nhắc làm mới phiên 48h cho ${key}.`
                                      : `Snoozed 48h reminder for ${key}.`,
                                  )
                                }
                              >
                                {t("setup.snooze48h")}
                              </button>
                            </div>
                          )}

                          {p.loginInProgress && (
                            <div className="providers-inline-note">{t("setup.loginBanner")}</div>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>
              </div>

              {/* Khu vực 2: Models (Flat Divider Rows, không phân trang 15 dòng cứng) */}
              <div className="providers-section-block">
                <div className="providers-section-head">
                  <span className="providers-section-label">
                    Models ({providerModelsAll.length})
                  </span>
                  {providerModelsAll.length >= 4 && (
                    <div className="providers-model-search">
                      <Search size={12} className="models-search-icon" />
                      <input
                        className="input providers-model-search-input"
                        placeholder={isVi ? "Lọc model..." : "Filter models..."}
                        value={modelSearch}
                        onChange={(e) => setModelSearch(e.target.value)}
                      />
                      {modelSearch && (
                        <button
                          type="button"
                          className="settings-search-clear"
                          aria-label="Clear"
                          onClick={() => setModelSearch("")}
                        >
                          <X size={11} />
                        </button>
                      )}
                    </div>
                  )}
                </div>

                <div className="model-flat-list" role="list">
                  {visibleModels.length === 0 ? (
                    <div className="providers-empty">
                      {modelSearch
                        ? isVi
                          ? "Không có model khớp từ khóa."
                          : "No matching models."
                        : t("models.emptyProvider").replace(/\{p\}/g, activeProviderMeta.name)}
                    </div>
                  ) : (
                    visibleModels.map((m) => {
                      const profCount = m.supported_profiles?.length ?? 0;
                      const profTip = m.supported_profiles?.join(", ");
                      const levels =
                        m.supported_reasoning_levels && m.supported_reasoning_levels.length > 0
                          ? m.supported_reasoning_levels
                          : activeProviderMeta.id.includes("claude")
                            ? ["low", "medium", "high", "xhigh"]
                            : activeProviderMeta.id.includes("m365")
                              ? ["low", "high"]
                              : ["low", "medium", "high"];

                      return (
                        <div
                          key={m.id}
                          role="listitem"
                          className={`model-flat-row ${!isProviderOn || !m.enabled ? "is-dim" : ""}`}
                        >
                          <div className="model-flat-info">
                            <div className="model-flat-title-line">
                              <span className="model-flat-name">{m.display_name || m.id}</span>
                              {m.supports_reasoning && (
                                <span className="picker-reasoning-badge">Thinking</span>
                              )}
                            </div>
                            <div className="mono model-flat-id" title={profTip}>
                              {m.id}
                              {profCount > 0 ? ` · ${profCount} ${isVi ? "tài khoản" : "acc"}` : ""}
                            </div>
                          </div>

                          <div className="model-flat-controls">
                            {m.supports_reasoning ? (
                              <select
                                className="select model-flat-effort"
                                aria-label={`${m.id} reasoning effort`}
                                value={m.reasoning_override ?? ""}
                                onChange={(e) =>
                                  void handleOverrideModel(m.id, m.enabled, e.target.value)
                                }
                              >
                                <option value="">{t("models.effortDefault")}</option>
                                {levels.map((lvl) => (
                                  <option key={lvl} value={lvl}>
                                    {lvl === "low"
                                      ? t("models.effortLow")
                                      : lvl === "medium"
                                        ? t("models.effortMedium")
                                        : lvl === "high"
                                          ? t("models.effortHigh")
                                          : lvl === "xhigh"
                                            ? "XHigh"
                                            : lvl}
                                  </option>
                                ))}
                              </select>
                            ) : (
                              <span
                                className="providers-no-effort"
                                title={isVi ? "Model không hỗ trợ Thinking" : "No Thinking support"}
                              >
                                —
                              </span>
                            )}
                            <button
                              type="button"
                              role="switch"
                              aria-checked={m.enabled}
                              aria-label={`${m.display_name || m.id} enabled`}
                              className={`ui-switch ${m.enabled ? "checked" : ""}`}
                              onClick={() =>
                                void handleOverrideModel(m.id, !m.enabled, m.reasoning_override ?? "")
                              }
                            >
                              <span className="ui-switch-thumb" />
                            </button>
                          </div>
                        </div>
                      );
                    })
                  )}
                </div>
              </div>
            </>
          )}
        </section>
      </div>

      {/* Menu overflow cho từng profile */}
      {menuState && activeMenuProfile && (
        <ProfileOverflowMenu
          anchorRect={menuState.rect}
          profile={activeMenuProfile}
          isHeaded={Boolean(headedMap[menuState.key])}
          isVi={isVi}
          busyKey={busy}
          onClose={() => setMenuState(null)}
          onToggleBrowser={() => {
            const key = menuState.key;
            const isHeaded = Boolean(headedMap[key]);
            const nextMode = isHeaded ? "headless-new" : "headed";
            void runAction(
              `mode:${key}`,
              async () => {
                await hubApi.setWindowMode(
                  activeMenuProfile.provider,
                  activeMenuProfile.id,
                  nextMode,
                );
                setHeadedMap((m) => ({ ...m, [key]: nextMode === "headed" }));
              },
              isVi ? `Đã chuyển ${key} sang ${nextMode}` : `Switched ${key} to ${nextMode}`,
            );
          }}
          onFetchModels={() => {
            void handleRefreshSingleProfileModels(
              activeMenuProfile.provider,
              activeMenuProfile.id,
            );
          }}
          onToggleImageGen={() => {
            const key = menuState.key;
            const nextDisabled = !activeMenuProfile.disableImageGeneration;
            void runAction(
              `img:${key}`,
              () =>
                hubApi.setProfileImageGeneration(
                  activeMenuProfile.provider,
                  activeMenuProfile.id,
                  nextDisabled,
                ),
              nextDisabled
                ? isVi
                  ? `Đã tắt tạo ảnh cho ${key}`
                  : `Disabled image generation for ${key}`
                : isVi
                  ? `Đã cho phép tạo ảnh cho ${key}`
                  : `Enabled image generation for ${key}`,
            );
          }}
          onDelete={() => {
            const key = menuState.key;
            void runAction(
              `del:${key}`,
              () => hubApi.deleteProfile(activeMenuProfile.provider, activeMenuProfile.id),
              isVi ? `Đã xóa sạch ${key}` : `Deleted ${key}`,
            );
          }}
        />
      )}

      {/* Modal Xuất / Nhập .codexprofiles (2 luồng tách bạch) */}
      {backupModalMode &&
        createPortal(
          <div className="ws-modal-backdrop" onClick={closeBackupModal}>
            <div
              className="providers-modal-card"
              role="dialog"
              aria-modal="true"
              aria-label={
                backupModalMode === "export"
                  ? t("setup.backupExportTitle")
                  : t("setup.backupImportTitle")
              }
              onClick={(e) => e.stopPropagation()}
            >
              <div className="providers-modal-head">
                <div>
                  <h3 className="providers-modal-title">
                    {backupModalMode === "export"
                      ? t("setup.backupExportTitle")
                      : t("setup.backupImportTitle")}
                  </h3>
                  <p className="providers-detail-desc">
                    {backupModalMode === "export"
                      ? exportStep === "select"
                        ? t("setup.backupExportStep1Desc")
                        : t("setup.backupExportStep2Desc")
                      : importStep === "file"
                        ? t("setup.backupImportStep1Desc")
                        : importStep === "unlock"
                          ? t("setup.backupImportStep2Desc")
                          : t("setup.backupImportStep3Desc")}
                  </p>
                </div>
                <button
                  type="button"
                  className="chat-icon-btn"
                  aria-label="Close"
                  onClick={closeBackupModal}
                >
                  <X size={15} />
                </button>
              </div>

              {backupModalMode === "export" && exportStep === "select" && (
                <div className="providers-modal-body">
                  <div className="providers-backup-picker">
                    <div className="providers-backup-picker-head">
                      <span className="providers-backup-picker-title">
                        {t("setup.backupSelectProfiles")} ({selectedExportKeys.length}/
                        {profiles.length})
                      </span>
                      {profiles.length > 0 && (
                        <div className="providers-backup-picker-actions">
                          <button
                            type="button"
                            className="providers-backup-link"
                            onClick={() =>
                              setSelectedExportKeys(profiles.map((p) => `${p.provider}/${p.id}`))
                            }
                          >
                            {t("setup.backupSelectAll")}
                          </button>
                          <button
                            type="button"
                            className="providers-backup-link"
                            onClick={() => setSelectedExportKeys([])}
                          >
                            {t("setup.backupClearAll")}
                          </button>
                        </div>
                      )}
                    </div>
                    <div className="providers-backup-picker-list">
                      {backupProfileGroups.length === 0 ? (
                        <div className="providers-backup-empty">
                          {t("setup.backupEmptyProfiles")}
                        </div>
                      ) : (
                        backupProfileGroups.map(({ provider, items }) => {
                          const groupKeys = items.map((p) => `${p.provider}/${p.id}`);
                          const selectedInGroup = groupKeys.filter((k) =>
                            selectedExportKeys.includes(k),
                          ).length;
                          return (
                            <div key={provider.id} className="providers-backup-group">
                              <button
                                type="button"
                                className="providers-backup-group-title"
                                onClick={() => toggleExportProviderGroup(groupKeys)}
                              >
                                <span>{provider.shortName}</span>
                                <span className="providers-backup-group-count">
                                  {selectedInGroup}/{items.length}
                                </span>
                              </button>
                              <div className="providers-backup-chips">
                                {items.map((p) => {
                                  const key = `${p.provider}/${p.id}`;
                                  const checked = selectedExportKeys.includes(key);
                                  return (
                                    <button
                                      key={key}
                                      type="button"
                                      aria-pressed={checked}
                                      className={`providers-select-chip ${checked ? "is-selected" : ""}`}
                                      onClick={() => toggleExportProfileKey(key)}
                                    >
                                      <span className="providers-select-check" aria-hidden="true">
                                        {checked && <Check size={9} strokeWidth={3} />}
                                      </span>
                                      <span>{p.displayName || p.id}</span>
                                    </button>
                                  );
                                })}
                              </div>
                            </div>
                          );
                        })
                      )}
                    </div>
                  </div>

                  <div className="providers-modal-switch-row">
                    <span>{t("setup.backupIncludeChrome")}</span>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={includeChromeUserData}
                      aria-label={t("setup.backupIncludeChrome")}
                      className={`ui-switch ${includeChromeUserData ? "checked" : ""}`}
                      onClick={() => setIncludeChromeUserData((prev) => !prev)}
                    >
                      <span className="ui-switch-thumb" />
                    </button>
                  </div>

                  <p className="providers-detail-desc">{t("setup.backupGoogleSessionHint")}</p>

                  <div className="providers-modal-actions">
                    <button type="button" className="btn" onClick={closeBackupModal}>
                      {t("setup.backupCancel")}
                    </button>
                    <button
                      type="button"
                      className="btn primary"
                      disabled={selectedExportKeys.length === 0}
                      onClick={() => {
                        setBackupInlineError(null);
                        setExportStep("password");
                      }}
                    >
                      <span>
                        {t("setup.backupNext")} ({selectedExportKeys.length})
                      </span>
                    </button>
                  </div>
                </div>
              )}

              {backupModalMode === "export" && exportStep === "password" && (
                <form
                  className="providers-modal-body"
                  onSubmit={async (e) => {
                    e.preventDefault();
                    if (exportPass.trim().length < 4) {
                      setBackupInlineError(t("setup.backupPassTooShort"));
                      return;
                    }
                    if (exportPass !== exportPassConfirm) {
                      setBackupInlineError(t("setup.backupPassMismatch"));
                      return;
                    }
                    setBackupInlineError(null);
                    setBusy("export");
                    try {
                      const res = await hubApi.exportProfilesWithSaveDialog(exportPass, {
                        includeChromeUserData,
                        selectedProfiles: selectedExportKeys,
                      });
                      if (res.mode === "native") {
                        if (res.canceled) return;
                        const sizeLabel = formatBytesLabel(res.byteLen);
                        const where = res.savedPath ? ` → ${res.savedPath}` : "";
                        notify(
                          res.webviewCookieCount > 0
                            ? `Đã xuất ${res.profileCount} profile (${res.fileCount} tệp, ${res.webviewCookieCount} cookie WebView, ${sizeLabel})${where}`
                            : `Đã xuất ${res.profileCount} profile (${res.fileCount} tệp, ${sizeLabel})${where}`,
                        );
                        closeBackupModal();
                        return;
                      }
                      const sizeLabel = formatBytesLabel(res.blob.size);
                      const url = URL.createObjectURL(res.blob);
                      const a = document.createElement("a");
                      a.href = url;
                      a.download = res.filename;
                      a.click();
                      window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
                      notify(
                        res.webviewCookieCount > 0
                          ? `Đã xuất ${res.profileCount} profile (${res.fileCount} tệp, ${res.webviewCookieCount} cookie WebView, ${sizeLabel}).`
                          : `Đã xuất ${res.profileCount} profile (${res.fileCount} tệp, ${sizeLabel}).`,
                      );
                      closeBackupModal();
                    } catch (err) {
                      setBackupInlineError((err as Error).message);
                    } finally {
                      setBusy(null);
                    }
                  }}
                >
                  <div className="providers-backup-summary">
                    <div className="providers-backup-summary-meta">
                      <span className="providers-backup-summary-name">
                        {selectedExportKeys.length} profile
                      </span>
                      <span className="providers-backup-summary-sub">
                        {includeChromeUserData
                          ? t("setup.backupSummaryChrome")
                          : t("setup.backupSummaryWebviewOnly")}
                      </span>
                    </div>
                  </div>

                  <div className="providers-pass-field">
                    <input
                      autoFocus
                      className="input"
                      type={showExportPass ? "text" : "password"}
                      placeholder={t("setup.backupPassPlaceholder")}
                      value={exportPass}
                      onChange={(e) => {
                        setExportPass(e.target.value);
                        if (backupInlineError) setBackupInlineError(null);
                      }}
                    />
                    <button
                      type="button"
                      className="providers-pass-toggle"
                      aria-label={
                        showExportPass ? t("setup.backupHidePass") : t("setup.backupShowPass")
                      }
                      onClick={() => setShowExportPass((prev) => !prev)}
                    >
                      {showExportPass ? <EyeOff size={14} /> : <Eye size={14} />}
                    </button>
                  </div>

                  <div className="providers-pass-field">
                    <input
                      className="input"
                      type={showExportPassConfirm ? "text" : "password"}
                      placeholder={t("setup.backupPassConfirmPlaceholder")}
                      value={exportPassConfirm}
                      onChange={(e) => {
                        setExportPassConfirm(e.target.value);
                        if (backupInlineError) setBackupInlineError(null);
                      }}
                    />
                    <button
                      type="button"
                      className="providers-pass-toggle"
                      aria-label={
                        showExportPassConfirm
                          ? t("setup.backupHidePass")
                          : t("setup.backupShowPass")
                      }
                      onClick={() => setShowExportPassConfirm((prev) => !prev)}
                    >
                      {showExportPassConfirm ? <EyeOff size={14} /> : <Eye size={14} />}
                    </button>
                  </div>

                  {exportPassConfirm.length > 0 && exportPass !== exportPassConfirm && (
                    <div className="providers-backup-error">{t("setup.backupPassMismatch")}</div>
                  )}
                  {backupInlineError && (
                    <div className="providers-backup-error">{backupInlineError}</div>
                  )}

                  <div className="providers-modal-actions">
                    <button
                      type="button"
                      className="btn"
                      disabled={busy === "export"}
                      onClick={() => {
                        setBackupInlineError(null);
                        setExportStep("select");
                      }}
                    >
                      {t("setup.backupBack")}
                    </button>
                    <button
                      type="submit"
                      className="btn primary"
                      disabled={
                        busy === "export" ||
                        exportPass.trim().length < 4 ||
                        exportPass !== exportPassConfirm
                      }
                    >
                      <FileOutput size={14} />
                      <span>
                        {busy === "export"
                          ? t("setup.backupExporting")
                          : t("setup.backupChooseSaveAndExport")}
                      </span>
                    </button>
                  </div>
                </form>
              )}

              {backupModalMode === "import" && importStep === "file" && (
                <div className="providers-modal-body">
                  <label
                    className={`providers-dropzone ${importDragOver ? "is-dragover" : ""}`}
                    onDragOver={(e) => {
                      e.preventDefault();
                      setImportDragOver(true);
                    }}
                    onDragLeave={() => setImportDragOver(false)}
                    onDrop={(e) => {
                      e.preventDefault();
                      setImportDragOver(false);
                      const file = e.dataTransfer.files?.[0];
                      handleSelectImportFile(file);
                    }}
                  >
                    <FileArchive size={24} />
                    <span className="providers-dropzone-title">{t("setup.backupDropTitle")}</span>
                    <span className="providers-dropzone-sub">{t("setup.backupDropSub")}</span>
                    <input
                      type="file"
                      accept=".codexprofiles"
                      style={{ display: "none" }}
                      onChange={(e) => {
                        const file = e.target.files?.[0];
                        e.target.value = "";
                        handleSelectImportFile(file);
                      }}
                    />
                  </label>

                  <div className="providers-modal-actions">
                    <button type="button" className="btn" onClick={closeBackupModal}>
                      {t("setup.backupCancel")}
                    </button>
                  </div>
                </div>
              )}

              {backupModalMode === "import" && importStep === "unlock" && importFile && (
                <form
                  className="providers-modal-body"
                  onSubmit={async (e) => {
                    e.preventDefault();
                    if (importPass.trim().length < 4) {
                      setBackupInlineError(t("setup.backupPassTooShort"));
                      return;
                    }
                    setBackupInlineError(null);
                    setBusy("inspect");
                    try {
                      const info = await hubApi.inspectProfilesBinary(importPass, importFile);
                      setImportPreview(info);
                      setSelectedImportKeys(
                        info.profiles.map((p) => `${p.provider}/${p.profileId}`),
                      );
                      setOverwriteImport(false);
                      setImportStep("preview");
                    } catch (err) {
                      setBackupInlineError((err as Error).message);
                    } finally {
                      setBusy(null);
                    }
                  }}
                >
                  <div className="providers-backup-summary">
                    <div className="providers-backup-summary-meta">
                      <span className="providers-backup-summary-name">{importFile.name}</span>
                      <span className="providers-backup-summary-sub">
                        {formatBytesLabel(importFile.size)}
                      </span>
                    </div>
                    <label className="providers-backup-link" style={{ cursor: "pointer" }}>
                      {t("setup.backupChangeFile")}
                      <input
                        type="file"
                        accept=".codexprofiles"
                        style={{ display: "none" }}
                        onChange={(e) => {
                          const file = e.target.files?.[0];
                          e.target.value = "";
                          handleSelectImportFile(file);
                        }}
                      />
                    </label>
                  </div>

                  <div className="providers-pass-field">
                    <input
                      autoFocus
                      className="input"
                      type={showImportPass ? "text" : "password"}
                      placeholder={t("setup.backupPassUnlockPlaceholder")}
                      value={importPass}
                      onChange={(e) => {
                        setImportPass(e.target.value);
                        if (backupInlineError) setBackupInlineError(null);
                      }}
                    />
                    <button
                      type="button"
                      className="providers-pass-toggle"
                      aria-label={
                        showImportPass ? t("setup.backupHidePass") : t("setup.backupShowPass")
                      }
                      onClick={() => setShowImportPass((prev) => !prev)}
                    >
                      {showImportPass ? <EyeOff size={14} /> : <Eye size={14} />}
                    </button>
                  </div>

                  {backupInlineError && (
                    <div className="providers-backup-error">{backupInlineError}</div>
                  )}

                  <div className="providers-modal-actions">
                    <button
                      type="button"
                      className="btn"
                      disabled={busy === "inspect"}
                      onClick={() => {
                        setBackupInlineError(null);
                        setImportStep("file");
                      }}
                    >
                      {t("setup.backupBack")}
                    </button>
                    <button
                      type="submit"
                      className="btn primary"
                      disabled={busy === "inspect" || importPass.trim().length < 4}
                    >
                      <span>
                        {busy === "inspect"
                          ? t("setup.backupUnlocking")
                          : t("setup.backupUnlockPreview")}
                      </span>
                    </button>
                  </div>
                </form>
              )}

              {backupModalMode === "import" && importStep === "preview" && importPreview && (
                <div className="providers-modal-body">
                  <div className="providers-backup-summary">
                    <div className="providers-backup-summary-meta">
                      <span className="providers-backup-summary-name">
                        {importPreview.profiles.length} profile · {previewNewCount}{" "}
                        {t("setup.backupBadgeNew").toLowerCase()} · {previewExistsCount}{" "}
                        {t("setup.backupBadgeExists").toLowerCase()}
                      </span>
                      <span className="providers-backup-summary-sub">
                        {importPreview.totalFiles} tệp · {importPreview.totalWebviewCookies} cookie
                        WebView
                      </span>
                    </div>
                  </div>

                  <div className="providers-backup-picker">
                    <div className="providers-backup-picker-head">
                      <span className="providers-backup-picker-title">
                        {t("setup.backupImportSelectTitle")} ({selectedImportKeys.length}/
                        {importPreview.profiles.length})
                      </span>
                      {importPreview.profiles.length > 0 && (
                        <div className="providers-backup-picker-actions">
                          <button
                            type="button"
                            className="providers-backup-link"
                            onClick={() =>
                              setSelectedImportKeys(
                                importPreview.profiles.map((p) => `${p.provider}/${p.profileId}`),
                              )
                            }
                          >
                            {t("setup.backupSelectAll")}
                          </button>
                          <button
                            type="button"
                            className="providers-backup-link"
                            onClick={() => setSelectedImportKeys([])}
                          >
                            {t("setup.backupClearAll")}
                          </button>
                        </div>
                      )}
                    </div>
                    <div className="providers-backup-picker-list">
                      {importPreviewGroups.map(({ provider, items }) => {
                        const groupKeys = items.map((p) => `${p.provider}/${p.profileId}`);
                        const selectedInGroup = groupKeys.filter((k) =>
                          selectedImportKeys.includes(k),
                        ).length;
                        return (
                          <div key={provider.id} className="providers-backup-group">
                            <button
                              type="button"
                              className="providers-backup-group-title"
                              onClick={() => toggleImportProviderGroup(groupKeys)}
                            >
                              <span>{provider.shortName}</span>
                              <span className="providers-backup-group-count">
                                {selectedInGroup}/{items.length}
                              </span>
                            </button>
                            <div className="providers-backup-chips">
                              {items.map((p) => {
                                const key = `${p.provider}/${p.profileId}`;
                                const checked = selectedImportKeys.includes(key);
                                return (
                                  <button
                                    key={key}
                                    type="button"
                                    aria-pressed={checked}
                                    className={`providers-select-chip ${checked ? "is-selected" : ""}`}
                                    onClick={() => toggleImportProfileKey(key)}
                                  >
                                    <span className="providers-select-check" aria-hidden="true">
                                      {checked && <Check size={9} strokeWidth={3} />}
                                    </span>
                                    <span>{p.profileId}</span>
                                    <span
                                      className={`providers-backup-chip-tag ${p.exists ? "is-exists" : "is-new"}`}
                                    >
                                      {p.exists
                                        ? t("setup.backupBadgeExists")
                                        : t("setup.backupBadgeNew")}
                                    </span>
                                  </button>
                                );
                              })}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  </div>

                  {selectedImportConflictCount > 0 && (
                    <div className="providers-modal-switch-row">
                      <span>
                        {t("setup.backupOverwrite")} ({selectedImportConflictCount})
                      </span>
                      <button
                        type="button"
                        role="switch"
                        aria-checked={overwriteImport}
                        aria-label={t("setup.backupOverwrite")}
                        className={`ui-switch ${overwriteImport ? "checked" : ""}`}
                        onClick={() => setOverwriteImport((prev) => !prev)}
                      >
                        <span className="ui-switch-thumb" />
                      </button>
                    </div>
                  )}

                  {backupInlineError && (
                    <div className="providers-backup-error">{backupInlineError}</div>
                  )}

                  <div className="providers-modal-actions">
                    <button
                      type="button"
                      className="btn"
                      disabled={busy === "import"}
                      onClick={() => {
                        setBackupInlineError(null);
                        setImportStep("unlock");
                      }}
                    >
                      {t("setup.backupBack")}
                    </button>
                    <button
                      type="button"
                      className="btn primary"
                      disabled={
                        busy === "import" || !importFile || selectedImportKeys.length === 0
                      }
                      onClick={async () => {
                        if (!importFile) return;
                        setBackupInlineError(null);
                        setBusy("import");
                        try {
                          const res = await hubApi.importProfilesBinary(
                            importPass,
                            importFile,
                            overwriteImport,
                            selectedImportKeys,
                          );
                          notify(
                            (res.webviewCookiesImported ?? 0) > 0
                              ? `Đã nhập ${res.importedProfiles.length} profile (${res.skippedProfiles.length} bỏ qua, ${res.webviewCookiesImported} cookie WebView).`
                              : `Đã nhập ${res.importedProfiles.length} profile (${res.skippedProfiles.length} bỏ qua).`,
                          );
                          await load();
                          closeBackupModal();
                        } catch (err) {
                          setBackupInlineError((err as Error).message);
                        } finally {
                          setBusy(null);
                        }
                      }}
                    >
                      <FileInput size={14} />
                      <span>
                        {busy === "import"
                          ? t("setup.backupImporting")
                          : `${t("setup.backupImportConfirm")} (${selectedImportKeys.length})`}
                      </span>
                    </button>
                  </div>
                </div>
              )}
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}
