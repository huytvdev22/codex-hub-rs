import { useCallback, useEffect, useMemo, useState } from "react";
import {
  ArrowRight,
  Plus,
  Save,
  Trash2,
} from "lucide-react";
import { AgentIcon, AgentIconPicker } from "./AgentIcon";
import {
  AgentProfileItem,
  hubApi,
  McpServer,
  ModelItem,
  SkillsSnapshot,
  SystemMcpServer,
  UpsertAgentPayload,
} from "../lib/api";

function SwitchControl({
  checked,
  onChange,
  label,
  disabled,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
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

export function AssistantAgentsTab({
  agents,
  models,
  defaultModel,
  isVi,
  onAgentsChanged,
  onOpenAgentMemory,
  notify,
}: {
  agents: AgentProfileItem[];
  models: ModelItem[];
  defaultModel: string;
  isVi: boolean;
  onAgentsChanged: () => Promise<void>;
  onOpenAgentMemory: (agentId: string) => void;
  notify: (msg: string) => void;
}) {
  const [selectedId, setSelectedId] = useState<string>(
    () => agents.find((a) => a.isDefault)?.id ?? agents[0]?.id ?? "",
  );
  const [isCreating, setIsCreating] = useState(false);
  const [draft, setDraft] = useState<UpsertAgentPayload>({
    name: "",
    icon: "bot",
    handle: "",
    description: "",
    instructions: "",
    defaultModel: null,
    defaultReasoningEffort: null,
    allowExec: false,
    allowDelegate: false,
    enabledSkills: null,
    enabledMcps: null,
    isDefault: false,
    telegramDefault: false,
  });
  const [saving, setSaving] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [skillsSnap, setSkillsSnap] = useState<SkillsSnapshot | null>(null);
  const [sysMcps, setSysMcps] = useState<SystemMcpServer[]>([]);
  const [extMcps, setExtMcps] = useState<McpServer[]>([]);

  useEffect(() => {
    void Promise.all([
      hubApi.listSkills().catch(() => null),
      hubApi.listSystemMcp().catch(() => ({ data: [] })),
      hubApi.listMcp().catch(() => ({ data: [] })),
    ]).then(([sk, sm, em]) => {
      if (sk) setSkillsSnap(sk);
      setSysMcps(sm.data);
      setExtMcps(em.data);
    });
  }, []);

  const selectedAgent = useMemo(
    () => (isCreating ? null : agents.find((a) => a.id === selectedId) ?? agents[0] ?? null),
    [agents, isCreating, selectedId],
  );

  const syncDraftFromAgent = useCallback((ag: AgentProfileItem) => {
    setDraft({
      id: ag.id,
      name: ag.name,
      icon: ag.icon,
      handle: ag.handle,
      description: ag.description,
      instructions: ag.instructions,
      defaultModel: ag.defaultModel ?? null,
      defaultReasoningEffort: ag.defaultReasoningEffort ?? null,
      allowExec: ag.allowExec,
      allowDelegate: ag.allowDelegate,
      enabledSkills: ag.enabledSkills ? [...ag.enabledSkills] : null,
      enabledMcps: ag.enabledMcps ? [...ag.enabledMcps] : null,
      isDefault: ag.isDefault,
      telegramDefault: ag.telegramDefault,
    });
    setConfirmDelete(false);
  }, []);

  useEffect(() => {
    if (!isCreating && selectedAgent) {
      syncDraftFromAgent(selectedAgent);
    }
  }, [isCreating, selectedAgent, syncDraftFromAgent]);

  const modelOptions = useMemo(() => {
    const map = new Map<string, string>();
    for (const m of models) {
      if (m.enabled) map.set(m.id, `${m.display_name} (${m.id})`);
    }
    if (defaultModel && !map.has(defaultModel)) map.set(defaultModel, defaultModel);
    return Array.from(map.entries()).map(([id, label]) => ({ id, label }));
  }, [models, defaultModel]);

  const allSkillItems = useMemo(
    () => (skillsSnap?.skills ?? []).filter((s) => s.enabled),
    [skillsSnap],
  );

  const allMcpItems = useMemo(() => {
    const out: Array<{ id: string; label: string; kind: "system" | "external" }> = [];
    for (const s of sysMcps) {
      out.push({ id: s.id, label: `${s.id} (${s.name})`, kind: "system" });
    }
    for (const e of extMcps) {
      if (e.enabled) {
        out.push({ id: e.name, label: e.name, kind: "external" });
      }
    }
    return out;
  }, [sysMcps, extMcps]);

  const isDirty = useMemo(() => {
    if (isCreating) return Boolean(draft.name.trim());
    if (!selectedAgent) return false;
    const normList = (arr?: string[] | null) =>
      arr ? [...arr].sort().join("|") : "__ALL__";
    return (
      draft.name.trim() !== selectedAgent.name ||
      (draft.icon || "").trim() !== selectedAgent.icon ||
      (draft.handle || "").trim() !== selectedAgent.handle ||
      (draft.description || "").trim() !== selectedAgent.description ||
      (draft.instructions || "").trim() !== selectedAgent.instructions ||
      (draft.defaultModel || null) !== (selectedAgent.defaultModel ?? null) ||
      (draft.defaultReasoningEffort || null) !==
        (selectedAgent.defaultReasoningEffort ?? null) ||
      Boolean(draft.allowExec) !== selectedAgent.allowExec ||
      Boolean(draft.allowDelegate) !== selectedAgent.allowDelegate ||
      Boolean(draft.isDefault) !== selectedAgent.isDefault ||
      Boolean(draft.telegramDefault) !== selectedAgent.telegramDefault ||
      normList(draft.enabledSkills) !== normList(selectedAgent.enabledSkills) ||
      normList(draft.enabledMcps) !== normList(selectedAgent.enabledMcps)
    );
  }, [draft, isCreating, selectedAgent]);

  const startCreateNew = () => {
    const idx = agents.length + 1;
    setIsCreating(true);
    setConfirmDelete(false);
    setDraft({
      id: null,
      name: isVi ? `Chuyên gia #${idx}` : `Specialist #${idx}`,
      icon: "bot",
      handle: `@chuyengia${idx}`,
      description: "",
      instructions: "",
      defaultModel: null,
      defaultReasoningEffort: null,
      allowExec: false,
      allowDelegate: false,
      enabledSkills: ["codex-hub-guide"],
      enabledMcps: ["hub_web", "hub_self"],
      isDefault: false,
      telegramDefault: false,
    });
  };

  const handleSave = async () => {
    if (!draft.name.trim()) {
      notify(isVi ? "Tên chuyên gia không được để trống." : "Specialist name is required.");
      return;
    }
    setSaving(true);
    try {
      const payload: UpsertAgentPayload = {
        ...draft,
        name: draft.name.trim(),
        icon: draft.icon?.trim() || "bot",
        handle: draft.handle?.trim() || null,
        description: draft.description?.trim() || "",
        instructions: draft.instructions?.trim() || "",
        defaultModel: draft.defaultModel?.trim() || null,
        defaultReasoningEffort: draft.defaultReasoningEffort?.trim() || null,
      };
      const saved =
        isCreating || !selectedAgent
          ? await hubApi.createAssistantAgent(payload)
          : await hubApi.updateAssistantAgent(selectedAgent.id, payload);
      setIsCreating(false);
      setSelectedId(saved.id);
      await onAgentsChanged();
      notify(
        isVi
          ? `Đã lưu cấu hình chuyên gia ${saved.name}.`
          : `Saved specialist ${saved.name}.`,
      );
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async () => {
    if (!selectedAgent) return;
    if (!confirmDelete) {
      setConfirmDelete(true);
      return;
    }
    try {
      await hubApi.deleteAssistantAgent(selectedAgent.id);
      setConfirmDelete(false);
      await onAgentsChanged();
      const nextFallback = agents.find((a) => a.id !== selectedAgent.id);
      setSelectedId(nextFallback?.id ?? "");
      notify(
        isVi
          ? `Đã xóa chuyên gia ${selectedAgent.name}.`
          : `Removed specialist ${selectedAgent.name}.`,
      );
    } catch (e) {
      notify((e as Error).message);
    }
  };

  const toggleSkillInAllowlist = (skillName: string) => {
    setDraft((prev) => {
      const cur = prev.enabledSkills ?? allSkillItems.map((s) => s.name);
      const exists = cur.some((x) => x.toLowerCase() === skillName.toLowerCase());
      const next = exists
        ? cur.filter((x) => x.toLowerCase() !== skillName.toLowerCase())
        : [...cur, skillName];
      return { ...prev, enabledSkills: next };
    });
  };

  const toggleMcpInAllowlist = (mcpId: string) => {
    setDraft((prev) => {
      const cur = prev.enabledMcps ?? allMcpItems.map((m) => m.id);
      const exists = cur.some((x) => x.toLowerCase() === mcpId.toLowerCase());
      const next = exists
        ? cur.filter((x) => x.toLowerCase() !== mcpId.toLowerCase())
        : [...cur, mcpId];
      return { ...prev, enabledMcps: next };
    });
  };

  return (
    <div className="specialist-manager-grid">
      {/* Cột trái: Danh sách Đội ngũ Chuyên gia */}
      <div className="specialist-roster-col">
        <div className="between" style={{ marginBottom: 8 }}>
          <span className="specialist-col-label">
            {isVi ? "ĐỘI NGŨ CHUYÊN GIA" : "SPECIALIST ROSTER"}
          </span>
          <button
            type="button"
            className="btn primary"
            style={{ height: 28, fontSize: 12, padding: "0 10px" }}
            onClick={startCreateNew}
          >
            <Plus size={13} /> {isVi ? "Tạo mới" : "New"}
          </button>
        </div>

        <div className="specialist-roster-list">
          {agents.map((ag) => {
            const active = !isCreating && selectedAgent?.id === ag.id;
            return (
              <button
                key={ag.id}
                type="button"
                className={`specialist-roster-card ${active ? "active" : ""}`}
                onClick={() => {
                  setIsCreating(false);
                  setSelectedId(ag.id);
                }}
              >
                <div className="between" style={{ gap: 8, width: "100%" }}>
                  <div className="row" style={{ gap: 7, minWidth: 0 }}>
                    <AgentIcon icon={ag.icon} size={14} />
                    <strong className="truncate" style={{ fontSize: 13 }}>
                      {ag.name}
                    </strong>
                    <span className="mono" style={{ fontSize: 11, color: "var(--text-tertiary)" }}>
                      {ag.handle}
                    </span>
                  </div>
                  <div className="row" style={{ gap: 4, flexShrink: 0 }}>
                    {ag.isDefault && (
                      <span className="badge ready" style={{ fontSize: 10 }}>
                        {isVi ? "Mặc định" : "Default"}
                      </span>
                    )}
                    {ag.telegramDefault && (
                      <span className="badge neutral" style={{ fontSize: 10 }}>
                        TG
                      </span>
                    )}
                  </div>
                </div>
                {ag.description && (
                  <div className="specialist-roster-desc">{ag.description}</div>
                )}
              </button>
            );
          })}
        </div>
      </div>

      {/* Cột phải: Trình chỉnh sửa phẳng theo chuẩn Settings */}
      <div className="specialist-editor-col">
        <div className="between" style={{ flexWrap: "wrap", gap: 10, paddingBottom: 12, borderBottom: "1px solid var(--border)" }}>
          <div className="row" style={{ gap: 10 }}>
            <AgentIcon icon={draft.icon || "bot"} size={20} />
            <div>
              <div style={{ fontSize: 15, fontWeight: 600 }}>
                {isCreating
                  ? isVi
                    ? "Tạo Chuyên gia mới"
                    : "Create New Specialist"
                  : draft.name || selectedAgent?.name}
              </div>
              <div className="mono" style={{ fontSize: 11.5, color: "var(--text-tertiary)" }}>
                {selectedAgent && !isCreating
                  ? selectedAgent.useRootMemory
                    ? "~/.codex-hub/memory/"
                    : `~/.codex-hub/agents/${selectedAgent.id}/memory/`
                  : isVi
                    ? "Sẽ khởi tạo thư mục bộ nhớ riêng tự động"
                    : "Isolated memory folder will be created automatically"}
              </div>
            </div>
          </div>

          <div className="row" style={{ gap: 8 }}>
            {!isCreating && selectedAgent && (
              <button
                type="button"
                className="btn"
                style={{ height: 30, fontSize: 12 }}
                onClick={() => onOpenAgentMemory(selectedAgent.id)}
              >
                <span>{isVi ? "Mở bộ nhớ riêng" : "Open memory"}</span>
                <ArrowRight size={13} />
              </button>
            )}
            {!isCreating && selectedAgent && agents.length > 1 && (
                <button
                  type="button"
                  className="btn danger"
                  style={{ height: 30, fontSize: 12 }}
                  onClick={() => void handleDelete()}
                >
                  <Trash2 size={13} />
                  <span>
                    {confirmDelete
                      ? isVi
                        ? "Bấm lại để xóa"
                        : "Confirm delete"
                      : isVi
                        ? "Xóa"
                        : "Delete"}
                  </span>
                </button>
              )}
            <button
              type="button"
              className="btn primary"
              style={{ height: 30, fontSize: 12.5 }}
              disabled={saving || !isDirty}
              onClick={() => void handleSave()}
            >
              <Save size={13} />
              <span>{saving ? (isVi ? "Đang lưu..." : "Saving...") : isVi ? "Lưu thay đổi" : "Save"}</span>
            </button>
          </div>
        </div>

        <div className="specialist-form-grid">
          <label className="cron-field">
            <span>{isVi ? "Biểu tượng & Tên chuyên gia" : "Icon & Name"}</span>
            <div className="row" style={{ gap: 6 }}>
              <AgentIconPicker
                value={draft.icon ?? "bot"}
                onChange={(next) => setDraft((d) => ({ ...d, icon: next }))}
                isVi={isVi}
              />
              <input
                className="input"
                style={{ flex: 1 }}
                value={draft.name}
                placeholder={isVi ? "Ví dụ: Kỹ sư Rust" : "e.g. Rust Architect"}
                onChange={(e) => setDraft((d) => ({ ...d, name: e.target.value }))}
              />
            </div>
          </label>

          <label className="cron-field">
            <span>{isVi ? "Mã gọi nhanh (@handle / Telegram /use)" : "Quick Handle (@handle)"}</span>
            <input
              className="input mono"
              placeholder="@kysu"
              value={draft.handle ?? ""}
              onChange={(e) => setDraft((d) => ({ ...d, handle: e.target.value }))}
            />
          </label>

          <label className="cron-field">
            <span>{isVi ? "Model mặc định riêng" : "Default Model"}</span>
            <select
              className="select"
              value={draft.defaultModel ?? ""}
              onChange={(e) =>
                setDraft((d) => ({ ...d, defaultModel: e.target.value || null }))
              }
            >
              <option value="">
                {isVi ? `Theo mặc định chung (${defaultModel})` : `System default (${defaultModel})`}
              </option>
              {modelOptions.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label}
                </option>
              ))}
            </select>
          </label>

          <label className="cron-field">
            <span>{isVi ? "Mức suy luận mặc định" : "Default Thinking"}</span>
            <select
              className="select"
              value={draft.defaultReasoningEffort ?? ""}
              onChange={(e) =>
                setDraft((d) => ({ ...d, defaultReasoningEffort: e.target.value || null }))
              }
            >
              <option value="">{isVi ? "Tự động theo model" : "Model default"}</option>
              <option value="low">Low</option>
              <option value="medium">Medium</option>
              <option value="high">High</option>
              <option value="xhigh">Extra High</option>
            </select>
          </label>
        </div>

        <label className="cron-field">
          <span>{isVi ? "Mô tả ngắn (hiển thị trong danh sách & ask_agent)" : "Short Description"}</span>
          <input
            className="input"
            value={draft.description ?? ""}
            placeholder={
              isVi
                ? "Ví dụ: Kiến trúc sư phần mềm chuyên Rust, Tauri v2 và tối ưu hiệu năng."
                : "Short summary of specialty..."
            }
            onChange={(e) => setDraft((d) => ({ ...d, description: e.target.value }))}
          />
        </label>

        <label className="cron-field">
          <span>
            {isVi
              ? "Bản sắc, Chuyên môn & Quy chuẩn đầu ra (Instructions riêng)"
              : "Specialist Instructions & Standards"}
          </span>
          <textarea
            className="input"
            rows={4}
            style={{ height: "auto", padding: 10, lineHeight: 1.5 }}
            value={draft.instructions ?? ""}
            placeholder={
              isVi
                ? "Quy định cách tư duy, phản biện và tiêu chuẩn chất lượng riêng của chuyên gia này..."
                : "Define reasoning rules and output quality standards..."
            }
            onChange={(e) => setDraft((d) => ({ ...d, instructions: e.target.value }))}
          />
        </label>

        <div className="settings-section" style={{ marginTop: 4 }}>
          <div className="settings-row">
            <div className="settings-row-info">
              <div className="settings-row-title">
                {isVi
                  ? "Cho phép chạy lệnh & sửa tệp (exec_command / apply_patch)"
                  : "Allow shell commands & file patching"}
              </div>
              <div className="settings-row-desc">
                {isVi
                  ? "Tắt trên chuyên gia nội dung/nghiên cứu để ẩn toàn bộ schema công cụ shell khỏi prompt Turn 1."
                  : "Disable for content/research specialists to keep Turn 1 prompt lean."}
              </div>
            </div>
            <SwitchControl
              checked={Boolean(draft.allowExec)}
              onChange={(next) => setDraft((d) => ({ ...d, allowExec: next }))}
              label="allowExec"
            />
          </div>

          <div className="settings-row">
            <div className="settings-row-info">
              <div className="settings-row-title">
                {isVi
                  ? "Cho phép ủy quyền sang Chuyên gia khác (ask_agent)"
                  : "Allow delegating sub-tasks (ask_agent)"}
              </div>
              <div className="settings-row-desc">
                {isVi
                  ? "Chuyên gia này có thể nhờ đồng nghiệp đúng nghề xử lý phần việc phụ trên profile trình duyệt rảnh."
                  : "Can ask peer specialists to run sub-tasks on an idle browser profile."}
              </div>
            </div>
            <SwitchControl
              checked={Boolean(draft.allowDelegate)}
              onChange={(next) => setDraft((d) => ({ ...d, allowDelegate: next }))}
              label="allowDelegate"
            />
          </div>

          <div className="settings-row">
            <div className="settings-row-info">
              <div className="settings-row-title">
                {isVi ? "Đặt làm Chuyên gia mặc định trên Desktop" : "Default Desktop Specialist"}
              </div>
              <div className="settings-row-desc">
                {isVi
                  ? "Được chọn sẵn khi mở cuộc trò chuyện mới không gắn dự án."
                  : "Pre-selected for new standalone Desktop chats."}
              </div>
            </div>
            <SwitchControl
              checked={Boolean(draft.isDefault)}
              onChange={(next) => setDraft((d) => ({ ...d, isDefault: next }))}
              label="isDefault"
            />
          </div>

          <div className="settings-row">
            <div className="settings-row-info">
              <div className="settings-row-title">
                {isVi ? "Đặt làm cổng chính trên Telegram" : "Default Telegram Specialist"}
              </div>
              <div className="settings-row-desc">
                {isVi
                  ? "Phụ trách tin nhắn Telegram mặc định khi chưa gõ /use <handle>."
                  : "Handles Telegram messages unless switched via /use <handle>."}
              </div>
            </div>
            <SwitchControl
              checked={Boolean(draft.telegramDefault)}
              onChange={(next) => setDraft((d) => ({ ...d, telegramDefault: next }))}
              label="telegramDefault"
            />
          </div>
        </div>

        {/* Cô lập Skills & MCP */}
        <div className="specialist-scopes-grid">
          <div className="specialist-scope-box">
            {(() => {
              const matchedSkillCount =
                draft.enabledSkills === null
                  ? allSkillItems.length
                  : allSkillItems.filter((sk) =>
                      draft.enabledSkills?.some(
                        (x) => x.toLowerCase() === sk.name.toLowerCase(),
                      ),
                    ).length;
              const missingSkillNames =
                draft.enabledSkills == null
                  ? []
                  : draft.enabledSkills.filter(
                      (name) =>
                        !allSkillItems.some(
                          (sk) => sk.name.toLowerCase() === name.toLowerCase(),
                        ),
                    );
              return (
                <>
                  <div className="between" style={{ marginBottom: 8, gap: 8 }}>
                    <span
                      className="specialist-col-label truncate"
                      style={{ minWidth: 0 }}
                    >
                      {isVi ? "KỸ NĂNG (SKILLS)" : "SCOPED SKILLS"}
                    </span>
                    <div
                      className="row"
                      style={{ gap: 6, fontSize: 11.5, flexShrink: 0, flexWrap: "nowrap" }}
                    >
                      <span style={{ color: "var(--text-tertiary)" }}>
                        {draft.enabledSkills === null
                          ? isVi
                            ? "Tất cả đang bật"
                            : "All enabled"
                          : `${matchedSkillCount}/${allSkillItems.length}`}
                      </span>
                      {missingSkillNames.length > 0 && (
                        <span
                          className="badge warning"
                          style={{ fontSize: 10 }}
                          title={
                            isVi
                              ? `${missingSkillNames.length} skill trong cấu hình không tồn tại trên máy`
                              : `${missingSkillNames.length} configured skill(s) not found on this machine`
                          }
                        >
                          +{missingSkillNames.length}
                        </span>
                      )}
                      <SwitchControl
                        checked={draft.enabledSkills !== null}
                        onChange={(custom) =>
                          setDraft((d) => ({
                            ...d,
                            enabledSkills: custom
                              ? allSkillItems.map((s) => s.name)
                              : null,
                          }))
                        }
                        label={isVi ? "Giới hạn Skills riêng" : "Custom skills allowlist"}
                      />
                    </div>
                  </div>
                  {draft.enabledSkills === null ? (
                    <div style={{ fontSize: 12, color: "var(--text-tertiary)" }}>
                      {isVi
                        ? "Đang kế thừa toàn bộ Skills bật toàn cục. Gạt công tắc để chỉ nạp các skill đúng nghề."
                        : "Inheriting all globally enabled skills. Toggle to restrict."}
                    </div>
                  ) : (
                    <div className="specialist-scope-items">
                      {allSkillItems.map((sk) => {
                        const checked = Boolean(
                          draft.enabledSkills?.some(
                            (x) => x.toLowerCase() === sk.name.toLowerCase(),
                          ),
                        );
                        return (
                          <div key={sk.id} className="specialist-scope-row">
                            <span className="mono truncate" title={sk.description}>
                              {sk.name}
                            </span>
                            <SwitchControl
                              checked={checked}
                              onChange={() => toggleSkillInAllowlist(sk.name)}
                              label={sk.name}
                            />
                          </div>
                        );
                      })}
                      {missingSkillNames.map((name) => (
                        <div key={`missing-${name}`} className="specialist-scope-row">
                          <span
                            className="row"
                            style={{ gap: 6, minWidth: 0, flexWrap: "nowrap" }}
                          >
                            <span
                              className="mono truncate"
                              style={{ color: "var(--text-tertiary)" }}
                              title={name}
                            >
                              {name}
                            </span>
                            <span
                              className="badge warning"
                              style={{ fontSize: 9.5, flexShrink: 0 }}
                            >
                              {isVi ? "Không có trên máy" : "Not installed"}
                            </span>
                          </span>
                          <SwitchControl
                            checked={true}
                            onChange={() => toggleSkillInAllowlist(name)}
                            label={name}
                          />
                        </div>
                      ))}
                    </div>
                  )}
                </>
              );
            })()}
          </div>

          <div className="specialist-scope-box">
            <div className="between" style={{ marginBottom: 8 }}>
              <span className="specialist-col-label">
                {isVi ? "CÔNG CỤ MCP ĐƯỢC NẠP" : "SCOPED MCP SERVERS"}
              </span>
              <div className="row" style={{ gap: 6, fontSize: 11.5 }}>
                <span style={{ color: "var(--text-tertiary)" }}>
                  {draft.enabledMcps === null
                    ? isVi
                      ? "Tất cả đang bật"
                      : "All enabled"
                    : `${draft.enabledMcps?.length ?? 0}/${allMcpItems.length}`}
                </span>
                <SwitchControl
                  checked={draft.enabledMcps !== null}
                  onChange={(custom) =>
                    setDraft((d) => ({
                      ...d,
                      enabledMcps: custom ? allMcpItems.map((m) => m.id) : null,
                    }))
                  }
                  label={isVi ? "Giới hạn MCP riêng" : "Custom MCP allowlist"}
                />
              </div>
            </div>
            {draft.enabledMcps === null ? (
              <div style={{ fontSize: 12, color: "var(--text-tertiary)" }}>
                {isVi
                  ? "Đang kế thừa mọi System MCP & External MCP đang bật. Gạt công tắc để cô lập."
                  : "Inheriting all enabled System & External MCPs. Toggle to restrict."}
              </div>
            ) : (
              <div className="specialist-scope-items">
                {allMcpItems.map((m) => {
                  const checked = Boolean(
                    draft.enabledMcps?.some(
                      (x) => x.toLowerCase() === m.id.toLowerCase(),
                    ),
                  );
                  return (
                    <div key={m.id} className="specialist-scope-row">
                      <span className="mono truncate">{m.label}</span>
                      <SwitchControl
                        checked={checked}
                        onChange={() => toggleMcpInAllowlist(m.id)}
                        label={m.id}
                      />
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
