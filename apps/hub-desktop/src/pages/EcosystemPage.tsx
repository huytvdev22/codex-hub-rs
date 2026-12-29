import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { PaginationBar } from "../components/PaginationBar";
import {
  ChevronDown,
  ChevronRight,
  Copy,
  Download,
  ExternalLink,
  FileCode2,
  FolderOpen,
  KeyRound,
  LogOut,
  MoreHorizontal,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Save,
  Search,
  Server,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import {
  ExternalMcpSource,
  hubApi,
  McpEnvCheck,
  McpInspectResult,
  McpOAuthStatus,
  McpServer,
  McpToolSummary,
  PersonalizationConfig,
  SkillsSnapshot,
  SystemMcpServer,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

type Tab = "mcp" | "personalization" | "skills";
type SkillSourceFilter = "all" | "builtin" | "workspace" | "hub" | "codex" | "custom";

interface McpPresetDef {
  id: string;
  serverName: string;
  label: string;
  descVi: string;
  descEn: string;
  requires: "npx" | "uvx";
  packageLabel: string;
  commandUnix: string;
  commandWin: string;
  args: string[];
}

const MCP_PRESETS: McpPresetDef[] = [
  {
    id: "context7",
    serverName: "context7",
    label: "Context7 Docs",
    descVi: "Tra cứu tài liệu thư viện/framework mới nhất theo phiên bản.",
    descEn: "Fetch up-to-date library and framework documentation.",
    requires: "npx",
    packageLabel: "@upstash/context7-mcp",
    commandUnix: "npx",
    commandWin: "npx.cmd",
    args: ["-y", "@upstash/context7-mcp"],
  },
  {
    id: "playwright",
    serverName: "playwright",
    label: "Playwright Browser",
    descVi: "Tự động hóa trình duyệt kiểm thử web, chụp ảnh màn hình và kiểm tra UI.",
    descEn: "Automate browser testing, screenshots, and UI inspection.",
    requires: "npx",
    packageLabel: "@playwright/mcp@latest",
    commandUnix: "npx",
    commandWin: "npx.cmd",
    args: ["-y", "@playwright/mcp@latest"],
  },
  {
    id: "filesystem",
    serverName: "filesystem",
    label: "Filesystem",
    descVi: "Đọc/ghi tệp trong thư mục dự án thông qua MCP chuẩn.",
    descEn: "Read and write files in allowed directories via standard MCP.",
    requires: "npx",
    packageLabel: "@modelcontextprotocol/server-filesystem",
    commandUnix: "npx",
    commandWin: "npx.cmd",
    args: ["-y", "@modelcontextprotocol/server-filesystem", "."],
  },
  {
    id: "fetch",
    serverName: "fetch",
    label: "Fetch Official",
    descVi: "MCP Fetch chuẩn từ Anthropic (nếu không muốn cài uvx, dùng Hub Web ở trên).",
    descEn: "Official Anthropic Fetch MCP (use Hub Web above if uvx is not installed).",
    requires: "uvx",
    packageLabel: "mcp-server-fetch",
    commandUnix: "uvx",
    commandWin: "uvx",
    args: ["mcp-server-fetch"],
  },
];

interface KvRow {
  id: number;
  key: string;
  value: string;
}

interface McpFormState {
  mode: "add" | "edit";
  name: string;
  enabled: boolean;
  transport: "stdio" | "http";
  command: string;
  argsText: string;
  cwd: string;
  url: string;
  bearerTokenEnvVar: string;
  policy: "ask" | "allow" | "deny";
  timeoutSec: string;
  envRows: KvRow[];
  headerRows: KvRow[];
}

let kvSeq = 1;
const toKvRows = (map: Record<string, string> | undefined): KvRow[] =>
  Object.entries(map ?? {}).map(([key, value]) => ({ id: kvSeq++, key, value }));
const rowsToRecord = (rows: KvRow[]): Record<string, string> => {
  const out: Record<string, string> = {};
  for (const r of rows) {
    const k = r.key.trim();
    if (k) out[k] = r.value;
  }
  return out;
};

const emptyMcpForm = (): McpFormState => ({
  mode: "add",
  name: "",
  enabled: true,
  transport: "stdio",
  command: "",
  argsText: "",
  cwd: "",
  url: "",
  bearerTokenEnvVar: "",
  policy: "ask",
  timeoutSec: "10",
  envRows: [],
  headerRows: [],
});

const editMcpForm = (s: McpServer): McpFormState => ({
  mode: "edit",
  name: s.name,
  enabled: s.enabled,
  transport: s.transport,
  command: s.command ?? "",
  argsText: (s.args ?? []).join("\n"),
  cwd: s.cwd ?? "",
  url: s.url ?? "",
  bearerTokenEnvVar: s.bearerTokenEnvVar ?? "",
  policy: s.policy,
  timeoutSec: s.timeoutSec ? String(s.timeoutSec) : "",
  envRows: toKvRows(s.env),
  headerRows: toKvRows(s.headers),
});

function parentDirOf(filePath: string): string {
  const idx = Math.max(filePath.lastIndexOf("/"), filePath.lastIndexOf("\\"));
  return idx > 0 ? filePath.slice(0, idx) : filePath;
}

function EcoToggle({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className={`ui-switch ${checked ? "checked" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span className="ui-switch-thumb" />
    </button>
  );
}

function McpOverflowMenu({
  server,
  oauth,
  testing,
  oauthStarting,
  anchorRect,
  onClose,
  onTest,
  onEdit,
  onOAuthLogin,
  onOAuthLogout,
  onDelete,
}: {
  server: McpServer;
  oauth: McpOAuthStatus | null;
  testing: boolean;
  oauthStarting: boolean;
  anchorRect: DOMRect;
  onClose: () => void;
  onTest: () => void;
  onEdit: () => void;
  onOAuthLogin: () => void;
  onOAuthLogout: () => void;
  onDelete: () => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({
    left: anchorRect.right - 210,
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
        disabled={testing}
        onClick={() => {
          onTest();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Play size={14} />
          <span>{testing ? t("ecosystem.testing") : t("ecosystem.test")}</span>
        </span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onClick={() => {
          onEdit();
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Pencil size={14} />
          <span>{t("ecosystem.edit")}</span>
        </span>
      </button>

      {server.transport === "http" &&
        (oauth?.state === "connected" ? (
          <button
            type="button"
            role="menuitem"
            className="thread-ctx-item"
            onClick={() => {
              onOAuthLogout();
              onClose();
            }}
          >
            <span className="thread-ctx-item-left">
              <LogOut size={14} />
              <span>{t("ecosystem.oauthLogout")}</span>
            </span>
          </button>
        ) : (
          <button
            type="button"
            role="menuitem"
            className="thread-ctx-item"
            disabled={oauthStarting}
            onClick={() => {
              onOAuthLogin();
              onClose();
            }}
          >
            <span className="thread-ctx-item-left">
              <KeyRound size={14} />
              <span>{oauthStarting ? t("ecosystem.oauthStarting") : t("ecosystem.oauthLogin")}</span>
            </span>
          </button>
        ))}

      <div className="thread-ctx-sep" role="separator" />

      <button
        type="button"
        role="menuitem"
        className={`thread-ctx-item is-danger ${confirmDelete ? "is-confirm" : ""}`}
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
                ? `Xác nhận xóa "${server.name}"`
                : `Confirm delete "${server.name}"`
              : isVi
                ? "Xóa server"
                : "Delete server"}
          </span>
        </span>
      </button>
    </div>,
    document.body,
  );
}

export function EcosystemPage({
  notify,
  embeddedSection,
}: {
  notify: (msg: string) => void;
  embeddedSection?: Tab;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [tab, setTab] = useState<Tab>(embeddedSection ?? "mcp");
  const embedded = Boolean(embeddedSection);

  useEffect(() => {
    if (embeddedSection) setTab(embeddedSection);
  }, [embeddedSection]);
  const [mcpPage, setMcpPage] = useState(1);
  const [mcpPageSize, setMcpPageSize] = useState(12);
  const [skillPage, setSkillPage] = useState(1);
  const [skillPageSize, setSkillPageSize] = useState(20);
  const [mcpSubTab, setMcpSubTab] = useState<"servers" | "import">("servers");
  const [mcpSearch, setMcpSearch] = useState("");
  const [mcpMenu, setMcpMenu] = useState<{ name: string; rect: DOMRect } | null>(null);
  const [skillsSubTab, setSkillsSubTab] = useState<"library" | "dirs" | "preview">("library");

  // MCP state
  const [servers, setServers] = useState<McpServer[]>([]);
  const [systemMcps, setSystemMcps] = useState<SystemMcpServer[]>([]);
  const [mcpEnv, setMcpEnv] = useState<McpEnvCheck | null>(null);
  const [installingPresetId, setInstallingPresetId] = useState<string | null>(null);
  const [externalSources, setExternalSources] = useState<ExternalMcpSource[]>([]);
  const [inspectMap, setInspectMap] = useState<Record<string, McpInspectResult>>({});
  const [testingName, setTestingName] = useState<string | null>(null);
  const [expandedToolsName, setExpandedToolsName] = useState<string | null>(null);
  const [toolSearch, setToolSearch] = useState("");
  const [oauthStartingName, setOauthStartingName] = useState<string | null>(null);
  const [oauthPanelName, setOauthPanelName] = useState<string | null>(null);
  const [oauthLiveStatus, setOauthLiveStatus] = useState<Record<string, McpOAuthStatus>>({});
  const [oauthManualInput, setOauthManualInput] = useState("");
  const [oauthClientId, setOauthClientId] = useState("");
  const [oauthClientSecret, setOauthClientSecret] = useState("");
  const [oauthScopes, setOauthScopes] = useState("");
  const [oauthShowAdvanced, setOauthShowAdvanced] = useState(false);
  const [oauthBusy, setOauthBusy] = useState(false);
  const [mcpForm, setMcpForm] = useState<McpFormState | null>(null);
  const [savingMcp, setSavingMcp] = useState(false);
  const [importJson, setImportJson] = useState("");

  // Personalization state
  const [pers, setPers] = useState<PersonalizationConfig>({
    userName: "",
    preferredLanguage: "vi",
    tone: "concise",
    customInstructions: "",
    memoryHint: "",
    memoryEnabled: true,
  });

  // Skills state
  const [skills, setSkills] = useState<SkillsSnapshot | null>(null);
  const [extraDirInput, setExtraDirInput] = useState("");
  const [skillQuery, setSkillQuery] = useState("");
  const [skillFilter, setSkillFilter] = useState<SkillSourceFilter>("all");

  const load = async () => {
    try {
      const [mRes, sysRes, envRes, extRes, pRes, sRes] = await Promise.all([
        hubApi.listMcp().catch(() => ({ data: [] })),
        hubApi.listSystemMcp().catch(() => ({ data: [] })),
        hubApi.checkMcpEnv().catch(() => null),
        hubApi.listExternalMcpSources().catch(() => ({ data: [] })),
        hubApi.getPersonalization().catch(() => null),
        hubApi.listSkills().catch(() => null),
      ]);
      setServers(mRes.data);
      setSystemMcps(sysRes.data);
      if (envRes) setMcpEnv(envRes);
      setExternalSources(extRes.data);
      if (pRes) setPers(pRes);
      if (sRes) setSkills(sRes);
    } catch (e) {
      notify(t("ecosystem.loadErr").replace("{e}", (e as Error).message));
    }
  };

  useEffect(() => {
    void load();
  }, []);

  // Tự đồng bộ âm thầm khi cửa sổ lấy lại focus nếu không đang mở form chỉnh sửa MCP.
  const lastFocusRef = useRef(0);
  useEffect(() => {
    const onFocus = () => {
      if (mcpForm) return;
      const now = Date.now();
      if (now - lastFocusRef.current < 5000) return;
      lastFocusRef.current = now;
      void load();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  });

  useEffect(() => {
    if (!mcpForm) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setMcpForm(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [mcpForm]);

  const saveMcpForm = async () => {
    if (!mcpForm) return;
    const name = mcpForm.name.trim();
    if (!name) {
      notify(t("ecosystem.needName"));
      return;
    }
    const isHttp = mcpForm.transport === "http";
    if (isHttp && !mcpForm.url.trim()) {
      notify(t("ecosystem.needUrl"));
      return;
    }
    if (!isHttp && !mcpForm.command.trim()) {
      notify(t("ecosystem.needCommand"));
      return;
    }
    setSavingMcp(true);
    try {
      const timeoutNum = Number(mcpForm.timeoutSec.trim());
      await hubApi.upsertMcp({
        name,
        enabled: mcpForm.enabled,
        transport: mcpForm.transport,
        command: isHttp ? null : mcpForm.command.trim(),
        args: isHttp
          ? []
          : mcpForm.argsText
              .split(/\r?\n/)
              .map((line) => line.trim())
              .filter(Boolean),
        cwd: isHttp ? null : mcpForm.cwd.trim() || null,
        url: isHttp ? mcpForm.url.trim() : null,
        bearerTokenEnvVar: isHttp ? mcpForm.bearerTokenEnvVar.trim() || null : null,
        env: isHttp ? {} : rowsToRecord(mcpForm.envRows),
        headers: isHttp ? rowsToRecord(mcpForm.headerRows) : {},
        policy: mcpForm.policy,
        timeoutSec: Number.isFinite(timeoutNum) && timeoutNum > 0 ? Math.round(timeoutNum) : null,
        managedByHub: true,
      });
      notify(t("ecosystem.mcpSaved").replace("{name}", name));
      setMcpForm(null);
      await load();
    } catch (e) {
      notify(t("ecosystem.mcpSaveErr").replace("{e}", (e as Error).message));
    } finally {
      setSavingMcp(false);
    }
  };

  const startOAuth = async (name: string, useCustomClient = false) => {
    setOauthStartingName(name);
    setOauthPanelName(name);
    try {
      const scopesArr = oauthScopes
        .split(/[\s,]+/)
        .map((x) => x.trim())
        .filter(Boolean);
      const res = await hubApi.startMcpOAuth(name, {
        openBrowser: true,
        ...(useCustomClient && oauthClientId.trim()
          ? {
              clientId: oauthClientId.trim(),
              clientSecret: oauthClientSecret.trim() || null,
            }
          : {}),
        ...(useCustomClient && scopesArr.length > 0 ? { scopes: scopesArr } : {}),
      });
      setOauthLiveStatus((prev) => ({ ...prev, [name]: res.status }));
      setOauthShowAdvanced(false);
      notify(t("ecosystem.oauthStartedMsg").replace("{name}", name));
      await load();
    } catch (e) {
      const msg = (e as Error).message;
      setOauthLiveStatus((prev) => ({
        ...prev,
        [name]: {
          ...(prev[name] ?? { state: "not_logged_in", hasRefreshToken: false }),
          lastError: msg,
        },
      }));
      if (msg.toLowerCase().includes("client id") || msg.toLowerCase().includes("dcr")) {
        setOauthShowAdvanced(true);
      }
      notify(
        t("ecosystem.oauthErrMsg")
          .replace("{name}", name)
          .replace("{e}", msg),
      );
    } finally {
      setOauthStartingName(null);
    }
  };

  const completeOAuthManually = async (name: string) => {
    const raw = oauthManualInput.trim();
    if (!raw) return;
    setOauthBusy(true);
    try {
      const isUrlOrQuery = raw.includes("code=") || raw.includes("://") || raw.startsWith("?");
      const st = await hubApi.completeMcpOAuth(
        name,
        isUrlOrQuery ? { callbackUrl: raw } : { code: raw },
      );
      setOauthLiveStatus((prev) => ({ ...prev, [name]: st }));
      setOauthManualInput("");
      if (st.state === "connected") {
        setOauthPanelName(null);
        notify(t("ecosystem.oauthConnectedMsg").replace("{name}", name));
        await load();
        const inspect = await hubApi.testMcp(name).catch(() => null);
        if (inspect) {
          setInspectMap((prev) => ({ ...prev, [name]: inspect }));
          if (inspect.ok && (inspect.toolDetails?.length ?? inspect.tools.length) > 0) {
            setExpandedToolsName(name);
          }
          await load();
        }
      }
    } catch (e) {
      notify(
        t("ecosystem.oauthErrMsg")
          .replace("{name}", name)
          .replace("{e}", (e as Error).message),
      );
    } finally {
      setOauthBusy(false);
    }
  };

  const resolveOAuthStatus = (s: McpServer): McpOAuthStatus | null => {
    if (s.transport !== "http") return null;
    return oauthLiveStatus[s.name] ?? s.oauthStatus ?? null;
  };

  const pendingOAuthServerName = useMemo(() => {
    for (const s of servers) {
      if (s.transport !== "http") continue;
      const st = oauthLiveStatus[s.name] ?? s.oauthStatus;
      if (st?.state === "pending") return s.name;
    }
    return null;
  }, [servers, oauthLiveStatus]);

  useEffect(() => {
    if (!pendingOAuthServerName) return;
    const name = pendingOAuthServerName;
    const timer = window.setInterval(async () => {
      try {
        const st = await hubApi.getMcpOAuthStatus(name);
        setOauthLiveStatus((prev) => ({ ...prev, [name]: st }));
        if (st.state === "connected") {
          window.clearInterval(timer);
          setOauthPanelName((cur) => (cur === name ? null : cur));
          notify(t("ecosystem.oauthConnectedMsg").replace("{name}", name));
          await load();
          const inspect = await hubApi.testMcp(name).catch(() => null);
          if (inspect) {
            setInspectMap((prev) => ({ ...prev, [name]: inspect }));
            if (inspect.ok && (inspect.toolDetails?.length ?? inspect.tools.length) > 0) {
              setExpandedToolsName(name);
            }
            await load();
          }
        } else if (st.state !== "pending") {
          window.clearInterval(timer);
          await load();
        }
      } catch {
        // Bỏ qua lỗi poll tạm thời.
      }
    }, 2000);
    return () => window.clearInterval(timer);
  }, [pendingOAuthServerName]);

  const resolveToolDetails = (s: McpServer): McpToolSummary[] => {
    const live = inspectMap[s.name];
    if (live?.toolDetails && live.toolDetails.length > 0) return live.toolDetails;
    if (live?.tools && live.tools.length > 0) {
      return live.tools.map((name) => ({ name, description: "" }));
    }
    return s.lastInspect?.tools ?? [];
  };

  const resolveInspectBadge = (s: McpServer) => {
    const live = inspectMap[s.name];
    if (live) {
      return {
        ok: live.ok,
        latencyMs: live.latencyMs,
        count: live.toolDetails?.length ?? live.tools.length,
        error: live.error,
      };
    }
    if (s.lastInspect) {
      return {
        ok: s.lastInspect.ok,
        latencyMs: s.lastInspect.latencyMs,
        count: s.lastInspect.tools.length,
        error: s.lastInspect.error,
      };
    }
    return null;
  };

  const updateKvRow = (
    field: "envRows" | "headerRows",
    rowId: number,
    patch: Partial<Pick<KvRow, "key" | "value">>,
  ) => {
    setMcpForm((prev) =>
      prev
        ? {
            ...prev,
            [field]: prev[field].map((r) => (r.id === rowId ? { ...r, ...patch } : r)),
          }
        : null,
    );
  };

  const visibleSkills = useMemo(() => {
    const list = skills?.skills ?? [];
    const q = skillQuery.trim().toLowerCase();
    return list.filter((sk) => {
      if (skillFilter !== "all" && sk.source !== skillFilter) return false;
      if (!q) return true;
      return (
        sk.name.toLowerCase().includes(q) ||
        sk.description.toLowerCase().includes(q) ||
        sk.path.toLowerCase().includes(q)
      );
    });
  }, [skills, skillQuery, skillFilter]);

  const filteredServers = useMemo(() => {
    const q = mcpSearch.trim().toLowerCase();
    if (!q) return servers;
    return servers.filter((s) => {
      const cmd = s.transport === "http" ? (s.url ?? "") : `${s.command ?? ""} ${s.args.join(" ")}`;
      return (
        s.name.toLowerCase().includes(q) ||
        cmd.toLowerCase().includes(q) ||
        (s.cwd ?? "").toLowerCase().includes(q)
      );
    });
  }, [servers, mcpSearch]);

  const externalNewCount = useMemo(() => {
    let count = 0;
    for (const src of externalSources) {
      for (const sv of src.servers) {
        if (!sv.alreadyInstalled) count += 1;
      }
    }
    return count;
  }, [externalSources]);

  const skillCounts = useMemo(() => {
    const counts: Record<SkillSourceFilter, number> = {
      all: 0,
      builtin: 0,
      workspace: 0,
      hub: 0,
      codex: 0,
      custom: 0,
    };
    for (const sk of skills?.skills ?? []) {
      counts.all += 1;
      if (
        sk.source === "builtin" ||
        sk.source === "workspace" ||
        sk.source === "hub" ||
        sk.source === "codex" ||
        sk.source === "custom"
      ) {
        counts[sk.source] += 1;
      }
    }
    return counts;
  }, [skills]);

  const pagedServers = useMemo(() => {
    const start = (mcpPage - 1) * mcpPageSize;
    return filteredServers.slice(start, start + mcpPageSize);
  }, [filteredServers, mcpPage, mcpPageSize]);

  const pagedSkills = useMemo(() => {
    const start = (skillPage - 1) * skillPageSize;
    return visibleSkills.slice(start, start + skillPageSize);
  }, [visibleSkills, skillPage, skillPageSize]);

  const activeSkillsCount = (skills?.skills ?? []).filter((s) => s.enabled).length;
  const activeMenuServer = useMemo(
    () => (mcpMenu ? servers.find((x) => x.name === mcpMenu.name) ?? null : null),
    [mcpMenu, servers],
  );

  const runTestMcp = async (name: string) => {
    setTestingName(name);
    try {
      const res = await hubApi.testMcp(name);
      setInspectMap((prev) => ({ ...prev, [name]: res }));
      if (res.ok && (res.toolDetails?.length ?? res.tools.length) > 0) {
        setExpandedToolsName(name);
      }
      notify(
        res.ok
          ? t("ecosystem.mcpTestOk").replace("{name}", name).replace("{n}", String(res.tools.length))
          : t("ecosystem.mcpTestErr").replace("{name}", name).replace("{e}", res.error ?? ""),
      );
      await load();
    } finally {
      setTestingName(null);
    }
  };

  const runLogoutOAuth = async (name: string) => {
    try {
      await hubApi.logoutMcpOAuth(name);
      setOauthLiveStatus((prev) => {
        const next = { ...prev };
        delete next[name];
        return next;
      });
      notify(t("ecosystem.oauthLogoutMsg").replace("{name}", name));
      await load();
    } catch (e) {
      notify(
        t("ecosystem.oauthErrMsg")
          .replace("{name}", name)
          .replace("{e}", (e as Error).message),
      );
    }
  };

  return (
    <div className={embedded ? "settings-embedded-body" : "page-container"}>
      {embedded ? null : (
        <div className="between" style={{ flexWrap: "wrap", gap: 10 }}>
          <div>
            <h1 className="page-title">{t("ecosystem.title")}</h1>
            <p className="page-desc">{t("ecosystem.desc")}</p>
          </div>
          <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
            <div className="tabs">
              {(["mcp", "personalization", "skills"] as Tab[]).map((k) => (
                <button
                  key={k}
                  className={`tab-btn ${tab === k ? "active" : ""}`}
                  onClick={() => setTab(k)}
                >
                  {k === "mcp"
                    ? t("ecosystem.tabMcp")
                    : k === "personalization"
                      ? t("ecosystem.tabPersonalization")
                      : t("ecosystem.tabSkills")}
                </button>
              ))}
            </div>
          </div>
        </div>
      )}

      {tab === "mcp" && (
        <div className="asst-settings-stack">
          <div
            className="asst-settings-tabs"
            role="tablist"
            aria-label={isVi ? "Mục quản lý MCP" : "MCP sections"}
          >
            <button
              type="button"
              role="tab"
              aria-selected={mcpSubTab === "servers"}
              className={`asst-settings-tab ${mcpSubTab === "servers" ? "active" : ""}`}
              onClick={() => setMcpSubTab("servers")}
            >
              <Server size={14} />
              <span>{isVi ? "Máy chủ" : "Servers"}</span>
              <span className="asst-settings-count">{servers.length}</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={mcpSubTab === "import"}
              className={`asst-settings-tab ${mcpSubTab === "import" ? "active" : ""}`}
              onClick={() => setMcpSubTab("import")}
            >
              <Download size={14} />
              <span>{isVi ? "Nhập & Nguồn ngoài" : "Import & External"}</span>
              {externalNewCount > 0 && (
                <span className="asst-settings-count">{externalNewCount}</span>
              )}
            </button>
          </div>

          {mcpSubTab === "servers" && (
            <div className="asst-settings-panel">
              <div className="eco-toolbar">
                <div className="eco-search-wrap">
                  <Search size={14} className="eco-search-icon" />
                  <input
                    className="input eco-search-input"
                    placeholder={isVi ? "Tìm server, command hoặc URL..." : "Search server, command or URL..."}
                    value={mcpSearch}
                    onChange={(e) => {
                      setMcpSearch(e.target.value);
                      setMcpPage(1);
                    }}
                  />
                  {mcpSearch && (
                    <button
                      type="button"
                      className="settings-search-clear"
                      aria-label={isVi ? "Xóa tìm kiếm" : "Clear search"}
                      onClick={() => {
                        setMcpSearch("");
                        setMcpPage(1);
                      }}
                    >
                      <X size={12} />
                    </button>
                  )}
                </div>
                <div className="eco-toolbar-actions">
                  <button
                    type="button"
                    className="btn"
                    onClick={async () => {
                      try {
                        const res = await hubApi.openMcpConfig();
                        notify(res.message);
                      } catch (e) {
                        notify(t("ecosystem.openConfigErr").replace("{e}", (e as Error).message));
                      }
                    }}
                  >
                    <FileCode2 size={14} /> {t("ecosystem.openConfig")}
                  </button>
                  <button
                    type="button"
                    className="btn primary"
                    onClick={() => setMcpForm(emptyMcpForm())}
                  >
                    <Plus size={14} /> {t("ecosystem.addMcp")}
                  </button>
                </div>
              </div>

              {!mcpSearch.trim() && systemMcps.length > 0 && (
                <div className="settings-section">
                  <div className="settings-section-head">
                    <div className="asst-section-title-group">
                      <span className="settings-section-label">
                        {isVi
                          ? "System MCP (Built-in · Rust in-process)"
                          : "System MCP (Built-in · Rust in-process)"}
                      </span>
                      <span className="badge eco-badge-system">0 dependency</span>
                    </div>
                    <span className="eco-head-note">
                      {isVi
                        ? "Tích hợp sẵn trên Windows / macOS / Linux — dùng ngay sau khi cài."
                        : "Built into Windows / macOS / Linux — ready out of the box."}
                    </span>
                  </div>
                  <div className="eco-flat-list">
                    {systemMcps.map((sys) => (
                      <div
                        key={sys.id}
                        className={`eco-mcp-item ${!sys.enabled ? "is-dim" : ""}`}
                      >
                        <div className="eco-mcp-row">
                          <div className="eco-mcp-info">
                            <div className="eco-mcp-title-line">
                              <span className="eco-mcp-name">{sys.name}</span>
                              <span className="badge eco-badge-system">System</span>
                              <span className={`badge ${sys.enabled ? "ready" : "neutral"}`}>
                                {sys.enabled
                                  ? isVi
                                    ? "Đang bật"
                                    : "Enabled"
                                  : isVi
                                    ? "Đã tắt"
                                    : "Disabled"}
                              </span>
                            </div>
                            <div className="eco-skill-desc">{sys.description}</div>
                            <div className="eco-sys-chips">
                              {sys.tools.map((tl) => (
                                <span
                                  key={tl.name}
                                  className="eco-sys-chip mono"
                                  title={tl.description}
                                >
                                  {tl.name}
                                </span>
                              ))}
                            </div>
                          </div>
                          <div className="eco-mcp-controls">
                            <EcoToggle
                              checked={sys.enabled}
                              label={sys.name}
                              onChange={async (next) => {
                                try {
                                  const res = await hubApi.updateSystemMcp(sys.id, next);
                                  setSystemMcps(res.data);
                                  notify(
                                    `${sys.name}: ${
                                      next
                                        ? isVi
                                          ? "đã bật"
                                          : "enabled"
                                        : isVi
                                          ? "đã tắt"
                                          : "disabled"
                                    }`,
                                  );
                                } catch (e) {
                                  notify((e as Error).message);
                                }
                              }}
                            />
                          </div>
                        </div>
                      </div>
                    ))}
                  </div>
                </div>
              )}

              {!mcpSearch.trim() && (
                <div className="settings-section">
                  <div className="settings-section-head">
                    <div className="asst-section-title-group">
                      <span className="settings-section-label">
                        {isVi
                          ? "Thư viện Preset MCP (Cài 1 chạm)"
                          : "MCP Preset Catalog (1-click)"}
                      </span>
                    </div>
                    {mcpEnv && (
                      <span className="badge neutral">
                        {mcpEnv.platform === "macos"
                          ? "macOS"
                          : mcpEnv.platform === "windows"
                            ? "Windows"
                            : mcpEnv.platform}
                      </span>
                    )}
                  </div>
                  {mcpEnv && (
                    <div className="eco-env-bar">
                      <span>{isVi ? "Môi trường máy:" : "Environment:"}</span>
                      {(
                        [
                          ["node", mcpEnv.node],
                          ["npx", mcpEnv.npx],
                          ["uvx", mcpEnv.uvx],
                          ["git", mcpEnv.git],
                        ] as const
                      ).map(([label, st]) => (
                        <span
                          key={label}
                          className={`eco-env-pill mono ${st.available ? "is-ok" : "is-miss"}`}
                          title={st.version ?? undefined}
                        >
                          {st.available ? "✓" : "⚠"} {label}
                          {(() => {
                            if (!st.available || !st.version) return "";
                            const m = st.version.match(/v?\d+\.\d+(?:\.\d+)?/);
                            return m ? ` ${m[0]}` : "";
                          })()}
                        </span>
                      ))}
                      {!mcpEnv.npx.available && (
                        <span className="eco-env-hint">
                          {isVi
                            ? "Cài Node.js LTS để mở khóa preset npx"
                            : "Install Node.js LTS to enable npx presets"}
                        </span>
                      )}
                    </div>
                  )}
                  <div className="eco-flat-list">
                    {MCP_PRESETS.map((preset) => {
                      const alreadyInstalled = servers.some(
                        (s) => s.name.toLowerCase() === preset.serverName.toLowerCase(),
                      );
                      const runtimeReady =
                        !mcpEnv ||
                        (preset.requires === "npx"
                          ? mcpEnv.npx.available
                          : mcpEnv.uvx.available);
                      const isWin = mcpEnv?.platform === "windows";
                      const installing = installingPresetId === preset.id;
                      return (
                        <div key={preset.id} className="eco-mcp-item">
                          <div className="eco-mcp-row">
                            <div className="eco-mcp-info">
                              <div className="eco-mcp-title-line">
                                <span className="eco-mcp-name">{preset.label}</span>
                                <span
                                  className={`badge ${runtimeReady ? "neutral" : "warning"}`}
                                >
                                  {runtimeReady
                                    ? preset.requires
                                    : isVi
                                      ? `Cần ${preset.requires}`
                                      : `Needs ${preset.requires}`}
                                </span>
                              </div>
                              <div className="eco-skill-desc">
                                {isVi ? preset.descVi : preset.descEn}
                              </div>
                              <div className="eco-sys-chips">
                                <span className="eco-sys-chip mono">{preset.packageLabel}</span>
                              </div>
                            </div>
                            <div className="eco-mcp-controls">
                              {alreadyInstalled ? (
                                <span className="badge ready eco-preset-installed">
                                  {isVi ? "Đã cài ✓" : "Installed ✓"}
                                </span>
                              ) : (
                                <button
                                  type="button"
                                  className={`btn ${runtimeReady ? "primary" : ""}`}
                                  disabled={!runtimeReady || installing}
                                  title={
                                    !runtimeReady
                                      ? isVi
                                        ? `Chưa tìm thấy ${preset.requires} trên máy`
                                        : `${preset.requires} not found on this system`
                                      : undefined
                                  }
                                  onClick={async () => {
                                    setInstallingPresetId(preset.id);
                                    try {
                                      await hubApi.upsertMcp({
                                        name: preset.serverName,
                                        enabled: true,
                                        transport: "stdio",
                                        command: isWin ? preset.commandWin : preset.commandUnix,
                                        args: preset.args,
                                        cwd: null,
                                        url: null,
                                        bearerTokenEnvVar: null,
                                        env: {},
                                        headers: {},
                                        policy: "ask",
                                        timeoutSec: 15,
                                        managedByHub: true,
                                      });
                                      notify(
                                        isVi
                                          ? `Đã cài preset ${preset.label} vào ~/.codex/config.toml`
                                          : `Installed ${preset.label} into ~/.codex/config.toml`,
                                      );
                                      await load();
                                    } catch (e) {
                                      notify((e as Error).message);
                                    } finally {
                                      setInstallingPresetId(null);
                                    }
                                  }}
                                >
                                  {installing
                                    ? isVi
                                      ? "Đang cài..."
                                      : "Installing..."
                                    : !runtimeReady
                                      ? isVi
                                        ? preset.requires === "npx"
                                          ? "Thiếu Node/npx"
                                          : "Thiếu uvx"
                                        : `Missing ${preset.requires}`
                                      : isVi
                                        ? "Cài đặt"
                                        : "Install"}
                                </button>
                              )}
                            </div>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              <div className="settings-section">
                <div className="settings-section-head">
                  <span className="settings-section-label">
                    {isVi ? "Danh sách MCP Servers" : "Configured MCP Servers"}
                  </span>
                  <span className="eco-head-note">
                    {t("ecosystem.mcpDescPrefix")} <span className="mono">~/.codex/config.toml</span>{" "}
                    {t("ecosystem.mcpDescSuffix")}
                  </span>
                </div>

                <div className="eco-flat-list">
                  {pagedServers.length === 0 ? (
                    <div className="providers-empty">
                      {servers.length === 0 ? (
                        <>
                          {t("ecosystem.mcpEmptyPrefix")}{" "}
                          <span className="mono">~/.codex/config.toml</span>.
                        </>
                      ) : isVi ? (
                        "Không tìm thấy MCP server khớp từ khóa."
                      ) : (
                        "No MCP servers match your search."
                      )}
                    </div>
                  ) : (
                    pagedServers.map((s) => {
                      const badge = resolveInspectBadge(s);
                      const oauth = resolveOAuthStatus(s);
                      const isOAuthPanelOpen = oauthPanelName === s.name;
                      const details = resolveToolDetails(s);
                      const isExpanded = expandedToolsName === s.name;
                      const q = toolSearch.trim().toLowerCase();
                      const filteredTools = details.filter(
                        (tl) =>
                          !q ||
                          tl.name.toLowerCase().includes(q) ||
                          tl.description.toLowerCase().includes(q),
                      );
                      const cmdOrUrl =
                        s.transport === "http"
                          ? (s.url ?? "")
                          : `${s.command ?? ""} ${s.args.join(" ")}`.trim();
                      const oauthBadgeClass =
                        oauth?.state === "connected"
                          ? "ready"
                          : oauth?.state === "pending"
                            ? "warning"
                            : oauth?.state === "expired"
                              ? "error"
                              : "neutral";

                      return (
                        <div key={s.name} className={`eco-mcp-item ${!s.enabled ? "is-dim" : ""}`}>
                          <div className="eco-mcp-row">
                            <div className="eco-mcp-info">
                              <div className="eco-mcp-title-line">
                                <span className="eco-mcp-name mono">{s.name}</span>
                                <span className="badge neutral">{s.transport}</span>
                                {badge && (
                                  <span
                                    className={`badge ${badge.ok ? "ready" : "error"}`}
                                    title={badge.error ?? undefined}
                                  >
                                    {badge.ok
                                      ? `OK · ${badge.latencyMs}ms · ${badge.count} tools`
                                      : isVi
                                        ? "Lỗi kiểm thử"
                                        : "Inspect failed"}
                                  </span>
                                )}
                                {s.transport === "http" && s.bearerTokenEnvVar && (
                                  <span className="badge neutral mono">
                                    env: {s.bearerTokenEnvVar}
                                  </span>
                                )}
                                {s.transport === "http" && oauth && oauth.state !== "none" && (
                                  <span className={`badge ${oauthBadgeClass}`}>
                                    {oauth.state === "connected"
                                      ? t("ecosystem.oauthConnected")
                                      : oauth.state === "pending"
                                        ? t("ecosystem.oauthPending")
                                        : oauth.state === "expired"
                                          ? t("ecosystem.oauthExpired")
                                          : t("ecosystem.oauthNotLoggedIn")}
                                  </span>
                                )}
                              </div>
                              <div className="eco-mcp-sub mono" title={cmdOrUrl}>
                                {cmdOrUrl || "—"}
                                {s.cwd ? ` · cwd: ${s.cwd}` : ""}
                              </div>
                            </div>

                            <div className="eco-mcp-controls">
                              {details.length > 0 && (
                                <button
                                  type="button"
                                  className="btn eco-compact-btn"
                                  onClick={() => {
                                    setToolSearch("");
                                    setExpandedToolsName(isExpanded ? null : s.name);
                                  }}
                                >
                                  {isExpanded ? (
                                    <ChevronDown size={13} />
                                  ) : (
                                    <ChevronRight size={13} />
                                  )}
                                  <span>
                                    {t("ecosystem.toolsBtn").replace("{n}", String(details.length))}
                                  </span>
                                </button>
                              )}
                              {s.transport === "http" && oauth?.state !== "connected" && (
                                <button
                                  type="button"
                                  className="btn eco-compact-btn"
                                  disabled={oauthStartingName === s.name}
                                  onClick={() => void startOAuth(s.name, false)}
                                >
                                  <KeyRound size={12} />
                                  <span>
                                    {oauthStartingName === s.name
                                      ? t("ecosystem.oauthStarting")
                                      : t("ecosystem.oauthLogin")}
                                  </span>
                                </button>
                              )}
                              <select
                                className="select eco-policy-select"
                                aria-label={`${s.name} policy`}
                                value={s.policy}
                                onChange={async (e) => {
                                  await hubApi.setMcpPolicy(
                                    s.name,
                                    e.target.value as "ask" | "allow" | "deny",
                                  );
                                  await load();
                                }}
                              >
                                <option value="ask">ask</option>
                                <option value="allow">allow</option>
                                <option value="deny">deny</option>
                              </select>
                              <EcoToggle
                                checked={s.enabled}
                                label={s.name}
                                onChange={async (next) => {
                                  await hubApi.toggleMcp(s.name, next);
                                  await load();
                                }}
                              />
                              <button
                                type="button"
                                className="btn providers-more-btn"
                                aria-label={isVi ? `Tùy chọn ${s.name}` : `${s.name} actions`}
                                aria-haspopup="menu"
                                aria-expanded={mcpMenu?.name === s.name}
                                onClick={(e) => {
                                  const rect = e.currentTarget.getBoundingClientRect();
                                  setMcpMenu((cur) =>
                                    cur?.name === s.name ? null : { name: s.name, rect },
                                  );
                                }}
                              >
                                <MoreHorizontal size={15} />
                              </button>
                            </div>
                          </div>

                          {badge && !badge.ok && badge.error && (
                            <div className="eco-inline-error mono">
                              {t("ecosystem.mcpErrShort").replace("{e}", badge.error)}
                            </div>
                          )}

                          {s.transport === "http" && isOAuthPanelOpen && (
                            <div className="eco-row-drawer">
                              <div className="between" style={{ gap: 8 }}>
                                <strong className="eco-drawer-title">
                                  OAuth 2.0 · <span className="mono">{s.name}</span>
                                </strong>
                                <button
                                  type="button"
                                  className="btn eco-compact-btn"
                                  onClick={() => setOauthPanelName(null)}
                                >
                                  <X size={12} /> {t("ecosystem.close")}
                                </button>
                              </div>
                              {oauth?.lastError && (
                                <div className="asst-warn-strip" style={{ marginTop: 0 }}>
                                  {oauth.lastError}
                                </div>
                              )}
                              {oauth?.pendingAuthUrl && (
                                <div className="eco-drawer-stack">
                                  <div className="eco-drawer-row">
                                    <input
                                      className="input mono eco-flex-input"
                                      readOnly
                                      value={oauth.pendingAuthUrl}
                                    />
                                    <button
                                      type="button"
                                      className="btn eco-compact-btn"
                                      onClick={() => {
                                        void navigator.clipboard.writeText(
                                          oauth.pendingAuthUrl ?? "",
                                        );
                                        notify(t("ecosystem.oauthCopiedUrl"));
                                      }}
                                    >
                                      <Copy size={12} /> {t("ecosystem.oauthCopyUrl")}
                                    </button>
                                    <a
                                      className="btn eco-compact-btn"
                                      href={oauth.pendingAuthUrl}
                                      target="_blank"
                                      rel="noreferrer"
                                    >
                                      <ExternalLink size={12} /> {t("ecosystem.oauthOpenBrowser")}
                                    </a>
                                  </div>
                                  <div className="settings-row-desc">
                                    {t("ecosystem.oauthManualHint")}
                                  </div>
                                  <div className="eco-drawer-row">
                                    <input
                                      className="input mono eco-flex-input"
                                      placeholder={t("ecosystem.oauthManualPlaceholder")}
                                      value={oauthManualInput}
                                      onChange={(e) => setOauthManualInput(e.target.value)}
                                    />
                                    <button
                                      type="button"
                                      className="btn primary eco-compact-btn"
                                      disabled={oauthBusy || !oauthManualInput.trim()}
                                      onClick={() => void completeOAuthManually(s.name)}
                                    >
                                      {t("ecosystem.oauthManualSubmit")}
                                    </button>
                                  </div>
                                </div>
                              )}
                              <div>
                                <button
                                  type="button"
                                  className="btn eco-compact-btn"
                                  onClick={() => setOauthShowAdvanced((v) => !v)}
                                >
                                  {oauthShowAdvanced ? (
                                    <ChevronDown size={12} />
                                  ) : (
                                    <ChevronRight size={12} />
                                  )}
                                  <span>{t("ecosystem.oauthAdvanced")}</span>
                                </button>
                                {oauthShowAdvanced && (
                                  <div className="eco-drawer-row" style={{ marginTop: 8 }}>
                                    <input
                                      className="input mono eco-oauth-field"
                                      placeholder="Client ID"
                                      value={oauthClientId}
                                      onChange={(e) => setOauthClientId(e.target.value)}
                                    />
                                    <input
                                      className="input mono eco-oauth-field"
                                      type="password"
                                      placeholder="Client Secret (optional)"
                                      value={oauthClientSecret}
                                      onChange={(e) => setOauthClientSecret(e.target.value)}
                                    />
                                    <input
                                      className="input mono eco-flex-input"
                                      placeholder="Scopes (space separated)"
                                      value={oauthScopes}
                                      onChange={(e) => setOauthScopes(e.target.value)}
                                    />
                                    <button
                                      type="button"
                                      className="btn primary eco-compact-btn"
                                      disabled={oauthStartingName === s.name}
                                      onClick={() => void startOAuth(s.name, true)}
                                    >
                                      {t("ecosystem.oauthRetry")}
                                    </button>
                                  </div>
                                )}
                              </div>
                            </div>
                          )}

                          {isExpanded && (
                            <div className="eco-row-drawer">
                              <div className="eco-drawer-head">
                                <strong className="eco-drawer-title">
                                  {t("ecosystem.toolsListTitle")}{" "}
                                  <span className="mono">{s.name}</span> ({filteredTools.length}/
                                  {details.length})
                                </strong>
                                <div className="eco-search-wrap eco-tool-search">
                                  <Search size={13} className="eco-search-icon" />
                                  <input
                                    className="input eco-search-input eco-tool-search-input"
                                    placeholder={t("ecosystem.filterToolPlaceholder")}
                                    value={toolSearch}
                                    onChange={(e) => setToolSearch(e.target.value)}
                                  />
                                </div>
                              </div>
                              {filteredTools.length === 0 ? (
                                <div className="settings-row-desc">
                                  {t("ecosystem.noMatchingTools")}
                                </div>
                              ) : (
                                <div className="eco-tools-grid">
                                  {filteredTools.map((tl) => (
                                    <div key={tl.name} className="eco-tool-card">
                                      <div className="eco-tool-name mono">{tl.name}</div>
                                      {tl.description && (
                                        <div className="eco-tool-desc">{tl.description}</div>
                                      )}
                                    </div>
                                  ))}
                                </div>
                              )}
                            </div>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>

                {filteredServers.length > mcpPageSize && (
                  <div className="eco-pagination-wrap">
                    <PaginationBar
                      compact
                      totalItems={filteredServers.length}
                      page={mcpPage}
                      pageSize={mcpPageSize}
                      pageSizeOptions={[12, 24, 50]}
                      onPageChange={setMcpPage}
                      onPageSizeChange={(nextSize) => {
                        setMcpPageSize(nextSize);
                        setMcpPage(1);
                      }}
                      isVi={isVi}
                    />
                  </div>
                )}
              </div>
            </div>
          )}

          {mcpSubTab === "import" && (
            <div className="asst-settings-panel">
              {externalSources.length === 0 ? (
                <div className="settings-section">
                  <div className="settings-section-head">
                    <span className="settings-section-label">{t("ecosystem.externalTitle")}</span>
                  </div>
                  <div className="providers-empty">
                    {isVi
                      ? "Chưa phát hiện cấu hình MCP nào từ ứng dụng khác trên máy."
                      : "No external MCP configurations detected on this machine."}
                  </div>
                </div>
              ) : (
                externalSources.map((src) => (
                  <div key={src.sourceId} className="settings-section">
                    <div className="settings-section-head">
                      <div className="eco-ext-head-info">
                        <div className="asst-section-title-group">
                          <span className="settings-section-label">{src.label}</span>
                          <span className="badge neutral">{src.servers.length}</span>
                        </div>
                        <div className="eco-ext-path mono">{src.path}</div>
                      </div>
                      <button
                        type="button"
                        className="btn"
                        onClick={async () => {
                          try {
                            const res = await hubApi.importMcpFromSource(src.sourceId);
                            notify(
                              t("ecosystem.importSourceOk")
                                .replace("{n}", String(res.data.length))
                                .replace("{label}", src.label),
                            );
                            await load();
                          } catch (e) {
                            notify(
                              t("ecosystem.importSourceErr")
                                .replace("{label}", src.label)
                                .replace("{e}", (e as Error).message),
                            );
                          }
                        }}
                      >
                        <Download size={13} /> {t("ecosystem.importAll")}
                      </button>
                    </div>
                    <div className="eco-flat-list">
                      {src.servers.map((sv) => (
                        <div key={sv.name} className="settings-row">
                          <div className="settings-row-info">
                            <div className="eco-mcp-title-line">
                              <span className="eco-mcp-name mono">{sv.name}</span>
                              <span className="badge neutral">{sv.transport}</span>
                            </div>
                            <div className="settings-row-desc mono">{sv.summary}</div>
                          </div>
                          <div className="settings-row-control">
                            {sv.alreadyInstalled ? (
                              <span className="badge ready">{t("ecosystem.alreadyInstalled")}</span>
                            ) : (
                              <button
                                type="button"
                                className="btn eco-compact-btn"
                                onClick={async () => {
                                  try {
                                    await hubApi.importMcpFromSource(src.sourceId, [sv.name]);
                                    notify(
                                      t("ecosystem.importSourceOneOk")
                                        .replace("{name}", sv.name)
                                        .replace("{label}", src.label),
                                    );
                                    await load();
                                  } catch (e) {
                                    notify(
                                      t("ecosystem.importSourceErr")
                                        .replace("{label}", src.label)
                                        .replace("{e}", (e as Error).message),
                                    );
                                  }
                                }}
                              >
                                <Download size={12} /> {t("ecosystem.importOne")}
                              </button>
                            )}
                          </div>
                        </div>
                      ))}
                    </div>
                  </div>
                ))
              )}

              <div className="settings-section">
                <div className="settings-section-head">
                  <span className="settings-section-label">{t("ecosystem.rawImportTitle")}</span>
                  <button
                    type="button"
                    className="btn primary"
                    disabled={!importJson.trim()}
                    onClick={async () => {
                      try {
                        const res = await hubApi.importMcp(importJson);
                        setImportJson("");
                        notify(
                          t("ecosystem.importJsonOk").replace("{n}", String(res.data.length)),
                        );
                        await load();
                      } catch (e) {
                        notify(t("ecosystem.importJsonErr").replace("{e}", (e as Error).message));
                      }
                    }}
                  >
                    <Download size={13} /> {t("ecosystem.importJsonBtn")}
                  </button>
                </div>
                <p className="asst-section-note">
                  {isVi
                    ? "Dán trực tiếp JSON dạng mcpServers từ Claude Desktop, Cursor hoặc VS Code."
                    : "Paste an mcpServers JSON snippet from Claude Desktop, Cursor, or VS Code."}
                </p>
                <textarea
                  className="input mono eco-json-textarea"
                  rows={6}
                  placeholder='{"mcpServers":{"demo":{"command":"npx","args":["-y","server-demo"]}}}'
                  value={importJson}
                  onChange={(e) => setImportJson(e.target.value)}
                />
              </div>
            </div>
          )}

          {activeMenuServer && mcpMenu && (
            <McpOverflowMenu
              server={activeMenuServer}
              oauth={resolveOAuthStatus(activeMenuServer)}
              testing={testingName === activeMenuServer.name}
              oauthStarting={oauthStartingName === activeMenuServer.name}
              anchorRect={mcpMenu.rect}
              onClose={() => setMcpMenu(null)}
              onTest={() => void runTestMcp(activeMenuServer.name)}
              onEdit={() => setMcpForm(editMcpForm(activeMenuServer))}
              onOAuthLogin={() => void startOAuth(activeMenuServer.name, false)}
              onOAuthLogout={() => void runLogoutOAuth(activeMenuServer.name)}
              onDelete={async () => {
                await hubApi.deleteMcp(activeMenuServer.name);
                notify(t("ecosystem.mcpDeleted").replace("{name}", activeMenuServer.name));
                await load();
              }}
            />
          )}

          {mcpForm &&
            createPortal(
              <div className="ws-modal-backdrop" onClick={() => setMcpForm(null)}>
                <div
                  className="eco-modal-card"
                  role="dialog"
                  aria-modal="true"
                  aria-label={
                    mcpForm.mode === "edit"
                      ? t("ecosystem.editMcpTitle").replace("{name}", mcpForm.name)
                      : t("ecosystem.addMcpTitle")
                  }
                  onClick={(e) => e.stopPropagation()}
                >
                  <div className="providers-modal-head">
                    <div>
                      <h3 className="providers-modal-title">
                        {mcpForm.mode === "edit"
                          ? t("ecosystem.editMcpTitle").replace("{name}", mcpForm.name)
                          : t("ecosystem.addMcpTitle")}
                      </h3>
                      <p className="providers-detail-desc">
                        {t("ecosystem.mcpDescPrefix")}{" "}
                        <span className="mono">~/.codex/config.toml</span>{" "}
                        {t("ecosystem.mcpDescSuffix")}
                      </p>
                    </div>
                    <button
                      type="button"
                      className="btn eco-compact-btn"
                      aria-label={t("ecosystem.close")}
                      onClick={() => setMcpForm(null)}
                    >
                      <X size={14} />
                    </button>
                  </div>

                  <div className="eco-modal-body">
                    <div className="eco-form-grid-top">
                      <label className="eco-field eco-field-span2">
                        <span className="eco-field-label">{t("ecosystem.serverName")}</span>
                        <input
                          className="input mono"
                          disabled={mcpForm.mode === "edit"}
                          placeholder="docs-server"
                          value={mcpForm.name}
                          onChange={(e) => setMcpForm({ ...mcpForm, name: e.target.value })}
                        />
                      </label>
                      <label className="eco-field">
                        <span className="eco-field-label">{t("ecosystem.transport")}</span>
                        <select
                          className="select"
                          value={mcpForm.transport}
                          onChange={(e) =>
                            setMcpForm({
                              ...mcpForm,
                              transport: e.target.value as "stdio" | "http",
                            })
                          }
                        >
                          <option value="stdio">stdio</option>
                          <option value="http">http</option>
                        </select>
                      </label>
                      <label className="eco-field">
                        <span className="eco-field-label">{t("ecosystem.policy")}</span>
                        <select
                          className="select"
                          value={mcpForm.policy}
                          onChange={(e) =>
                            setMcpForm({
                              ...mcpForm,
                              policy: e.target.value as "ask" | "allow" | "deny",
                            })
                          }
                        >
                          <option value="ask">ask</option>
                          <option value="allow">allow</option>
                          <option value="deny">deny</option>
                        </select>
                      </label>
                      <label className="eco-field">
                        <span className="eco-field-label">{t("ecosystem.timeout")}</span>
                        <input
                          className="input mono"
                          type="number"
                          min={1}
                          placeholder="10"
                          value={mcpForm.timeoutSec}
                          onChange={(e) => setMcpForm({ ...mcpForm, timeoutSec: e.target.value })}
                        />
                      </label>
                    </div>

                    <div className="providers-modal-switch-row">
                      <span>{t("ecosystem.enableServer")}</span>
                      <EcoToggle
                        checked={mcpForm.enabled}
                        label={t("ecosystem.enableServer")}
                        onChange={(next) => setMcpForm({ ...mcpForm, enabled: next })}
                      />
                    </div>

                    {mcpForm.transport === "stdio" ? (
                      <>
                        <div className="eco-form-grid-2">
                          <label className="eco-field">
                            <span className="eco-field-label">{t("ecosystem.command")}</span>
                            <input
                              className="input mono"
                              placeholder={t("ecosystem.commandPlaceholder")}
                              value={mcpForm.command}
                              onChange={(e) => setMcpForm({ ...mcpForm, command: e.target.value })}
                            />
                          </label>
                          <label className="eco-field">
                            <span className="eco-field-label">{t("ecosystem.cwd")}</span>
                            <input
                              className="input mono"
                              placeholder="/Users/..."
                              value={mcpForm.cwd}
                              onChange={(e) => setMcpForm({ ...mcpForm, cwd: e.target.value })}
                            />
                          </label>
                        </div>
                        <label className="eco-field">
                          <span className="eco-field-label">{t("ecosystem.argsLabel")}</span>
                          <textarea
                            className="input mono"
                            rows={3}
                            placeholder={
                              "-y\n@modelcontextprotocol/server-filesystem\n/path/with spaces"
                            }
                            value={mcpForm.argsText}
                            onChange={(e) => setMcpForm({ ...mcpForm, argsText: e.target.value })}
                          />
                        </label>
                        <div className="eco-kv-section">
                          <div className="between">
                            <span className="eco-field-label">
                              {t("ecosystem.envLabel")} <span className="mono">••••••</span>{" "}
                              {t("ecosystem.envKeepMask")}
                            </span>
                            <button
                              className="btn eco-compact-btn"
                              type="button"
                              onClick={() =>
                                setMcpForm({
                                  ...mcpForm,
                                  envRows: [...mcpForm.envRows, { id: kvSeq++, key: "", value: "" }],
                                })
                              }
                            >
                              <Plus size={12} /> {t("ecosystem.addVar")}
                            </button>
                          </div>
                          {mcpForm.envRows.map((row) => (
                            <div key={row.id} className="eco-kv-row">
                              <input
                                className="input mono eco-kv-key"
                                placeholder="KEY"
                                value={row.key}
                                onChange={(e) =>
                                  updateKvRow("envRows", row.id, { key: e.target.value })
                                }
                              />
                              <input
                                className="input mono eco-flex-input"
                                placeholder="value"
                                value={row.value}
                                onChange={(e) =>
                                  updateKvRow("envRows", row.id, { value: e.target.value })
                                }
                              />
                              <button
                                className="btn eco-compact-btn"
                                type="button"
                                aria-label="Remove env row"
                                onClick={() =>
                                  setMcpForm({
                                    ...mcpForm,
                                    envRows: mcpForm.envRows.filter((r) => r.id !== row.id),
                                  })
                                }
                              >
                                <Trash2 size={12} />
                              </button>
                            </div>
                          ))}
                        </div>
                      </>
                    ) : (
                      <>
                        <label className="eco-field">
                          <span className="eco-field-label">{t("ecosystem.urlLabel")}</span>
                          <input
                            className="input mono"
                            placeholder="https://example.com/mcp"
                            value={mcpForm.url}
                            onChange={(e) => setMcpForm({ ...mcpForm, url: e.target.value })}
                          />
                        </label>
                        <label className="eco-field">
                          <span className="eco-field-label">{t("ecosystem.bearerEnvLabel")}</span>
                          <input
                            className="input mono"
                            placeholder="TRELLO_MCP_TOKEN"
                            value={mcpForm.bearerTokenEnvVar}
                            onChange={(e) =>
                              setMcpForm({ ...mcpForm, bearerTokenEnvVar: e.target.value })
                            }
                          />
                        </label>
                        <div className="eco-kv-section">
                          <div className="between">
                            <span className="eco-field-label">
                              {t("ecosystem.headersLabel")} <span className="mono">••••••</span>{" "}
                              {t("ecosystem.headersKeepMask")}
                            </span>
                            <button
                              className="btn eco-compact-btn"
                              type="button"
                              onClick={() =>
                                setMcpForm({
                                  ...mcpForm,
                                  headerRows: [
                                    ...mcpForm.headerRows,
                                    { id: kvSeq++, key: "", value: "" },
                                  ],
                                })
                              }
                            >
                              <Plus size={12} /> {t("ecosystem.addHeader")}
                            </button>
                          </div>
                          {mcpForm.headerRows.map((row) => (
                            <div key={row.id} className="eco-kv-row">
                              <input
                                className="input mono eco-kv-key"
                                placeholder="Authorization"
                                value={row.key}
                                onChange={(e) =>
                                  updateKvRow("headerRows", row.id, { key: e.target.value })
                                }
                              />
                              <input
                                className="input mono eco-flex-input"
                                placeholder="Bearer ..."
                                value={row.value}
                                onChange={(e) =>
                                  updateKvRow("headerRows", row.id, { value: e.target.value })
                                }
                              />
                              <button
                                className="btn eco-compact-btn"
                                type="button"
                                aria-label="Remove header row"
                                onClick={() =>
                                  setMcpForm({
                                    ...mcpForm,
                                    headerRows: mcpForm.headerRows.filter((r) => r.id !== row.id),
                                  })
                                }
                              >
                                <Trash2 size={12} />
                              </button>
                            </div>
                          ))}
                        </div>
                      </>
                    )}
                  </div>

                  <div className="providers-modal-actions">
                    <button type="button" className="btn" onClick={() => setMcpForm(null)}>
                      {t("common.cancel")}
                    </button>
                    <button
                      type="button"
                      className="btn primary"
                      disabled={savingMcp}
                      onClick={() => void saveMcpForm()}
                    >
                      <Save size={14} /> {savingMcp ? t("ecosystem.saving") : t("ecosystem.saveMcp")}
                    </button>
                  </div>
                </div>
              </div>,
              document.body,
            )}
        </div>
      )}

      {tab === "personalization" && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="row" style={{ gap: 10 }}>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1 }}>
              <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                {t("ecosystem.persName")}
              </span>
              <input
                className="input"
                value={pers.userName}
                onChange={(e) => setPers({ ...pers, userName: e.target.value })}
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 130 }}>
              <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                {t("ecosystem.persLang")}
              </span>
              <select
                className="select"
                value={pers.preferredLanguage}
                onChange={(e) => setPers({ ...pers, preferredLanguage: e.target.value })}
              >
                <option value="vi">Tiếng Việt</option>
                <option value="en">English</option>
              </select>
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 180 }}>
              <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                {t("ecosystem.persTone")}
              </span>
              <select
                className="select"
                value={pers.tone}
                onChange={(e) => setPers({ ...pers, tone: e.target.value })}
              >
                <option value="concise">{t("ecosystem.toneConcise")}</option>
                <option value="direct">{t("ecosystem.toneDirect")}</option>
                <option value="detailed">{t("ecosystem.toneDetailed")}</option>
              </select>
            </label>
          </div>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              {t("ecosystem.persCustom")}
            </span>
            <textarea
              className="input"
              rows={3}
              value={pers.customInstructions}
              onChange={(e) => setPers({ ...pers, customInstructions: e.target.value })}
            />
          </label>
          <label className="between">
            <span style={{ fontSize: 13 }}>{t("ecosystem.persMemoryToggle")}</span>
            <input
              type="checkbox"
              checked={pers.memoryEnabled}
              onChange={(e) => setPers({ ...pers, memoryEnabled: e.target.checked })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              {t("ecosystem.persMemoryHint")}
            </span>
            <textarea
              className="input"
              rows={3}
              placeholder={t("ecosystem.persMemoryPlaceholder")}
              value={pers.memoryHint}
              onChange={(e) => setPers({ ...pers, memoryHint: e.target.value })}
            />
          </label>
          <div className="row" style={{ justifyContent: "flex-end" }}>
            <button
              className="btn primary"
              onClick={async () => {
                const saved = await hubApi.savePersonalization(pers);
                setPers(saved);
                notify(t("ecosystem.persSaved"));
              }}
            >
              <Save size={14} /> {t("ecosystem.persSaveBtn")}
            </button>
          </div>
        </div>
      )}

      {tab === "skills" && skills && (
        <div className="asst-settings-stack">
          <div
            className="asst-settings-tabs"
            role="tablist"
            aria-label={isVi ? "Mục quản lý Skills" : "Skills sections"}
          >
            <button
              type="button"
              role="tab"
              aria-selected={skillsSubTab === "library"}
              className={`asst-settings-tab ${skillsSubTab === "library" ? "active" : ""}`}
              onClick={() => setSkillsSubTab("library")}
            >
              <Sparkles size={14} />
              <span>{isVi ? "Thư viện Skills" : "Skills Library"}</span>
              <span className="asst-settings-count">
                {activeSkillsCount}/{skills.skills.length}
              </span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={skillsSubTab === "dirs"}
              className={`asst-settings-tab ${skillsSubTab === "dirs" ? "active" : ""}`}
              onClick={() => setSkillsSubTab("dirs")}
            >
              <FolderOpen size={14} />
              <span>{isVi ? "Thư mục nguồn" : "Source Folders"}</span>
              <span className="asst-settings-count">{1 + skills.extraDirs.length}</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={skillsSubTab === "preview"}
              className={`asst-settings-tab ${skillsSubTab === "preview" ? "active" : ""}`}
              onClick={() => setSkillsSubTab("preview")}
            >
              <FileCode2 size={14} />
              <span>{isVi ? "Xem trước Prompt" : "Prompt Preview"}</span>
            </button>
          </div>

          {skillsSubTab === "library" && (
            <div className="asst-settings-panel">
              <div className="eco-toolbar">
                <div className="models-provider-pills">
                  {(["all", "builtin", "workspace", "hub", "codex", "custom"] as SkillSourceFilter[]).map(
                    (f) => (
                      <button
                        type="button"
                        key={f}
                        className={`models-pill-btn ${skillFilter === f ? "active" : ""}`}
                        onClick={() => {
                          setSkillFilter(f);
                          setSkillPage(1);
                        }}
                      >
                        <span>
                          {f === "all"
                            ? t("ecosystem.filterAll")
                            : f === "builtin"
                              ? "Built-in"
                              : f}
                        </span>
                        <span className="models-pill-count">{skillCounts[f]}</span>
                      </button>
                    ),
                  )}
                </div>
                <div className="eco-toolbar-actions">
                  <div className="eco-search-wrap eco-skill-search">
                    <Search size={14} className="eco-search-icon" />
                    <input
                      className="input eco-search-input"
                      placeholder={t("ecosystem.searchSkillPlaceholder")}
                      value={skillQuery}
                      onChange={(e) => {
                        setSkillQuery(e.target.value);
                        setSkillPage(1);
                      }}
                    />
                    {skillQuery && (
                      <button
                        type="button"
                        className="settings-search-clear"
                        aria-label={isVi ? "Xóa tìm kiếm" : "Clear search"}
                        onClick={() => {
                          setSkillQuery("");
                          setSkillPage(1);
                        }}
                      >
                        <X size={12} />
                      </button>
                    )}
                  </div>
                  <button
                    type="button"
                    className="btn"
                    title={t("ecosystem.syncBundled")}
                    onClick={async () => {
                      const res = await hubApi.syncBundledSkills();
                      notify(res.message);
                      await load();
                    }}
                  >
                    <RefreshCw size={13} />
                    <span>Sync</span>
                  </button>
                </div>
              </div>

              <div className="eco-flat-list eco-list-top-border">
                {pagedSkills.map((sk) => (
                  <div key={sk.id} className={`eco-skill-row ${!sk.enabled ? "is-dim" : ""}`}>
                    <div className="eco-skill-info">
                      <div className="eco-mcp-title-line">
                        <span className="eco-mcp-name mono">{sk.name}</span>
                        <span
                          className={`badge ${sk.source === "builtin" ? "eco-badge-system" : "neutral"}`}
                        >
                          {sk.source === "builtin" ? "Built-in" : sk.source}
                        </span>
                      </div>
                      <div className="eco-skill-desc" title={sk.description || undefined}>
                        {sk.description || "—"}
                      </div>
                    </div>
                    <div className="eco-mcp-controls">
                      <button
                        type="button"
                        className="btn eco-icon-btn"
                        title={sk.path}
                        aria-label={`${t("ecosystem.openFolderTitle")}: ${sk.name}`}
                        onClick={async () => {
                          try {
                            await hubApi.openSkillDir(parentDirOf(sk.path));
                          } catch (e) {
                            notify(t("ecosystem.openDirErr").replace("{e}", (e as Error).message));
                          }
                        }}
                      >
                        <FolderOpen size={14} />
                      </button>
                      <EcoToggle
                        checked={sk.enabled}
                        label={sk.name}
                        onChange={async (next) => {
                          setSkills(await hubApi.toggleSkill(sk.id, next));
                        }}
                      />
                    </div>
                  </div>
                ))}
                {visibleSkills.length === 0 && (
                  <div className="providers-empty">{t("ecosystem.noMatchingSkills")}</div>
                )}
              </div>

              {visibleSkills.length > skillPageSize && (
                <div className="eco-pagination-wrap">
                  <PaginationBar
                    compact
                    totalItems={visibleSkills.length}
                    page={skillPage}
                    pageSize={skillPageSize}
                    pageSizeOptions={[10, 20, 50]}
                    onPageChange={setSkillPage}
                    onPageSizeChange={(nextSize) => {
                      setSkillPageSize(nextSize);
                      setSkillPage(1);
                    }}
                    isVi={isVi}
                  />
                </div>
              )}
            </div>
          )}

          {skillsSubTab === "dirs" && (
            <div className="asst-settings-panel">
              <div className="settings-section">
                <div className="settings-section-head">
                  <div className="asst-section-title-group">
                    <span className="settings-section-label">
                      {isVi ? "Thư mục mặc định (Bundled)" : "Default Bundled Directory"}
                    </span>
                    <span className="badge ready">
                      {t("ecosystem.skillsEnabledCount")
                        .replace("{active}", String(activeSkillsCount))
                        .replace("{total}", String(skills.skills.length))}
                    </span>
                  </div>
                </div>
                <div className="settings-row">
                  <div className="settings-row-info">
                    <div className="settings-row-title mono eco-path-title">
                      {skills.bundledDir}
                    </div>
                    <div className="settings-row-desc">
                      {isVi
                        ? "Nơi lưu bộ kỹ năng mặc định đi kèm Codex Hub."
                        : "Stores built-in skills bundled with Codex Hub."}
                    </div>
                  </div>
                  <div className="settings-row-control">
                    <button
                      type="button"
                      className="btn"
                      onClick={async () => {
                        try {
                          const res = await hubApi.openSkillDir(skills.bundledDir);
                          notify(res.message);
                        } catch (e) {
                          notify(t("ecosystem.openDirErr").replace("{e}", (e as Error).message));
                        }
                      }}
                    >
                      <FolderOpen size={13} /> {t("ecosystem.openBundled")}
                    </button>
                    <button
                      type="button"
                      className="btn primary"
                      onClick={async () => {
                        const res = await hubApi.syncBundledSkills();
                        notify(res.message);
                        await load();
                      }}
                    >
                      <RefreshCw size={13} /> {t("ecosystem.syncBundled")}
                    </button>
                  </div>
                </div>
              </div>

              {skills.suggestedDirs && skills.suggestedDirs.length > 0 && (
                <div className="settings-section">
                  <div className="settings-section-head">
                    <span className="settings-section-label">{t("ecosystem.suggestedDirs")}</span>
                  </div>
                  {skills.suggestedDirs.map((d) => (
                    <div key={d.path} className="settings-row">
                      <div className="settings-row-info">
                        <div className="eco-mcp-title-line">
                          <span className="settings-row-title mono eco-path-title">{d.path}</span>
                          <span className="badge neutral">{d.skillCount}</span>
                          {d.alreadyAdded && (
                            <span className="badge ready">{t("ecosystem.scanning")}</span>
                          )}
                        </div>
                      </div>
                      <div className="settings-row-control">
                        {!d.alreadyAdded && (
                          <button
                            type="button"
                            className="btn eco-compact-btn"
                            onClick={async () => {
                              const next = await hubApi.manageSkillDir("add", d.path);
                              setSkills(next);
                              notify(t("ecosystem.dirAttached").replace("{path}", d.path));
                            }}
                          >
                            <Plus size={12} /> {t("ecosystem.quickAdd")}
                          </button>
                        )}
                        <button
                          type="button"
                          className="btn eco-icon-btn"
                          title={t("ecosystem.openFolderTitle")}
                          onClick={async () => {
                            try {
                              await hubApi.openSkillDir(d.path);
                            } catch (e) {
                              notify(t("ecosystem.openDirErr").replace("{e}", (e as Error).message));
                            }
                          }}
                        >
                          <FolderOpen size={14} />
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}

              <div className="settings-section">
                <div className="settings-section-head">
                  <span className="settings-section-label">
                    {isVi ? "Thư mục tùy chỉnh" : "Custom Directories"}
                  </span>
                </div>
                <div className="eco-dir-add-row">
                  <input
                    className="input mono eco-flex-input"
                    placeholder={t("ecosystem.addDirPlaceholder")}
                    value={extraDirInput}
                    onChange={(e) => setExtraDirInput(e.target.value)}
                  />
                  <button
                    type="button"
                    className="btn primary"
                    disabled={!extraDirInput.trim()}
                    onClick={async () => {
                      const next = await hubApi.manageSkillDir("add", extraDirInput.trim());
                      setSkills(next);
                      setExtraDirInput("");
                      notify(t("ecosystem.dirAdded"));
                    }}
                  >
                    <Plus size={13} /> {t("ecosystem.addDir")}
                  </button>
                </div>
                <div className="eco-flat-list">
                  {skills.extraDirs.length === 0 ? (
                    <div className="providers-empty">
                      {isVi
                        ? "Chưa gắn thêm thư mục SKILL.md tùy chỉnh nào."
                        : "No custom SKILL.md directories added yet."}
                    </div>
                  ) : (
                    skills.extraDirs.map((dir) => (
                      <div key={dir} className="settings-row">
                        <div className="settings-row-info">
                          <div className="settings-row-title mono eco-path-title">{dir}</div>
                        </div>
                        <div className="settings-row-control">
                          <button
                            type="button"
                            className="btn eco-icon-btn"
                            title={t("ecosystem.openFolderTitle")}
                            onClick={() => void hubApi.openSkillDir(dir)}
                          >
                            <FolderOpen size={14} />
                          </button>
                          <button
                            type="button"
                            className="btn danger eco-icon-btn"
                            title={t("ecosystem.removeDirTitle")}
                            onClick={async () => {
                              setSkills(await hubApi.manageSkillDir("remove", dir));
                            }}
                          >
                            <Trash2 size={14} />
                          </button>
                        </div>
                      </div>
                    ))
                  )}
                </div>
              </div>
            </div>
          )}

          {skillsSubTab === "preview" && (
            <div className="asst-settings-panel">
              <div className="settings-section">
                <div className="settings-section-head">
                  <span className="settings-section-label">{t("ecosystem.previewTitle")}</span>
                  <button
                    type="button"
                    className="btn eco-compact-btn"
                    disabled={!skills.promptPreview}
                    onClick={() => {
                      void navigator.clipboard.writeText(skills.promptPreview ?? "");
                      notify(isVi ? "Đã sao chép prompt Skills." : "Copied Skills prompt.");
                    }}
                  >
                    <Copy size={12} /> {isVi ? "Sao chép" : "Copy"}
                  </button>
                </div>
                <pre className="eco-prompt-pre mono">
                  {skills.promptPreview || t("ecosystem.noPreview")}
                </pre>
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
