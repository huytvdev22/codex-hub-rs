import { Fragment, useEffect, useMemo, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Download,
  FileCode2,
  FolderOpen,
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
  McpServer,
  McpToolSummary,
  PersonalizationConfig,
  SkillsSnapshot,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

type Tab = "mcp" | "personalization" | "skills";
type SkillSourceFilter = "all" | "hub" | "codex" | "custom";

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
  policy: s.policy,
  timeoutSec: s.timeoutSec ? String(s.timeoutSec) : "",
  envRows: toKvRows(s.env),
  headerRows: toKvRows(s.headers),
});

function parentDirOf(filePath: string): string {
  const idx = Math.max(filePath.lastIndexOf("/"), filePath.lastIndexOf("\\"));
  return idx > 0 ? filePath.slice(0, idx) : filePath;
}

export function EcosystemPage({ notify }: { notify: (msg: string) => void }) {
  const { t } = useI18n();
  const [tab, setTab] = useState<Tab>("mcp");

  // MCP state
  const [servers, setServers] = useState<McpServer[]>([]);
  const [externalSources, setExternalSources] = useState<ExternalMcpSource[]>([]);
  const [inspectMap, setInspectMap] = useState<Record<string, McpInspectResult>>({});
  const [testingName, setTestingName] = useState<string | null>(null);
  const [expandedToolsName, setExpandedToolsName] = useState<string | null>(null);
  const [toolSearch, setToolSearch] = useState("");
  const [confirmDeleteName, setConfirmDeleteName] = useState<string | null>(null);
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
      notify(`Lỗi tải Ecosystem: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const saveMcpForm = async () => {
    if (!mcpForm) return;
    const name = mcpForm.name.trim();
    if (!name) {
      notify("Vui lòng nhập tên MCP server.");
      return;
    }
    const isHttp = mcpForm.transport === "http";
    if (isHttp && !mcpForm.url.trim()) {
      notify("Vui lòng nhập URL cho MCP HTTP.");
      return;
    }
    if (!isHttp && !mcpForm.command.trim()) {
      notify("Vui lòng nhập command cho MCP stdio.");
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
        env: isHttp ? {} : rowsToRecord(mcpForm.envRows),
        headers: isHttp ? rowsToRecord(mcpForm.headerRows) : {},
        policy: mcpForm.policy,
        timeoutSec: Number.isFinite(timeoutNum) && timeoutNum > 0 ? Math.round(timeoutNum) : null,
        managedByHub: true,
      });
      notify(`Đã lưu MCP server '${name}'.`);
      setMcpForm(null);
      await load();
    } catch (e) {
      notify(`Lỗi lưu MCP: ${(e as Error).message}`);
    } finally {
      setSavingMcp(false);
    }
  };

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

  const activeSkillsCount = (skills?.skills ?? []).filter((s) => s.enabled).length;

  return (
    <div className="page-container">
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
                {k === "mcp" ? "MCP Servers" : k === "personalization" ? "Personalization" : "Skills"}
              </button>
            ))}
          </div>
          <button className="btn" onClick={() => void load()}>
            <RefreshCw size={14} /> Làm mới
          </button>
        </div>
      </div>

      {tab === "mcp" && (
        <>
          <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
            <div style={{ fontSize: 13, color: "var(--color-text-secondary)" }}>
              Quản lý MCP trong <span className="mono">~/.codex/config.toml</span> (secret được tự
              động ẩn <span className="mono">••••••</span>).
            </div>
            <div className="row" style={{ gap: 8 }}>
              <button
                className="btn"
                onClick={async () => {
                  try {
                    const res = await hubApi.openMcpConfig();
                    notify(res.message);
                  } catch (e) {
                    notify(`Không mở được config.toml: ${(e as Error).message}`);
                  }
                }}
              >
                <FileCode2 size={14} /> Mở config.toml
              </button>
              <button className="btn primary" onClick={() => setMcpForm(emptyMcpForm())}>
                <Plus size={14} /> Thêm MCP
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
                    ? `Chỉnh sửa MCP Server: ${mcpForm.name}`
                    : "Thêm MCP Server mới"}
                </strong>
                <button className="btn" onClick={() => setMcpForm(null)}>
                  <X size={13} /> Đóng
                </button>
              </div>
              <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
                <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 190 }}>
                  <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                    Tên server (a-z, 0-9, -, _)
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
                    Transport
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
                  <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>Policy</span>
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
                    Timeout (s)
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
                  Bật server
                </label>
              </div>

              {mcpForm.transport === "stdio" ? (
                <>
                  <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
                    <label
                      style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1, minWidth: 200 }}
                    >
                      <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                        Command
                      </span>
                      <input
                        className="input mono"
                        placeholder="npx hoặc node"
                        value={mcpForm.command}
                        onChange={(e) => setMcpForm({ ...mcpForm, command: e.target.value })}
                      />
                    </label>
                    <label
                      style={{ display: "flex", flexDirection: "column", gap: 4, flex: 1, minWidth: 200 }}
                    >
                      <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>
                        Thư mục làm việc (CWD — tùy chọn)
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
                      Args (mỗi dòng 1 tham số — giữ nguyên khoảng trắng bên trong đường dẫn)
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
                        Biến môi trường (Env) — giữ <span className="mono">••••••</span> nếu không
                        muốn đổi secret cũ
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
                        <Plus size={12} /> Thêm biến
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
                    <span style={{ fontSize: 11, color: "var(--color-text-secondary)" }}>URL</span>
                    <input
                      className="input mono"
                      placeholder="https://example.com/mcp"
                      value={mcpForm.url}
                      onChange={(e) => setMcpForm({ ...mcpForm, url: e.target.value })}
                    />
                  </label>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <div className="between">
                      <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                        HTTP Headers — giữ <span className="mono">••••••</span> nếu không muốn đổi
                        token cũ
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
                        <Plus size={12} /> Thêm header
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
                  Hủy
                </button>
                <button
                  className="btn primary"
                  disabled={savingMcp}
                  onClick={() => void saveMcpForm()}
                >
                  <Save size={14} /> {savingMcp ? "Đang lưu..." : "Lưu MCP"}
                </button>
              </div>
            </div>
          )}

          <div className="card table-wrap">
            {servers.length === 0 ? (
              <div style={{ fontSize: 13, color: "var(--color-text-secondary)" }}>
                Chưa có MCP server nào trong <span className="mono">~/.codex/config.toml</span>.
              </div>
            ) : (
              <table className="table">
                <thead>
                  <tr>
                    <th>Server</th>
                    <th>Transport</th>
                    <th>Command / URL</th>
                    <th>Policy</th>
                    <th>Bật</th>
                    <th>Hành động</th>
                  </tr>
                </thead>
                <tbody>
                  {servers.map((s) => {
                    const badge = resolveInspectBadge(s);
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
                          <td className="mono" style={{ maxWidth: 300, wordBreak: "break-all" }}>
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
                                  : `Lỗi: ${badge.error}`}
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
                                  Tools ({details.length})
                                </button>
                              )}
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
                                        ? `MCP '${s.name}' phản hồi tốt (${res.tools.length} tools).`
                                        : `MCP '${s.name}' lỗi: ${res.error}`,
                                    );
                                    await load();
                                  } finally {
                                    setTestingName(null);
                                  }
                                }}
                              >
                                <Play size={12} /> {testingName === s.name ? "Đang test..." : "Test"}
                              </button>
                              <button className="btn" onClick={() => setMcpForm(editMcpForm(s))}>
                                <Pencil size={12} /> Sửa
                              </button>
                              {confirmDeleteName === s.name ? (
                                <>
                                  <button
                                    className="btn danger"
                                    onClick={async () => {
                                      await hubApi.deleteMcp(s.name);
                                      setConfirmDeleteName(null);
                                      notify(`Đã xóa MCP '${s.name}'.`);
                                      await load();
                                    }}
                                  >
                                    Xác nhận
                                  </button>
                                  <button
                                    className="btn"
                                    onClick={() => setConfirmDeleteName(null)}
                                  >
                                    Hủy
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
                        {isExpanded && (
                          <tr>
                            <td
                              colSpan={6}
                              style={{ background: "var(--color-bg-elevated)", padding: 12 }}
                            >
                              <div className="between" style={{ marginBottom: 8, gap: 8 }}>
                                <strong style={{ fontSize: 12 }}>
                                  Danh sách công cụ của <span className="mono">{s.name}</span> (
                                  {filteredTools.length}/{details.length})
                                </strong>
                                <div className="row" style={{ gap: 6 }}>
                                  <Search size={13} />
                                  <input
                                    className="input"
                                    placeholder="Lọc tool..."
                                    value={toolSearch}
                                    onChange={(e) => setToolSearch(e.target.value)}
                                    style={{ width: 200, padding: "4px 8px" }}
                                  />
                                </div>
                              </div>
                              {filteredTools.length === 0 ? (
                                <div style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                                  Không có tool khớp từ khóa.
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
          </div>

          {externalSources.length > 0 && (
            <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <strong>Phát hiện tự động từ ứng dụng khác (1-click Import)</strong>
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
                          notify(`Đã import ${res.data.length} server từ ${src.label}.`);
                          await load();
                        } catch (e) {
                          notify(`Lỗi import từ ${src.label}: ${(e as Error).message}`);
                        }
                      }}
                    >
                      <Download size={13} /> Import tất cả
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
                          <span className="badge ready">Đã có</span>
                        ) : (
                          <button
                            className="btn"
                            onClick={async () => {
                              try {
                                await hubApi.importMcpFromSource(src.sourceId, [sv.name]);
                                notify(`Đã import '${sv.name}' từ ${src.label}.`);
                                await load();
                              } catch (e) {
                                notify(`Lỗi import '${sv.name}': ${(e as Error).message}`);
                              }
                            }}
                          >
                            <Download size={12} /> Import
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
              <strong>Import JSON thủ công (Claude Desktop / Cursor / VS Code)</strong>
              <button className="btn" onClick={() => setShowRawImport((v) => !v)}>
                {showRawImport ? "Ẩn" : "Mở khung JSON"}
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
                        notify(`Đã import ${res.data.length} MCP server.`);
                        await load();
                      } catch (e) {
                        notify(`Lỗi import MCP: ${(e as Error).message}`);
                      }
                    }}
                  >
                    Import JSON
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
              <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Tên hiển thị</span>
              <input
                className="input"
                value={pers.userName}
                onChange={(e) => setPers({ ...pers, userName: e.target.value })}
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 130 }}>
              <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Ngôn ngữ</span>
              <select
                className="select"
                value={pers.preferredLanguage}
                onChange={(e) => setPers({ ...pers, preferredLanguage: e.target.value })}
              >
                <option value="vi">Tiếng Việt</option>
                <option value="en">English</option>
              </select>
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 160 }}>
              <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>Phong cách</span>
              <select
                className="select"
                value={pers.tone}
                onChange={(e) => setPers({ ...pers, tone: e.target.value })}
              >
                <option value="concise">Ngắn gọn</option>
                <option value="direct">Phản biện thẳng thắn</option>
                <option value="detailed">Chi tiết</option>
              </select>
            </label>
          </div>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              Custom Instructions
            </span>
            <textarea
              className="input"
              rows={3}
              value={pers.customInstructions}
              onChange={(e) => setPers({ ...pers, customInstructions: e.target.value })}
            />
          </label>
          <label className="between">
            <span style={{ fontSize: 13 }}>Bật Memory Hint cho Codex &amp; Assistant</span>
            <input
              type="checkbox"
              checked={pers.memoryEnabled}
              onChange={(e) => setPers({ ...pers, memoryEnabled: e.target.checked })}
            />
          </label>
          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              Memory Hint (ngữ cảnh cố định về máy/môi trường của bạn)
            </span>
            <textarea
              className="input"
              rows={3}
              placeholder="Ví dụ: Mac M1 16GB, không có Python, chỉ dùng Node.js và Rust."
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
                notify("Đã lưu Personalization & Memory Hint.");
              }}
            >
              <Save size={14} /> Lưu Personalization
            </button>
          </div>
        </div>
      )}

      {tab === "skills" && skills && (
        <>
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div className="between" style={{ flexWrap: "wrap", gap: 8 }}>
              <div>
                <strong>Skills Directory</strong>{" "}
                <span className="badge ready">
                  {activeSkillsCount}/{skills.skills.length} đang bật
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
                      notify(`Lỗi mở thư mục: ${(e as Error).message}`);
                    }
                  }}
                >
                  <FolderOpen size={13} /> Mở Bundled
                </button>
                <button
                  className="btn primary"
                  onClick={async () => {
                    const res = await hubApi.syncBundledSkills();
                    notify(res.message);
                    await load();
                  }}
                >
                  <RefreshCw size={13} /> Sync Bundled Skills
                </button>
              </div>
            </div>

            {skills.suggestedDirs && skills.suggestedDirs.length > 0 && (
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                  Thư mục skill phát hiện trên máy:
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
                        <span className="badge ready">Đang quét</span>
                      ) : (
                        <button
                          className="btn"
                          onClick={async () => {
                            const next = await hubApi.manageSkillDir("add", d.path);
                            setSkills(next);
                            notify(`Đã gắn thư mục ${d.path}.`);
                          }}
                        >
                          <Plus size={12} /> Gắn nhanh
                        </button>
                      )}
                      <button
                        className="btn"
                        onClick={async () => {
                          try {
                            await hubApi.openSkillDir(d.path);
                          } catch (e) {
                            notify(`Lỗi mở thư mục: ${(e as Error).message}`);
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
                placeholder="Thêm thư mục chứa SKILL.md (hỗ trợ ~/...)..."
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
                  notify("Đã thêm thư mục skills.");
                }}
              >
                <Plus size={13} /> Thêm thư mục
              </button>
            </div>
            {skills.extraDirs.length > 0 && (
              <div className="row" style={{ flexWrap: "wrap", gap: 6 }}>
                {skills.extraDirs.map((dir) => (
                  <span key={dir} className="badge neutral" style={{ gap: 6 }}>
                    <span className="mono">{dir}</span>
                    <button
                      style={{ background: "transparent", border: 0, cursor: "pointer", color: "inherit" }}
                      title="Mở thư mục"
                      onClick={() => void hubApi.openSkillDir(dir)}
                    >
                      <FolderOpen size={11} />
                    </button>
                    <button
                      style={{ background: "transparent", border: 0, cursor: "pointer", color: "inherit" }}
                      title="Gỡ thư mục"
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
                {(["all", "hub", "codex", "custom"] as SkillSourceFilter[]).map((f) => (
                  <button
                    key={f}
                    className={`tab-btn ${skillFilter === f ? "active" : ""}`}
                    onClick={() => setSkillFilter(f)}
                  >
                    {f === "all" ? "Tất cả" : f}
                  </button>
                ))}
              </div>
              <div className="row" style={{ gap: 6 }}>
                <Search size={13} />
                <input
                  className="input"
                  placeholder="Tìm tên hoặc mô tả skill..."
                  value={skillQuery}
                  onChange={(e) => setSkillQuery(e.target.value)}
                  style={{ width: 240 }}
                />
              </div>
            </div>

            <table className="table">
              <thead>
                <tr>
                  <th>Skill</th>
                  <th>Nguồn</th>
                  <th>Mô tả</th>
                  <th>Thư mục</th>
                  <th>Bật</th>
                </tr>
              </thead>
              <tbody>
                {visibleSkills.map((sk) => (
                  <tr key={sk.id}>
                    <td className="mono" style={{ fontWeight: 600 }}>
                      {sk.name}
                    </td>
                    <td>
                      <span className="badge neutral">{sk.source}</span>
                    </td>
                    <td style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                      {sk.description || "—"}
                    </td>
                    <td>
                      <button
                        className="btn"
                        title={sk.path}
                        onClick={async () => {
                          try {
                            await hubApi.openSkillDir(parentDirOf(sk.path));
                          } catch (e) {
                            notify(`Lỗi mở thư mục skill: ${(e as Error).message}`);
                          }
                        }}
                      >
                        <FolderOpen size={12} /> Mở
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
                    <td colSpan={5} style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                      Không có skill phù hợp bộ lọc.
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>

          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div className="between">
              <strong>Xem trước Prompt Turn 1 (`[KỸ NĂNG KHẢ DỤNG]`)</strong>
              <button className="btn" onClick={() => setShowSkillPreview((v) => !v)}>
                {showSkillPreview ? "Thu gọn" : "Hiển thị"}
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
                {skills.promptPreview || "(Chưa có dữ liệu preview)"}
              </pre>
            )}
          </div>
        </>
      )}
    </div>
  );
}
