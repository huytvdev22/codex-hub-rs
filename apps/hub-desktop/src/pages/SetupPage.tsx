import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Download,
  Eye,
  EyeOff,
  LogIn,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { DetectedBrowser, hubApi, ProfileItem } from "../lib/api";

const PROVIDERS = [
  { id: "gemini", name: "Google Gemini", available: true },
  { id: "chatgpt", name: "ChatGPT Web", available: false },
  { id: "claude", name: "Claude Web", available: false },
  { id: "ai-studio", name: "Google AI Studio", available: false },
  { id: "duck-ai", name: "Duck.ai", available: false },
  { id: "m365-copilot", name: "M365 Copilot", available: false },
];

export function SetupPage({ notify }: { notify: (msg: string) => void }) {
  const [selectedProvider, setSelectedProvider] = useState("gemini");
  const [profiles, setProfiles] = useState<ProfileItem[]>([]);
  const [browsers, setBrowsers] = useState<DetectedBrowser[]>([]);
  const [headedMap, setHeadedMap] = useState<Record<string, boolean>>({});
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [newId, setNewId] = useState("");
  const [newName, setNewName] = useState("");
  const [busy, setBusy] = useState<string | null>(null);

  const load = async () => {
    try {
      const [pRes, bRes] = await Promise.all([hubApi.listProfiles(), hubApi.listBrowsers()]);
      setProfiles(pRes.data);
      setBrowsers(bRes.data);
    } catch (e) {
      notify(`Lỗi nạp dữ liệu: ${(e as Error).message}`);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const visibleProfiles = profiles.filter((p) => p.provider === selectedProvider);

  const runAction = async (key: string, fn: () => Promise<unknown>, okMsg: string) => {
    setBusy(key);
    try {
      await fn();
      notify(okMsg);
      await load();
    } catch (e) {
      notify(`Lỗi: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  };

  const handleAdd = async (e: React.FormEvent) => {
    e.preventDefault();
    const id = newId.trim().toLowerCase();
    if (!id) return;
    await runAction(
      "create",
      () => hubApi.createProfile(selectedProvider, id, newName.trim() || undefined),
      `Đã tạo profile ${selectedProvider}/${id}`,
    );
    setNewId("");
    setNewName("");
  };

  const statusLabel = (p: ProfileItem) => {
    if (p.status === "paused") return "Paused";
    if (p.status === "signed_out") return "Signed out";
    if (p.status === "cooldown") {
      if (p.resetAtMs) {
        const d = new Date(p.resetAtMs);
        return `Cooldown · ${d.getHours().toString().padStart(2, "0")}:${d.getMinutes().toString().padStart(2, "0")}`;
      }
      return "Cooldown";
    }
    return "Ready";
  };

  return (
    <div className="page-container">
      <div className="between">
        <div>
          <h1 className="page-title">Setup & Multi-Profile</h1>
          <p className="page-desc">
            Quản lý phiên trình duyệt cô lập (`--user-data-dir` riêng từng profile) và chế độ chạy kép
            HeadlessNew / Headed.
          </p>
        </div>
        <button className="btn" onClick={() => void load()}>
          <RefreshCw size={14} /> Làm mới
        </button>
      </div>

      {browsers.length === 0 && (
        <div className="banner-warn">
          <div className="row">
            <AlertTriangle size={16} />
            <span>
              Chưa tìm thấy Chrome / Edge / Brave / Chromium trên máy. Tải Chrome for Testing portable
              vào `~/.codex-hub/browser/`.
            </span>
          </div>
          <button
            className="btn primary"
            disabled={busy === "install-browser"}
            onClick={() =>
              void runAction(
                "install-browser",
                () => hubApi.installBrowser(),
                "Đã cài đặt Chrome for Testing thành công!",
              )
            }
          >
            <Download size={14} /> {busy === "install-browser" ? "Đang tải..." : "Tải Chrome for Testing"}
          </button>
        </div>
      )}

      <div className="split-setup">
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ fontSize: 11, color: "var(--color-text-tertiary)", padding: "0 8px 6px" }}>
            PROVIDERS
          </div>
          {PROVIDERS.map((prov) => {
            const count = profiles.filter((p) => p.provider === prov.id && !p.disabled).length;
            return (
              <button
                key={prov.id}
                className={`provider-row ${selectedProvider === prov.id ? "active" : ""}`}
                disabled={!prov.available}
                onClick={() => setSelectedProvider(prov.id)}
              >
                <span>{prov.name}</span>
                <span className={`badge ${prov.available ? (count > 0 ? "ready" : "neutral") : "neutral"}`}>
                  {prov.available ? `${count} ready` : "Chặng 5"}
                </span>
              </button>
            );
          })}
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          <form className="card row" onSubmit={(e) => void handleAdd(e)}>
            <input
              className="input"
              placeholder="profile_id (vd: work)"
              value={newId}
              onChange={(e) => setNewId(e.target.value)}
              style={{ width: 170 }}
            />
            <input
              className="input"
              placeholder="Tên hiển thị (tùy chọn)"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              style={{ flex: 1, minWidth: 160 }}
            />
            <button className="btn primary" type="submit" disabled={!newId.trim() || busy === "create"}>
              <Plus size={14} /> Thêm profile
            </button>
          </form>

          {visibleProfiles.length === 0 ? (
            <div className="card" style={{ color: "var(--color-text-secondary)" }}>
              Chưa có profile nào cho {selectedProvider}. Hãy tạo profile ở trên rồi bấm{" "}
              <strong>Sign in</strong>.
            </div>
          ) : (
            <div className="profiles-grid">
              {visibleProfiles.map((p) => {
                const key = `${p.provider}/${p.id}`;
                const isHeaded = Boolean(headedMap[key]);
                return (
                  <div key={key} className="profile-card">
                    <div className="between">
                      <div>
                        <div style={{ fontWeight: 600 }}>{p.displayName}</div>
                        <div className="mono" style={{ color: "var(--color-text-tertiary)" }}>
                          {key}
                        </div>
                      </div>
                      <span className={`badge ${p.status}`}>{statusLabel(p)}</span>
                    </div>

                    <div className="row">
                      <button
                        className="btn primary"
                        disabled={busy === `login:${key}`}
                        onClick={() =>
                          void runAction(
                            `login:${key}`,
                            () => hubApi.loginProfile(p.provider, p.id),
                            `Đã mở Chrome đăng nhập cho ${key}`,
                          )
                        }
                      >
                        <LogIn size={13} /> Sign in
                      </button>

                      <button
                        className="btn"
                        disabled={busy === `mode:${key}`}
                        onClick={() => {
                          const nextMode = isHeaded ? "headless-new" : "headed";
                          void runAction(
                            `mode:${key}`,
                            async () => {
                              await hubApi.setWindowMode(p.provider, p.id, nextMode);
                              setHeadedMap((m) => ({ ...m, [key]: nextMode === "headed" }));
                            },
                            `Đã chuyển ${key} sang ${nextMode}`,
                          );
                        }}
                      >
                        {isHeaded ? <EyeOff size={13} /> : <Eye size={13} />}
                        {isHeaded ? "Hide Browser" : "Show Browser"}
                      </button>

                      <button
                        className="btn"
                        disabled={busy === `fetch:${key}`}
                        onClick={() =>
                          void runAction(
                            `fetch:${key}`,
                            () => hubApi.refreshModels(p.provider, p.id),
                            `Đã quét danh sách model cho ${key}`,
                          )
                        }
                      >
                        <RefreshCw size={13} /> Fetch Models
                      </button>

                      <button
                        className="btn"
                        disabled={busy === `toggle:${key}`}
                        onClick={() =>
                          void runAction(
                            `toggle:${key}`,
                            () =>
                              p.disabled
                                ? hubApi.resumeProfile(p.provider, p.id)
                                : hubApi.pauseProfile(p.provider, p.id),
                            p.disabled ? `Đã kích hoạt ${key}` : `Đã tạm dừng ${key}`,
                          )
                        }
                      >
                        {p.disabled ? <Play size={13} /> : <Pause size={13} />}
                        {p.disabled ? "Resume" : "Pause"}
                      </button>

                      {confirmDelete === key ? (
                        <button
                          className="btn danger"
                          disabled={busy === `del:${key}`}
                          onClick={() => {
                            setConfirmDelete(null);
                            void runAction(
                              `del:${key}`,
                              () => hubApi.deleteProfile(p.provider, p.id),
                              `Đã xóa sạch ${key}`,
                            );
                          }}
                        >
                          <Trash2 size={13} /> Xác nhận xóa
                        </button>
                      ) : (
                        <button className="btn" onClick={() => setConfirmDelete(key)}>
                          <Trash2 size={13} /> Delete
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
