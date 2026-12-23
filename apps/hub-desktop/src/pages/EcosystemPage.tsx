import { Fragment, useEffect, useMemo, useRef, useState } from "react";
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
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Save,
  Search,
  Trash2,
  X,
} from "lucide-react";
import {
  ExternalMcpSource,
  hubApi,
  McpInspectResult,
  McpOAuthStatus,
  McpServer,
  McpToolSummary,
  PersonalizationConfig,
  SkillsSnapshot,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

type Tab = "mcp" | "personalization" | "skills";
type SkillSourceFilter = "all" | "workspace" | "hub" | "codex" | "custom";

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
  const [mcpPageSize, setMcpPageSize] = useState(10);
  const [skillPage, setSkillPage] = useState(1);
  const [skillPageSize, setSkillPageSize] = useState(10);

  // MCP state
  const [servers, setServers] = useState<McpServer[]>([]);
  const [externalSources, setExternalSources] = useState<ExternalMcpSource[]>([]);
  const [inspectMap, setInspectMap] = useState<Record<string, McpInspectResult>>({});
  const [testingName, setTestingName] = useState<string | null>(null);
  const [expandedToolsName, setExpandedToolsName] = useState<string | null>(null);
  const [toolSearch, setToolSearch] = useState("");
  const [confirmDeleteName, setConfirmDeleteName] = useState<string | null>(null);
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
  const [showRawImport, setShowRawImport] = useState(false);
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
  const [showSkillPreview, setShowSkillPreview] = useState(true);

  const load = async () => {
    try {
      const [mRes, extRes, pRes, sRes] = await Promise.all([
        hubApi.listMcp().catch(() => ({ data: [] })),
        hubApi.listExternalMcpSources().catch(() => ({ data: [] })),
        hubApi.getPersonalization().catch(() => null),
        hubApi.listSkills().catch(() => null),
      ]);
      setServers(mRes.data);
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
      if (mcpForm || showRawImport) return;
      const now = Date.now();
      if (now - lastFocusRef.current < 5000) return;
      lastFocusRef.current = now;
      void load();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  });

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

  const pagedServers = useMemo(() => {
    const start = (mcpPage - 1) * mcpPageSize;
    return servers.slice(start, start + mcpPageSize);
  }, [servers, mcpPage, mcpPageSize]);

  const pagedSkills = useMemo(() => {
    const start = (skillPage - 1) * skillPageSize;
    return visibleSkills.slice(start, start + skillPageSize);
  }, [visibleSkills, skillPage, skillPageSize]);

  const activeSkillsCount = (skills?.skills ?? []).filter((s) => s.enabled).length;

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
        <>
          <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
            <div style={{ fontSize: 13, color: "var(--color-text-secondary)" }}>
              {t("ecosystem.mcpDescPrefix")} <span className="mono">~/.codex/config.toml</span>{" "}
              {t("ecosystem.mcpDescSuffix")}
            </div>
            <div className="row" style={{ gap: 8 }}>
              <button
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
              <button className="btn primary" onClick={() => setMcpForm(emptyMcpForm())}>
                <Plus size={14} /> {t("ecosystem.addMcp")}
              </button>
            </div>
          </div>

          {mcpForm && (
            <div
              className="card"
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 10,
                border: "1px solid var(--color-accent)",
              }}
            >
              <div className="between">
                <strong>
                  {mcpForm.mode === "edit"
                    ? t("ecosystem.editMcpTitle").replace("{name}", mcpForm.name)
                    : t("ecosystem.addMcpTitle")}
                </strong>
                <button className="btn" onClick={() => setMcpForm(null)}>
                  <X size={13} /> {t("ecosystem.close")}
                </button>
              </div>
              <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
                <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 190 }}>
                  <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                    {t("ecosystem.serverName")}
                  </span>
                  <input
                    className="input mono"
                    disabled={mcpForm.mode === "edit"}
                    placeholder="docs-server"
                    value={mcpForm.name}
                    onChange={(e) => setMcpForm({ ...mcpForm, name: e.target.value })}
                  />
                </label>
                <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 110 }}>
                  <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                    {t("ecosystem.transport")}
                  </span>
                  <select
                    className="select"
                    value={mcpForm.transport}
                    onChange={(e) =>
                      setMcpForm({ ...mcpForm, transport: e.target.value as "stdio" | "http" })
                    }
                  >
                    <option value="stdio">stdio</option>
                    <option value="http">http</option>
                  </select>
                </label>
                <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 110 }}>
                  <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                    {t("ecosystem.policy")}
                  </span>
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
                <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 110 }}>
                  <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                    {t("ecosystem.timeout")}
                  </span>
                  <input
                    className="input mono"
                    type="number"
                    min={1}
                    placeholder="10"
                    value={mcpForm.timeoutSec}
                    onChange={(e) => setMcpForm({ ...mcpForm, timeoutSec: e.target.value })}
                  />
                </label>
                <label
                  className="row"
                  style={{ gap: 6, marginTop: 18, fontSize: 13, cursor: "pointer" }}
                >
                  <input
                    type="checkbox"
                    checked={mcpForm.enabled}
                    onChange={(e) => setMcpForm({ ...mcpForm, enabled: e.target.checked })}
                  />
                  {t("ecosystem.enableServer")}
                </label>
              </div>

              {mcpForm.transport === "stdio" ? (
                <>
                  <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
                    <label
                      style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1, minWidth: 200 }}
                    >
                      <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                        {t("ecosystem.command")}
                      </span>
                      <input
                        className="input mono"
                        placeholder={t("ecosystem.commandPlaceholder")}
                        value={mcpForm.command}
                        onChange={(e) => setMcpForm({ ...mcpForm, command: e.target.value })}
                      />
                    </label>
                    <label
                      style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1, minWidth: 200 }}
                    >
                      <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                        {t("ecosystem.cwd")}
                      </span>
                      <input
                        className="input mono"
                        placeholder="/Users/..."
                        value={mcpForm.cwd}
                        onChange={(e) => setMcpForm({ ...mcpForm, cwd: e.target.value })}
                      />
                    </label>
                  </div>
                  <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                      {t("ecosystem.argsLabel")}
                    </span>
                    <textarea
                      className="input mono"
                      rows={3}
                      placeholder={"-y\n@modelcontextprotocol/server-filesystem\n/path/with spaces"}
                      value={mcpForm.argsText}
                      onChange={(e) => setMcpForm({ ...mcpForm, argsText: e.target.value })}
                    />
                  </label>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div className="between">
                      <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                        {t("ecosystem.envLabel")} <span className="mono">••••••</span>{" "}
                        {t("ecosystem.envKeepMask")}
                      </span>
                      <button
                        className="btn"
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
                      <div key={row.id} className="row" style={{ gap: 6 }}>
                        <input
                          className="input mono"
                          placeholder="KEY"
                          value={row.key}
                          onChange={(e) => updateKvRow("envRows", row.id, { key: e.target.value })}
                          style={{ width: 200 }}
                        />
                        <input
                          className="input mono"
                          placeholder="value"
                          value={row.value}
                          onChange={(e) => updateKvRow("envRows", row.id, { value: e.target.value })}
                          style={{ flex: 1 }}
                        />
                        <button
                          className="btn"
                          type="button"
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
                  <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                      {t("ecosystem.urlLabel")}
                    </span>
                    <input
                      className="input mono"
                      placeholder="https://example.com/mcp"
                      value={mcpForm.url}
                      onChange={(e) => setMcpForm({ ...mcpForm, url: e.target.value })}
                    />
                  </label>
                  <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                      {t("ecosystem.bearerEnvLabel")}
                    </span>
                    <input
                      className="input mono"
                      placeholder="TRELLO_MCP_TOKEN"
                      value={mcpForm.bearerTokenEnvVar}
                      onChange={(e) =>
                        setMcpForm({ ...mcpForm, bearerTokenEnvVar: e.target.value })
                      }
                    />
                  </label>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div className="between">
                      <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                        {t("ecosystem.headersLabel")} <span className="mono">••••••</span>{" "}
                        {t("ecosystem.headersKeepMask")}
                      </span>
                      <button
                        className="btn"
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
                      <div key={row.id} className="row" style={{ gap: 6 }}>
                        <input
                          className="input mono"
                          placeholder="Authorization"
                          value={row.key}
                          onChange={(e) =>
                            updateKvRow("headerRows", row.id, { key: e.target.value })
                          }
                          style={{ width: 200 }}
                        />
                        <input
                          className="input mono"
                          placeholder="Bearer ..."
                          value={row.value}
                          onChange={(e) =>
                            updateKvRow("headerRows", row.id, { value: e.target.value })
                          }
                          style={{ flex: 1 }}
                        />
                        <button
                          className="btn"
                          type="button"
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

              <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
                <button className="btn" onClick={() => setMcpForm(null)}>
                  {t("common.cancel")}
                </button>
                <button
                  className="btn primary"
                  disabled={savingMcp}
                  onClick={() => void saveMcpForm()}
                >
                  <Save size={14} /> {savingMcp ? t("ecosystem.saving") : t("ecosystem.saveMcp")}
                </button>
              </div>
            </div>
          )}

          <div className="card table-wrap">
            {servers.length === 0 ? (
              <div style={{ fontSize: 13, color: "var(--color-text-secondary)" }}>
                {t("ecosystem.mcpEmptyPrefix")} <span className="mono">~/.codex/config.toml</span>.
              </div>
            ) : (
              <table className="table">
                <thead>
                  <tr>
                    <th>{t("ecosystem.colServer")}</th>
                    <th>{t("ecosystem.transport")}</th>
                    <th>{t("ecosystem.colCommandUrl")}</th>
                    <th>{t("ecosystem.policy")}</th>
                    <th>{t("ecosystem.colEnabled")}</th>
                    <th>{t("ecosystem.colActions")}</th>
                  </tr>
                </thead>
                <tbody>
                  {pagedServers.map((s) => {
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
                    return (
                      <Fragment key={s.name}>
                        <tr>
                          <td className="mono">
                            <div style={{ fontWeight: 600 }}>{s.name}</div>
                            {s.cwd && (
                              <div style={{ fontSize: 11, color: "var(--color-text-tertiary)" }}>
                                cwd: {s.cwd}
                              </div>
                            )}
                          </td>
                          <td>
                            <span className="badge neutral">{s.transport}</span>
                          </td>
                          <td className="mono eco-cmd-cell" title={s.transport === "http" ? s.url ?? "" : `${s.command ?? ""} ${s.args.join(" ")}`.trim()}>
                            {s.transport === "http"
                              ? s.url
                              : `${s.command ?? ""} ${s.args.join(" ")}`.trim()}
                            {badge && (
                              <div
                                style={{
                                  fontSize: 11,
                                  color: badge.ok ? "var(--color-accent)" : "var(--color-danger)",
                                  marginTop: 2,
                                }}
                              >
                                {badge.ok
                                  ? `OK · ${badge.latencyMs}ms · ${badge.count} tools`
                                  : t("ecosystem.mcpErrShort").replace("{e}", badge.error ?? "")}
                              </div>
                            )}
                            {s.transport === "http" && (s.bearerTokenEnvVar || oauth) && (
                              <div className="row" style={{ gap: 6, flexWrap: "wrap", marginTop: 4 }}>
                                {s.bearerTokenEnvVar && (
                                  <span className="badge neutral mono" style={{ fontSize: 10 }}>
                                    env: {s.bearerTokenEnvVar}
                                  </span>
                                )}
                                {oauth && oauth.state !== "none" && (
                                  <span
                                    className={`badge ${
                                      oauth.state === "connected"
                                        ? "ok"
                                        : oauth.state === "pending"
                                          ? "warn"
                                          : oauth.state === "expired"
                                            ? "danger"
                                            : "neutral"
                                    }`}
                                    style={{ fontSize: 10 }}
                                  >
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
                            )}
                          </td>
                          <td>
                            <select
                              className="select"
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
                          </td>
                          <td>
                            <input
                              type="checkbox"
                              checked={s.enabled}
                              onChange={async (e) => {
                                await hubApi.toggleMcp(s.name, e.target.checked);
                                await load();
                              }}
                            />
                          </td>
                          <td>
                            <div className="row" style={{ gap: 6, flexWrap: "wrap" }}>
                              {details.length > 0 && (
                                <button
                                  className="btn"
                                  onClick={() => {
                                    setToolSearch("");
                                    setExpandedToolsName(isExpanded ? null : s.name);
                                  }}
                                >
                                  {isExpanded ? (
                                    <ChevronDown size={12} />
                                  ) : (
                                    <ChevronRight size={12} />
                                  )}
                                  {t("ecosystem.toolsBtn").replace("{n}", String(details.length))}
                                </button>
                              )}
                              {s.transport === "http" &&
                                (oauth?.state === "connected" ? (
                                  <button
                                    className="btn"
                                    onClick={async () => {
                                      try {
                                        await hubApi.logoutMcpOAuth(s.name);
                                        setOauthLiveStatus((prev) => {
                                          const next = { ...prev };
                                          delete next[s.name];
                                          return next;
                                        });
                                        notify(
                                          t("ecosystem.oauthLogoutMsg").replace("{name}", s.name),
                                        );
                                        await load();
                                      } catch (e) {
                                        notify(
                                          t("ecosystem.oauthErrMsg")
                                            .replace("{name}", s.name)
                                            .replace("{e}", (e as Error).message),
                                        );
                                      }
                                    }}
                                  >
                                    <LogOut size={12} /> {t("ecosystem.oauthLogout")}
                                  </button>
                                ) : (
                                  <button
                                    className="btn"
                                    disabled={oauthStartingName === s.name}
                                    onClick={() => void startOAuth(s.name, false)}
                                  >
                                    <KeyRound size={12} />{" "}
                                    {oauthStartingName === s.name
                                      ? t("ecosystem.oauthStarting")
                                      : t("ecosystem.oauthLogin")}
                                  </button>
                                ))}
                              <button
                                className="btn"
                                disabled={testingName === s.name}
                                onClick={async () => {
                                  setTestingName(s.name);
                                  try {
                                    const res = await hubApi.testMcp(s.name);
                                    setInspectMap((prev) => ({ ...prev, [s.name]: res }));
                                    if (res.ok && (res.toolDetails?.length ?? res.tools.length) > 0) {
                                      setExpandedToolsName(s.name);
                                    }
                                    notify(
                                      res.ok
                                        ? t("ecosystem.mcpTestOk")
                                            .replace("{name}", s.name)
                                            .replace("{n}", String(res.tools.length))
                                        : t("ecosystem.mcpTestErr")
                                            .replace("{name}", s.name)
                                            .replace("{e}", res.error ?? ""),
                                    );
                                    await load();
                                  } finally {
                                    setTestingName(null);
                                  }
                                }}
                              >
                                <Play size={12} />{" "}
                                {testingName === s.name
                                  ? t("ecosystem.testing")
                                  : t("ecosystem.test")}
                              </button>
                              <button className="btn" onClick={() => setMcpForm(editMcpForm(s))}>
                                <Pencil size={12} /> {t("ecosystem.edit")}
                              </button>
                              {confirmDeleteName === s.name ? (
                                <>
                                  <button
                                    className="btn danger"
                                    onClick={async () => {
                                      await hubApi.deleteMcp(s.name);
                                      setConfirmDeleteName(null);
                                      notify(t("ecosystem.mcpDeleted").replace("{name}", s.name));
                                      await load();
                                    }}
                                  >
                                    {t("ecosystem.confirm")}
                                  </button>
                                  <button
                                    className="btn"
                                    onClick={() => setConfirmDeleteName(null)}
                                  >
                                    {t("common.cancel")}
                                  </button>
                                </>
                              ) : (
                                <button
                                  className="btn danger"
                                  onClick={() => setConfirmDeleteName(s.name)}
                                >
                                  <Trash2 size={12} />
                                </button>
                              )}
                            </div>
                          </td>
                        </tr>
                        {s.transport === "http" && isOAuthPanelOpen && (
                          <tr>
                            <td
                              colSpan={6}
                              style={{ background: "var(--color-bg-elevated)", padding: 12 }}
                            >
                              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                                <div className="between" style={{ gap: 8 }}>
                                  <strong style={{ fontSize: 12 }}>
                                    OAuth 2.0 · <span className="mono">{s.name}</span>
                                  </strong>
                                  <button
                                    className="btn"
                                    onClick={() => setOauthPanelName(null)}
                                  >
                                    <X size={12} /> {t("ecosystem.close")}
                                  </button>
                                </div>
                                {oauth?.lastError && (
                                  <div style={{ fontSize: 12, color: "var(--color-danger)" }}>
                                    {oauth.lastError}
                                  </div>
                                )}
                                {oauth?.pendingAuthUrl && (
                                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                                    <div className="row" style={{ gap: 6, flexWrap: "wrap" }}>
                                      <input
                                        className="input mono"
                                        readOnly
                                        value={oauth.pendingAuthUrl}
                                        style={{ flex: 1, minWidth: 220, fontSize: 11 }}
                                      />
                                      <button
                                        className="btn"
                                        type="button"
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
                                        className="btn"
                                        href={oauth.pendingAuthUrl}
                                        target="_blank"
                                        rel="noreferrer"
                                      >
                                        <ExternalLink size={12} />{" "}
                                        {t("ecosystem.oauthOpenBrowser")}
                                      </a>
                                    </div>
                                    <div style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                                      {t("ecosystem.oauthManualHint")}
                                    </div>
                                    <div className="row" style={{ gap: 6, flexWrap: "wrap" }}>
                                      <input
                                        className="input mono"
                                        placeholder={t("ecosystem.oauthManualPlaceholder")}
                                        value={oauthManualInput}
                                        onChange={(e) => setOauthManualInput(e.target.value)}
                                        style={{ flex: 1, minWidth: 220, fontSize: 11 }}
                                      />
                                      <button
                                        className="btn primary"
                                        type="button"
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
                                    className="btn"
                                    type="button"
                                    style={{ fontSize: 11 }}
                                    onClick={() => setOauthShowAdvanced((v) => !v)}
                                  >
                                    {oauthShowAdvanced ? (
                                      <ChevronDown size={12} />
                                    ) : (
                                      <ChevronRight size={12} />
                                    )}{" "}
                                    {t("ecosystem.oauthAdvanced")}
                                  </button>
                                  {oauthShowAdvanced && (
                                    <div
                                      className="row"
                                      style={{ gap: 6, flexWrap: "wrap", marginTop: 8 }}
                                    >
                                      <input
                                        className="input mono"
                                        placeholder="Client ID"
                                        value={oauthClientId}
                                        onChange={(e) => setOauthClientId(e.target.value)}
                                        style={{ width: 180, fontSize: 11 }}
                                      />
                                      <input
                                        className="input mono"
                                        type="password"
                                        placeholder="Client Secret (optional)"
                                        value={oauthClientSecret}
                                        onChange={(e) => setOauthClientSecret(e.target.value)}
                                        style={{ width: 180, fontSize: 11 }}
                                      />
                                      <input
                                        className="input mono"
                                        placeholder="Scopes (space separated)"
                                        value={oauthScopes}
                                        onChange={(e) => setOauthScopes(e.target.value)}
                                        style={{ flex: 1, minWidth: 160, fontSize: 11 }}
                                      />
                                      <button
                                        className="btn primary"
                                        type="button"
                                        disabled={oauthStartingName === s.name}
                                        onClick={() => void startOAuth(s.name, true)}
                                      >
                                        {t("ecosystem.oauthRetry")}
                                      </button>
                                    </div>
                                  )}
                                </div>
                              </div>
                            </td>
                          </tr>
                        )}
                        {isExpanded && (
                          <tr>
                            <td
                              colSpan={6}
                              style={{ background: "var(--color-bg-elevated)", padding: 12 }}
                            >
                              <div className="between" style={{ marginBottom: 8, gap: 8 }}>
                                <strong style={{ fontSize: 12 }}>
                                  {t("ecosystem.toolsListTitle")}{" "}
                                  <span className="mono">{s.name}</span> ({filteredTools.length}/
                                  {details.length})
                                </strong>
                                <div className="row" style={{ gap: 6 }}>
                                  <Search size={13} />
                                  <input
                                    className="input"
                                    placeholder={t("ecosystem.filterToolPlaceholder")}
                                    value={toolSearch}
                                    onChange={(e) => setToolSearch(e.target.value)}
                                    style={{ width: 200, padding: "4px 8px" }}
                                  />
                                </div>
                              </div>
                              {filteredTools.length === 0 ? (
                                <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                                  {t("ecosystem.noMatchingTools")}
                                </div>
                              ) : (
                                <div
                                  style={{
                                    display: "grid",
                                    gridTemplateColumns: "repeat(auto-fill, minmax(260px, 1fr))",
                                    gap: 8,
                                  }}
                                >
                                  {filteredTools.map((tl) => (
                                    <div
                                      key={tl.name}
                                      style={{
                                        border: "1px solid var(--color-border)",
                                        borderRadius: 6,
                                        padding: 8,
                                        fontSize: 12,
                                      }}
                                    >
                                      <div className="mono" style={{ fontWeight: 600 }}>
                                        {tl.name}
                                      </div>
                                      {tl.description && (
                                        <div
                                          style={{
                                            color: "var(--color-text-secondary)",
                                            marginTop: 2,
                                          }}
                                        >
                                          {tl.description}
                                        </div>
                                      )}
                                    </div>
                                  ))}
                                </div>
                              )}
                            </td>
                          </tr>
                        )}
                      </Fragment>
                    );
                  })}
                </tbody>
              </table>
            )}
            {servers.length > mcpPageSize && (
              <PaginationBar
                totalItems={servers.length}
                page={mcpPage}
                pageSize={mcpPageSize}
                pageSizeOptions={[10, 20, 50]}
                onPageChange={setMcpPage}
                onPageSizeChange={(nextSize) => {
                  setMcpPageSize(nextSize);
                  setMcpPage(1);
                }}
                isVi={isVi}
              />
            )}
          </div>

          {externalSources.length > 0 && (
            <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <strong>{t("ecosystem.externalTitle")}</strong>
              {externalSources.map((src) => (
                <div
                  key={src.sourceId}
                  style={{
                    border: "1px solid var(--color-border)",
                    borderRadius: 8,
                    padding: 10,
                    display: "flex",
                    flexDirection: "column",
                    gap: 8,
                  }}
                >
                  <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
                    <div>
                      <strong>{src.label}</strong>{" "}
                      <span className="badge neutral">{src.servers.length}</span>
                      <div
                        className="mono"
                        style={{ fontSize: 11, color: "var(--color-text-tertiary)" }}
                      >
                        {src.path}
                      </div>
                    </div>
                    <button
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
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    {src.servers.map((sv) => (
                      <div key={sv.name} className="between" style={{ fontSize: 12, gap: 8 }}>
                        <div className="mono" style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                          <strong>{sv.name}</strong> ({sv.transport}) —{" "}
                          <span style={{ color: "var(--color-text-tertiary)" }}>{sv.summary}</span>
                        </div>
                        {sv.alreadyInstalled ? (
                          <span className="badge ready">{t("ecosystem.alreadyInstalled")}</span>
                        ) : (
                          <button
                            className="btn"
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
                    ))}
                  </div>
                </div>
              ))}
            </div>
          )}

          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div className="between">
              <strong>{t("ecosystem.rawImportTitle")}</strong>
              <button className="btn" onClick={() => setShowRawImport((v) => !v)}>
                {showRawImport ? t("ecosystem.hide") : t("ecosystem.openJsonBox")}
              </button>
            </div>
            {showRawImport && (
              <>
                <textarea
                  className="input mono"
                  rows={4}
                  placeholder='{"mcpServers":{"demo":{"command":"npx","args":["-y","server-demo"]}}}'
                  value={importJson}
                  onChange={(e) => setImportJson(e.target.value)}
                />
                <div className="row" style={{ justifyContent: "flex-end" }}>
                  <button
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
                    {t("ecosystem.importJsonBtn")}
                  </button>
                </div>
              </>
            )}
          </div>
        </>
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
        <>
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
              <div>
                <strong>{t("ecosystem.skillsDirTitle")}</strong>{" "}
                <span className="badge ready">
                  {t("ecosystem.skillsEnabledCount")
                    .replace("{active}", String(activeSkillsCount))
                    .replace("{total}", String(skills.skills.length))}
                </span>
                <div className="mono" style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                  Bundled: {skills.bundledDir}
                </div>
              </div>
              <div className="row" style={{ gap: 8 }}>
                <button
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

            {skills.suggestedDirs && skills.suggestedDirs.length > 0 && (
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                  {t("ecosystem.suggestedDirs")}
                </span>
                <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
                  {skills.suggestedDirs.map((d) => (
                    <div
                      key={d.path}
                      style={{
                        border: "1px solid var(--color-border)",
                        borderRadius: 8,
                        padding: "6px 10px",
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        fontSize: 12,
                      }}
                    >
                      <span className="mono">{d.path}</span>
                      <span className="badge neutral">{d.skillCount}</span>
                      {d.alreadyAdded ? (
                        <span className="badge ready">{t("ecosystem.scanning")}</span>
                      ) : (
                        <button
                          className="btn"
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
                        className="btn"
                        onClick={async () => {
                          try {
                            await hubApi.openSkillDir(d.path);
                          } catch (e) {
                            notify(t("ecosystem.openDirErr").replace("{e}", (e as Error).message));
                          }
                        }}
                      >
                        <FolderOpen size={12} />
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            )}

            <div className="row" style={{ gap: 8 }}>
              <input
                className="input mono"
                placeholder={t("ecosystem.addDirPlaceholder")}
                value={extraDirInput}
                onChange={(e) => setExtraDirInput(e.target.value)}
                style={{ flex: 1 }}
              />
              <button
                className="btn"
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
            {skills.extraDirs.length > 0 && (
              <div className="row" style={{ flexWrap: "wrap", gap: 6 }}>
                {skills.extraDirs.map((dir) => (
                  <span key={dir} className="badge neutral" style={{ gap: 6 }}>
                    <span className="mono">{dir}</span>
                    <button
                      style={{ background: "transparent", border: 0, cursor: "pointer", color: "inherit" }}
                      title={t("ecosystem.openFolderTitle")}
                      onClick={() => void hubApi.openSkillDir(dir)}
                    >
                      <FolderOpen size={11} />
                    </button>
                    <button
                      style={{ background: "transparent", border: 0, cursor: "pointer", color: "inherit" }}
                      title={t("ecosystem.removeDirTitle")}
                      onClick={async () => {
                        setSkills(await hubApi.manageSkillDir("remove", dir));
                      }}
                    >
                      ×
                    </button>
                  </span>
                ))}
              </div>
            )}
          </div>

          <div className="card table-wrap">
            <div className="between" style={{ marginBottom: 10, flexWrap: "wrap", gap: 8 }}>
              <div className="tabs">
                {(["all", "workspace", "hub", "codex", "custom"] as SkillSourceFilter[]).map((f) => (
                  <button
                    key={f}
                    className={`tab-btn ${skillFilter === f ? "active" : ""}`}
                    onClick={() => {
                      setSkillFilter(f);
                      setSkillPage(1);
                    }}
                  >
                    {f === "all" ? t("ecosystem.filterAll") : f}
                  </button>
                ))}
              </div>
              <div className="row" style={{ gap: 6 }}>
                <Search size={13} />
                <input
                  className="input"
                  placeholder={t("ecosystem.searchSkillPlaceholder")}
                  value={skillQuery}
                  onChange={(e) => {
                    setSkillQuery(e.target.value);
                    setSkillPage(1);
                  }}
                  style={{ width: 240 }}
                />
              </div>
            </div>

            <table className="table">
              <thead>
                <tr>
                  <th>{t("ecosystem.colSkill")}</th>
                  <th>{t("ecosystem.colSource")}</th>
                  <th>{t("ecosystem.colDesc")}</th>
                  <th>{t("ecosystem.colFolder")}</th>
                  <th>{t("ecosystem.colEnabled")}</th>
                </tr>
              </thead>
              <tbody>
                {pagedSkills.map((sk) => (
                  <tr key={sk.id}>
                    <td className="mono" style={{ fontWeight: 600 }}>
                      {sk.name}
                    </td>
                    <td>
                      <span className="badge neutral">{sk.source}</span>
                    </td>
                    <td style={{ fontSize: 12 }}>
                      <div className="eco-skill-desc" title={sk.description || undefined}>
                        {sk.description || "—"}
                      </div>
                    </td>
                    <td>
                      <button
                        className="btn"
                        title={sk.path}
                        onClick={async () => {
                          try {
                            await hubApi.openSkillDir(parentDirOf(sk.path));
                          } catch (e) {
                            notify(t("ecosystem.openDirErr").replace("{e}", (e as Error).message));
                          }
                        }}
                      >
                        <FolderOpen size={12} /> {t("ecosystem.open")}
                      </button>
                    </td>
                    <td>
                      <input
                        type="checkbox"
                        checked={sk.enabled}
                        onChange={async (e) => {
                          setSkills(await hubApi.toggleSkill(sk.id, e.target.checked));
                        }}
                      />
                    </td>
                  </tr>
                ))}
                {visibleSkills.length === 0 && (
                  <tr>
                    <td colSpan={5} className="table-empty-cell">
                      {t("ecosystem.noMatchingSkills")}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
            <PaginationBar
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

          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div className="between">
              <strong>{t("ecosystem.previewTitle")}</strong>
              <button className="btn" onClick={() => setShowSkillPreview((v) => !v)}>
                {showSkillPreview ? t("ecosystem.collapse") : t("ecosystem.expand")}
              </button>
            </div>
            {showSkillPreview && (
              <pre
                className="mono"
                style={{
                  margin: 0,
                  padding: 10,
                  background: "var(--color-bg-elevated)",
                  borderRadius: 6,
                  fontSize: 11,
                  whiteSpace: "pre-wrap",
                  wordBreak: "break-word",
                }}
              >
                {skills.promptPreview || t("ecosystem.noPreview")}
              </pre>
            )}
          </div>
        </>
      )}
    </div>
  );
}
