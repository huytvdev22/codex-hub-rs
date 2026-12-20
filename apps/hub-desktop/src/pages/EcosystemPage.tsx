import { useEffect, useState } from "react";
import { Play, Plus, RefreshCw, Save, Trash2 } from "lucide-react";
import {
  hubApi,
  McpInspectResult,
  McpServer,
  PersonalizationConfig,
  SkillsSnapshot,
} from "../lib/api";

type Tab = "mcp" | "personalization" | "skills";

export function EcosystemPage({ notify }: { notify: (msg: string) => void }) {
  const [tab, setTab] = useState<Tab>("mcp");
  const [servers, setServers] = useState<McpServer[]>([]);
  const [inspectMap, setInspectMap] = useState<Record<string, McpInspectResult>>({});
  const [newName, setNewName] = useState("");
  const [newTransport, setNewTransport] = useState<"stdio" | "http">("stdio");
  const [newCmdOrUrl, setNewCmdOrUrl] = useState("");
  const [newArgs, setNewArgs] = useState("");
  const [importJson, setImportJson] = useState("");

  const [pers, setPers] = useState<PersonalizationConfig>({
    userName: "",
    preferredLanguage: "vi",
    tone: "concise",
    customInstructions: "",
    memoryHint: "",
    memoryEnabled: true,
  });

  const [skills, setSkills] = useState<SkillsSnapshot | null>(null);
  const [extraDirInput, setExtraDirInput] = useState("");

  const load = async () => {
    try {
      const [mRes, pRes, sRes] = await Promise.all([
        hubApi.listMcp().catch(() => ({ data: [] })),
        hubApi.getPersonalization().catch(() => null),
        hubApi.listSkills().catch(() => null),
      ]);
      setServers(mRes.data);
      if (pRes) setPers(pRes);
      if (sRes) setSkills(sRes);
    } catch (e) {
      notify(`Lỗi tải Ecosystem: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const addServer = async () => {
    const name = newName.trim();
    const target = newCmdOrUrl.trim();
    if (!name || !target) return;
    try {
      await hubApi.upsertMcp({
        name,
        enabled: true,
        transport: newTransport,
        command: newTransport === "stdio" ? target : null,
        args:
          newTransport === "stdio"
            ? newArgs
                .split(/\s+/)
                .map((x) => x.trim())
                .filter(Boolean)
            : [],
        url: newTransport === "http" ? target : null,
        env: {},
        headers: {},
        policy: "ask",
        timeoutSec: 10,
        managedByHub: true,
      });
      setNewName("");
      setNewCmdOrUrl("");
      setNewArgs("");
      notify(`Đã lưu MCP server '${name}'.`);
      await load();
    } catch (e) {
      notify(`Lỗi lưu MCP: ${(e as Error).message}`);
    }
  };

  return (
    <div className="page-container">
      <div className="between">
        <div>
          <h1 className="page-title">Ecosystem</h1>
          <p className="page-desc">
            Quản lý MCP Servers (`~/.codex/config.toml`), cá nhân hóa &amp; bộ nhớ gợi ý, và kho
            Skills (`SKILL.md`).
          </p>
        </div>
        <div className="row">
          <div className="tabs">
            {(["mcp", "personalization", "skills"] as Tab[]).map((t) => (
              <button
                key={t}
                className={`tab-btn ${tab === t ? "active" : ""}`}
                onClick={() => setTab(t)}
              >
                {t === "mcp" ? "MCP Servers" : t === "personalization" ? "Personalization" : "Skills"}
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
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <strong>Thêm MCP Server mới</strong>
            <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
              <input
                className="input"
                placeholder="Tên server (vd: docs)"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                style={{ width: 170 }}
              />
              <select
                className="select"
                value={newTransport}
                onChange={(e) => setNewTransport(e.target.value as "stdio" | "http")}
              >
                <option value="stdio">stdio</option>
                <option value="http">http</option>
              </select>
              <input
                className="input"
                placeholder={newTransport === "stdio" ? "command (vd: npx)" : "https://..."}
                value={newCmdOrUrl}
                onChange={(e) => setNewCmdOrUrl(e.target.value)}
                style={{ flex: 1, minWidth: 180 }}
              />
              {newTransport === "stdio" && (
                <input
                  className="input"
                  placeholder="args (cách nhau dấu cách)"
                  value={newArgs}
                  onChange={(e) => setNewArgs(e.target.value)}
                  style={{ flex: 1, minWidth: 180 }}
                />
              )}
              <button className="btn primary" onClick={() => void addServer()}>
                <Plus size={14} /> Thêm MCP
              </button>
            </div>
          </div>

          <div className="card table-wrap">
            {servers.length === 0 ? (
              <div style={{ fontSize: 13, color: "var(--color-text-secondary)" }}>
                Chưa có MCP server nào trong `~/.codex/config.toml`.
              </div>
            ) : (
              <table className="table">
                <thead>
                  <tr>
                    <th>Server</th>
                    <th>Transport</th>
                    <th>Command / URL</th>
                    <th>Policy</th>
                    <th>Trạng thái</th>
                    <th>Hành động</th>
                  </tr>
                </thead>
                <tbody>
                  {servers.map((s) => {
                    const insp = inspectMap[s.name];
                    return (
                      <tr key={s.name}>
                        <td className="mono">{s.name}</td>
                        <td>
                          <span className="badge neutral">{s.transport}</span>
                        </td>
                        <td className="mono" style={{ maxWidth: 280, wordBreak: "break-all" }}>
                          {s.transport === "http"
                            ? s.url
                            : `${s.command ?? ""} ${s.args.join(" ")}`.trim()}
                          {insp && (
                            <div
                              style={{
                                fontSize: 11,
                                color: insp.ok ? "var(--color-accent)" : "var(--color-danger)",
                                marginTop: 2,
                              }}
                            >
                              {insp.ok
                                ? `OK (${insp.latencyMs}ms · ${insp.tools.length} tools)`
                                : `Lỗi: ${insp.error}`}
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
                          <div className="row" style={{ gap: 6 }}>
                            <button
                              className="btn"
                              onClick={async () => {
                                const res = await hubApi.testMcp(s.name);
                                setInspectMap((prev) => ({ ...prev, [s.name]: res }));
                                notify(
                                  res.ok
                                    ? `MCP '${s.name}' phản hồi tốt (${res.tools.length} tools).`
                                    : `MCP '${s.name}' lỗi: ${res.error}`,
                                );
                              }}
                            >
                              <Play size={12} /> Test
                            </button>
                            <button
                              className="btn danger"
                              onClick={async () => {
                                await hubApi.deleteMcp(s.name);
                                notify(`Đã xóa MCP '${s.name}'.`);
                                await load();
                              }}
                            >
                              <Trash2 size={12} />
                            </button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </div>

          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <strong>Import External JSON (Claude Desktop / Cursor / VS Code)</strong>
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
            <span style={{ fontSize: 13 }}>Bật Memory Hint cho Assistant</span>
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
                <strong>Skills Directory</strong>
                <div className="mono" style={{ fontSize: 12, color: "var(--color-text-tertiary)" }}>
                  Bundled: {skills.bundledDir}
                </div>
              </div>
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
            <div className="row" style={{ gap: 8 }}>
              <input
                className="input"
                placeholder="Thêm thư mục chứa SKILL.md..."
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
                    {dir}
                    <button
                      style={{ background: "transparent", border: 0, cursor: "pointer", color: "inherit" }}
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
            <table className="table">
              <thead>
                <tr>
                  <th>Skill</th>
                  <th>Nguồn</th>
                  <th>Mô tả</th>
                  <th>Bật</th>
                </tr>
              </thead>
              <tbody>
                {skills.skills.map((sk) => (
                  <tr key={sk.id}>
                    <td className="mono">{sk.name}</td>
                    <td>
                      <span className="badge neutral">{sk.bundled ? "bundled" : sk.source}</span>
                    </td>
                    <td>{sk.description}</td>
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
              </tbody>
            </table>
          </div>
        </>
      )}
    </div>
  );
}
