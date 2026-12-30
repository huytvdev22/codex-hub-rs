import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Archive,
  Eye,
  FolderOpen,
  MessageSquare,
  Pencil,
  Plus,
  Save,
  Search,
  SlidersHorizontal,
  StickyNote,
  Trash2,
  UserRound,
  Wrench,
  X,
} from "lucide-react";
import { AgentIcon, AgentIconPicker } from "../components/AgentIcon";
import { MarkdownView } from "../components/MarkdownView";
import {
  AgentProfileItem,
  AssistantMemoryFiles,
  hubApi,
  McpServer,
  MemorySearchHitItem,
  ModelItem,
  SkillsSnapshot,
  SystemMcpServer,
  UpsertAgentPayload,
} from "../lib/api";
import { useI18n } from "../lib/i18n";
import type { SettingsSectionId } from "./SettingsPage";

export interface AgentsDeepLink {
  agentId?: string;
  subTab?: "equip" | "profile" | "memory";
  sharedProfile?: boolean;
}

type DetailSubTab = "equip" | "profile" | "memory";
type SkillSourceFilter = "all" | "selected" | "builtin" | "personal" | "project";
type McpSourceFilter = "all" | "selected" | "system" | "external";
type MemoryFileTab = "profile" | "preferences" | "notes" | "archive";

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

function countLines(text: string): number {
  const trimmed = text.trim();
  if (!trimmed) return 0;
  return text.split(/\r?\n/).length;
}

function countWords(text: string): number {
  const trimmed = text.trim();
  if (!trimmed) return 0;
  return trimmed.split(/\s+/).length;
}

function classifySkillSource(source: string, bundled: boolean): "builtin" | "personal" | "project" {
  if (bundled) return "builtin";
  const lower = source.toLowerCase();
  if (lower.includes("project") || lower.includes(".agents") || lower.includes(".agent") || lower.includes(".claude")) {
    return "project";
  }
  return "personal";
}

function skillSourceLabel(kind: "builtin" | "personal" | "project", isVi: boolean): string {
  if (kind === "builtin") return "Built-in";
  if (kind === "project") return isVi ? "Dự án" : "Project";
  return isVi ? "Cá nhân" : "Personal";
}

function normalizeAllowlistForCompare(list?: string[] | null): string {
  if (list == null) return "__ALL__";
  if (list.length === 0) return "__NONE__";
  return list
    .map((x) => x.trim().toLowerCase())
    .filter(Boolean)
    .sort()
    .join("|");
}

function formatSkillBudgetBadge(
  count: number,
  isVi: boolean,
): { cls: "ready" | "warning" | "neutral"; text: string } {
  if (count === 0) {
    return {
      cls: "neutral",
      text: isVi ? "0 skill · Siêu gọn" : "0 skills · Minimal",
    };
  }
  if (count <= 8) {
    return {
      cls: "ready",
      text: isVi
        ? `${count} skill · Gọn · Kèm mô tả ngắn`
        : `${count} skill${count > 1 ? "s" : ""} · Compact`,
    };
  }
  return {
    cls: "warning",
    text: isVi
      ? `${count} skill · Rút gọn +${count - 8} skill`
      : `${count} skills · Trimmed +${count - 8}`,
  };
}

export function AgentsPage({
  deepLink,
  onConsumeDeepLink,
  onOpenChatWithAgent,
  onOpenSettings,
  notify,
}: {
  deepLink?: AgentsDeepLink | null;
  onConsumeDeepLink?: () => void;
  onOpenChatWithAgent: (agentId: string) => void;
  onOpenSettings: (section: SettingsSectionId) => void;
  notify: (msg: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";

  // Danh mục hệ thống
  const [agents, setAgents] = useState<AgentProfileItem[]>([]);
  const [models, setModels] = useState<ModelItem[]>([]);
  const [defaultModel, setDefaultModel] = useState("gemini/auto");
  const [skillsSnap, setSkillsSnap] = useState<SkillsSnapshot | null>(null);
  const [sysMcps, setSysMcps] = useState<SystemMcpServer[]>([]);
  const [extMcps, setExtMcps] = useState<McpServer[]>([]);
  const [loading, setLoading] = useState(true);

  // Điều hướng Master–Detail
  const [rosterQuery, setRosterQuery] = useState("");
  const [selectedView, setSelectedView] = useState<"shared" | "agent">("agent");
  const [selectedAgentId, setSelectedAgentId] = useState<string>("");
  const [isCreating, setIsCreating] = useState(false);
  const [subTab, setSubTab] = useState<DetailSubTab>("equip");

  // Bản nháp chỉnh sửa chuyên gia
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
  const [savingAgent, setSavingAgent] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);

  // Bộ lọc Skills & MCP
  const [skillQuery, setSkillQuery] = useState("");
  const [skillSourceFilter, setSkillSourceFilter] = useState<SkillSourceFilter>("all");
  const [mcpQuery, setMcpQuery] = useState("");
  const [mcpSourceFilter, setMcpSourceFilter] = useState<McpSourceFilter>("all");
  const [skillsChipsExpanded, setSkillsChipsExpanded] = useState(false);
  const [mcpsChipsExpanded, setMcpsChipsExpanded] = useState(false);

  // Bộ nhớ 2 tầng (profile.md chung + playbook/notes/archive riêng)
  const [sharedProfileText, setSharedProfileText] = useState("");
  const [sharedProfileSaved, setSharedProfileSaved] = useState("");
  const [sharedProfileDir, setSharedProfileDir] = useState("~/.codex-hub/memory");
  const [agentMemory, setAgentMemory] = useState<AssistantMemoryFiles | null>(null);
  const [agentMemTab, setAgentMemTab] = useState<Exclude<MemoryFileTab, "profile">>("preferences");
  const [agentMemDraft, setAgentMemDraft] = useState<{ preferences: string; notes: string }>({
    preferences: "",
    notes: "",
  });
  const [memViewMode, setMemViewMode] = useState<"preview" | "edit">("preview");
  const [savingMem, setSavingMem] = useState(false);
  const [quickOpen, setQuickOpen] = useState(false);
  const [quickNote, setQuickNote] = useState("");
  const quickInputRef = useRef<HTMLInputElement | null>(null);
  const [memSearchHits, setMemSearchHits] = useState<MemorySearchHitItem[] | null>(null);

  const loadAll = useCallback(async () => {
    try {
      const [agRes, cfg, mdl, sk, sm, em, sharedMem] = await Promise.all([
        hubApi.listAssistantAgents().catch(() => ({ data: [] })),
        hubApi.getAssistant().catch(() => null),
        hubApi.listModels().catch(() => ({ data: [] })),
        hubApi.listSkills().catch(() => null),
        hubApi.listSystemMcp().catch(() => ({ data: [] })),
        hubApi.listMcp().catch(() => ({ data: [] })),
        hubApi.getAssistantMemory("shared").catch(() => null),
      ]);
      setAgents(agRes.data);
      if (cfg?.defaultModel) setDefaultModel(cfg.defaultModel);
      setModels(mdl.data);
      if (sk) setSkillsSnap(sk);
      setSysMcps(sm.data);
      setExtMcps(em.data);
      if (sharedMem) {
        setSharedProfileText(sharedMem.profile);
        setSharedProfileSaved(sharedMem.profile);
        setSharedProfileDir(sharedMem.memoryDir.replace(/^\/Users\/[^/]+/, "~"));
      }
      setSelectedAgentId((prev) => {
        if (prev && agRes.data.some((a) => a.id === prev)) return prev;
        return agRes.data.find((a) => a.isDefault)?.id ?? agRes.data[0]?.id ?? "";
      });
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setLoading(false);
    }
  }, [notify]);

  const reloadAgentsAndEquipment = useCallback(async () => {
    const [agRes, sk, sm, em] = await Promise.all([
      hubApi.listAssistantAgents().catch(() => ({ data: [] })),
      hubApi.listSkills().catch(() => null),
      hubApi.listSystemMcp().catch(() => ({ data: [] })),
      hubApi.listMcp().catch(() => ({ data: [] })),
    ]);
    setAgents(agRes.data);
    if (sk) setSkillsSnap(sk);
    setSysMcps(sm.data);
    setExtMcps(em.data);
  }, []);

  const loadAgentMemory = useCallback(
    async (agentId: string) => {
      if (!agentId) return;
      try {
        const mem = await hubApi.getAssistantMemory(agentId);
        setAgentMemory(mem);
        setAgentMemDraft({
          preferences: mem.preferences,
          notes: mem.notes,
        });
      } catch (e) {
        notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
      }
    },
    [notify, t],
  );

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const isAgentDirtyRef = useRef(false);
  useEffect(() => {
    const onAgentsUpdated = () => {
      if (!isAgentDirtyRef.current) {
        void reloadAgentsAndEquipment();
      }
    };
    window.addEventListener("codex-hub:agents-updated", onAgentsUpdated);
    return () => {
      window.removeEventListener("codex-hub:agents-updated", onAgentsUpdated);
    };
  }, [reloadAgentsAndEquipment]);

  // Xử lý deep-link từ Chat hoặc nơi khác
  useEffect(() => {
    if (!deepLink) return;
    if (deepLink.sharedProfile) {
      setIsCreating(false);
      setSelectedView("shared");
    } else {
      setSelectedView("agent");
      setIsCreating(false);
      if (deepLink.agentId) {
        setSelectedAgentId(deepLink.agentId);
      }
      if (deepLink.subTab) {
        setSubTab(deepLink.subTab);
      }
    }
    onConsumeDeepLink?.();
  }, [deepLink, onConsumeDeepLink]);

  const selectedAgent = useMemo(
    () => (isCreating ? null : agents.find((a) => a.id === selectedAgentId) ?? agents[0] ?? null),
    [agents, isCreating, selectedAgentId],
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
    setSkillsChipsExpanded(false);
    setMcpsChipsExpanded(false);
    setConfirmDelete(false);
  }, []);

  useEffect(() => {
    if (!isCreating && selectedAgent) {
      syncDraftFromAgent(selectedAgent);
      void loadAgentMemory(selectedAgent.id);
    }
  }, [isCreating, selectedAgent, syncDraftFromAgent, loadAgentMemory]);

  // Tìm kiếm FTS5 trong bộ nhớ debounce khi gõ vào ô tìm kiếm cột trái
  useEffect(() => {
    const q = rosterQuery.trim();
    if (q.length < 2) {
      setMemSearchHits(null);
      return;
    }
    const timer = window.setTimeout(() => {
      void hubApi
        .searchAssistantMemory(q, undefined, undefined, 12, "all")
        .then((res) => setMemSearchHits(res.data))
        .catch(() => setMemSearchHits(null));
    }, 280);
    return () => window.clearTimeout(timer);
  }, [rosterQuery]);

  // Danh sách toàn bộ skills (kể cả skill đang tắt ở Settings để user thấy rõ)
  const allSkills = useMemo(() => {
    return (skillsSnap?.skills ?? []).map((s) => ({
      ...s,
      kind: classifySkillSource(s.source, s.bundled),
    }));
  }, [skillsSnap]);

  const enabledGlobalSkillsCount = useMemo(
    () => allSkills.filter((s) => s.enabled).length,
    [allSkills],
  );

  // Danh sách toàn bộ MCP server (System + External, kể cả đang tắt ở Settings)
  const allMcps = useMemo(() => {
    const out: Array<{
      id: string;
      name: string;
      description: string;
      kind: "system" | "external";
      enabled: boolean;
      toolCount: number | null;
      transportLabel: string;
    }> = [];
    for (const s of sysMcps) {
      out.push({
        id: s.id,
        name: s.name || s.id,
        description: s.description || "",
        kind: "system",
        enabled: s.enabled,
        toolCount: s.tools?.length ?? 0,
        transportLabel: "in-process",
      });
    }
    for (const e of extMcps) {
      const inspectedTools = e.lastInspect?.ok ? (e.lastInspect.tools?.length ?? 0) : null;
      out.push({
        id: e.name,
        name: e.name,
        description:
          e.lastInspect?.serverInfo?.trim() ||
          (e.transport === "http" ? e.url || "HTTP MCP" : [e.command, ...(e.args ?? [])].filter(Boolean).join(" ") || "Stdio MCP"),
        kind: "external",
        enabled: e.enabled,
        toolCount: inspectedTools,
        transportLabel: e.transport,
      });
    }
    return out;
  }, [sysMcps, extMcps]);

  const enabledGlobalMcpsCount = useMemo(
    () => allMcps.filter((m) => m.enabled).length,
    [allMcps],
  );

  const modelOptions = useMemo(() => {
    const map = new Map<string, string>();
    for (const m of models) {
      if (m.enabled) map.set(m.id, `${m.display_name} (${m.id})`);
    }
    if (defaultModel && !map.has(defaultModel)) map.set(defaultModel, defaultModel);
    return Array.from(map.entries()).map(([id, label]) => ({ id, label }));
  }, [models, defaultModel]);

  const filteredRosterAgents = useMemo(() => {
    const q = rosterQuery.trim().toLowerCase();
    if (!q) return agents;
    return agents.filter(
      (a) =>
        a.name.toLowerCase().includes(q) ||
        a.handle.toLowerCase().includes(q) ||
        a.description.toLowerCase().includes(q) ||
        a.id.toLowerCase().includes(q),
    );
  }, [agents, rosterQuery]);

  // Kiểm tra danh sách đang trang bị (nếu null = mặc định toàn bộ mục đang bật ở Settings)
  const equippedSkillNames = useMemo(() => {
    if (draft.enabledSkills != null) return draft.enabledSkills;
    return allSkills.filter((sk) => sk.enabled).map((sk) => sk.name);
  }, [allSkills, draft.enabledSkills]);

  const missingSkills = useMemo(() => {
    if (draft.enabledSkills == null) return [];
    return draft.enabledSkills.filter(
      (name) => !allSkills.some((sk) => sk.name.toLowerCase() === name.toLowerCase()),
    );
  }, [allSkills, draft.enabledSkills]);

  const equippedMcpIds = useMemo(() => {
    if (draft.enabledMcps != null) return draft.enabledMcps;
    return allMcps.filter((m) => m.enabled).map((m) => m.id);
  }, [allMcps, draft.enabledMcps]);

  const missingMcps = useMemo(() => {
    if (draft.enabledMcps == null) return [];
    return draft.enabledMcps.filter(
      (id) => !allMcps.some((m) => m.id.toLowerCase() === id.toLowerCase()),
    );
  }, [allMcps, draft.enabledMcps]);

  const sortedEquippedSkills = useMemo(() => {
    return [...equippedSkillNames].sort((a, b) => {
      const ma = allSkills.find((s) => s.name.toLowerCase() === a.toLowerCase());
      const mb = allSkills.find((s) => s.name.toLowerCase() === b.toLowerCase());
      const warnA = !ma ? 0 : !ma.enabled ? 1 : 2;
      const warnB = !mb ? 0 : !mb.enabled ? 1 : 2;
      return warnA - warnB;
    });
  }, [equippedSkillNames, allSkills]);

  const sortedEquippedMcps = useMemo(() => {
    return [...equippedMcpIds].sort((a, b) => {
      const ma = allMcps.find((m) => m.id.toLowerCase() === a.toLowerCase());
      const mb = allMcps.find((m) => m.id.toLowerCase() === b.toLowerCase());
      const warnA = !ma ? 0 : !ma.enabled ? 1 : 2;
      const warnB = !mb ? 0 : !mb.enabled ? 1 : 2;
      return warnA - warnB;
    });
  }, [equippedMcpIds, allMcps]);

  const MAX_COLLAPSED_CHIPS = 6;
  const visibleEquippedSkills = skillsChipsExpanded
    ? sortedEquippedSkills
    : sortedEquippedSkills.slice(0, MAX_COLLAPSED_CHIPS);
  const hiddenSkillsCount = Math.max(0, sortedEquippedSkills.length - MAX_COLLAPSED_CHIPS);
  const visibleEquippedMcps = mcpsChipsExpanded
    ? sortedEquippedMcps
    : sortedEquippedMcps.slice(0, MAX_COLLAPSED_CHIPS);
  const hiddenMcpsCount = Math.max(0, sortedEquippedMcps.length - MAX_COLLAPSED_CHIPS);

  const filteredSkills = useMemo(() => {
    const q = skillQuery.trim().toLowerCase();
    const selectedSet = new Set(equippedSkillNames.map((n) => n.toLowerCase()));
    return allSkills.filter((sk) => {
      if (skillSourceFilter === "selected" && !selectedSet.has(sk.name.toLowerCase())) return false;
      if (
        (skillSourceFilter === "builtin" ||
          skillSourceFilter === "personal" ||
          skillSourceFilter === "project") &&
        sk.kind !== skillSourceFilter
      ) {
        return false;
      }
      if (!q) return true;
      return (
        sk.name.toLowerCase().includes(q) ||
        sk.description.toLowerCase().includes(q) ||
        sk.source.toLowerCase().includes(q)
      );
    });
  }, [allSkills, equippedSkillNames, skillQuery, skillSourceFilter]);

  const filteredMcps = useMemo(() => {
    const q = mcpQuery.trim().toLowerCase();
    const selectedSet = new Set(equippedMcpIds.map((id) => id.toLowerCase()));
    return allMcps.filter((m) => {
      if (mcpSourceFilter === "selected" && !selectedSet.has(m.id.toLowerCase())) return false;
      if (mcpSourceFilter === "system" && m.kind !== "system") return false;
      if (mcpSourceFilter === "external" && m.kind !== "external") return false;
      if (!q) return true;
      return (
        m.id.toLowerCase().includes(q) ||
        m.name.toLowerCase().includes(q) ||
        m.description.toLowerCase().includes(q)
      );
    });
  }, [allMcps, equippedMcpIds, mcpQuery, mcpSourceFilter]);

  // Tính toán trạng thái dirty cho chuyên gia & bộ nhớ
  const isAgentDirty = useMemo(() => {
    if (isCreating) return Boolean(draft.name.trim());
    if (!selectedAgent) return false;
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
      normalizeAllowlistForCompare(draft.enabledSkills) !==
        normalizeAllowlistForCompare(selectedAgent.enabledSkills) ||
      normalizeAllowlistForCompare(draft.enabledMcps) !==
        normalizeAllowlistForCompare(selectedAgent.enabledMcps)
    );
  }, [draft, isCreating, selectedAgent]);

  useEffect(() => {
    isAgentDirtyRef.current = isAgentDirty;
  }, [isAgentDirty]);

  const isSharedProfileDirty = sharedProfileText !== sharedProfileSaved;
  const isAgentMemDirty = useMemo(() => {
    if (!agentMemory || agentMemTab === "archive") return false;
    return agentMemDraft[agentMemTab] !== agentMemory[agentMemTab];
  }, [agentMemory, agentMemDraft, agentMemTab]);

  const toggleSkill = (skillName: string) => {
    setDraft((prev) => {
      const cur =
        prev.enabledSkills != null
          ? prev.enabledSkills
          : allSkills.filter((s) => s.enabled).map((s) => s.name);
      const exists = cur.some((x) => x.toLowerCase() === skillName.toLowerCase());
      const next = exists
        ? cur.filter((x) => x.toLowerCase() !== skillName.toLowerCase())
        : [...cur, skillName];
      return { ...prev, enabledSkills: next };
    });
  };

  const toggleMcp = (mcpId: string) => {
    setDraft((prev) => {
      const cur =
        prev.enabledMcps != null
          ? prev.enabledMcps
          : allMcps.filter((m) => m.enabled).map((m) => m.id);
      const exists = cur.some((x) => x.toLowerCase() === mcpId.toLowerCase());
      const next = exists
        ? cur.filter((x) => x.toLowerCase() !== mcpId.toLowerCase())
        : [...cur, mcpId];
      return { ...prev, enabledMcps: next };
    });
  };

  const handleCleanMissingSkills = () => {
    const missingSet = new Set(missingSkills.map((s) => s.toLowerCase()));
    setDraft((prev) => ({
      ...prev,
      enabledSkills: (prev.enabledSkills ?? []).filter((x) => !missingSet.has(x.toLowerCase())),
    }));
    notify(
      isVi
        ? `Đã dọn ${missingSkills.length} skill không còn trên máy.`
        : `Removed ${missingSkills.length} missing skill(s).`,
    );
  };

  const handleCleanMissingMcps = () => {
    const missingSet = new Set(missingMcps.map((m) => m.toLowerCase()));
    setDraft((prev) => ({
      ...prev,
      enabledMcps: (prev.enabledMcps ?? []).filter((x) => !missingSet.has(x.toLowerCase())),
    }));
    notify(
      isVi
        ? `Đã dọn ${missingMcps.length} MCP server không tìm thấy.`
        : `Removed ${missingMcps.length} missing MCP server(s).`,
    );
  };

  const startCreateNew = () => {
    const idx = agents.length + 1;
    setSelectedView("agent");
    setIsCreating(true);
    setSubTab("profile");
    setConfirmDelete(false);
    setSkillsChipsExpanded(false);
    setMcpsChipsExpanded(false);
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

  const handleSaveAgent = useCallback(async () => {
    if (!draft.name.trim()) {
      notify(isVi ? "Tên chuyên gia không được để trống." : "Specialist name is required.");
      return;
    }
    setSavingAgent(true);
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
        enabledSkills: draft.enabledSkills ?? null,
        enabledMcps: draft.enabledMcps ?? null,
      };
      const saved =
        isCreating || !selectedAgent
          ? await hubApi.createAssistantAgent(payload)
          : await hubApi.updateAssistantAgent(selectedAgent.id, payload);
      setIsCreating(false);
      setSelectedView("agent");
      setSelectedAgentId(saved.id);
      await reloadAgentsAndEquipment();
      notify(
        isVi
          ? `Đã lưu cấu hình chuyên gia ${saved.name}.`
          : `Saved specialist ${saved.name}.`,
      );
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setSavingAgent(false);
    }
  }, [draft, isCreating, isVi, notify, reloadAgentsAndEquipment, selectedAgent]);

  const handleDeleteAgent = async () => {
    if (!selectedAgent) return;
    if (!confirmDelete) {
      setConfirmDelete(true);
      return;
    }
    try {
      await hubApi.deleteAssistantAgent(selectedAgent.id);
      setConfirmDelete(false);
      const nextFallback = agents.find((a) => a.id !== selectedAgent.id);
      setSelectedAgentId(nextFallback?.id ?? "");
      await reloadAgentsAndEquipment();
      notify(
        isVi
          ? `Đã xóa chuyên gia ${selectedAgent.name}.`
          : `Removed specialist ${selectedAgent.name}.`,
      );
    } catch (e) {
      notify((e as Error).message);
    }
  };

  const handleSaveSharedProfile = useCallback(async () => {
    if (savingMem) return;
    setSavingMem(true);
    try {
      const saved = await hubApi.saveAssistantMemory("profile", sharedProfileText, "shared");
      setSharedProfileText(saved.profile);
      setSharedProfileSaved(saved.profile);
      notify(t("assistant.memorySaved").replace("{file}", "profile.md"));
    } catch (e) {
      notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
    } finally {
      setSavingMem(false);
    }
  }, [notify, savingMem, sharedProfileText, t]);

  const handleSaveAgentMemory = useCallback(async () => {
    if (!selectedAgent || agentMemTab === "archive" || savingMem) return;
    setSavingMem(true);
    try {
      const saved = await hubApi.saveAssistantMemory(
        agentMemTab,
        agentMemDraft[agentMemTab],
        selectedAgent.id,
      );
      setAgentMemory(saved);
      setAgentMemDraft({ preferences: saved.preferences, notes: saved.notes });
      const fileName =
        agentMemTab === "notes"
          ? "notes.md"
          : selectedAgent.useRootMemory
            ? "preferences.md"
            : "playbook.md";
      notify(t("assistant.memorySaved").replace("{file}", fileName));
    } catch (e) {
      notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
    } finally {
      setSavingMem(false);
    }
  }, [agentMemDraft, agentMemTab, notify, savingMem, selectedAgent, t]);

  const handleQuickRemember = async () => {
    const note = quickNote.trim();
    if (!note || !selectedAgent) return;
    try {
      await hubApi.rememberAssistantNote(note, undefined, selectedAgent.id);
      setQuickNote("");
      setQuickOpen(false);
      notify(t("assistant.chat.rememberOk"));
      await loadAgentMemory(selectedAgent.id);
    } catch (e) {
      notify(t("assistant.memoryErr").replace("{e}", (e as Error).message));
    }
  };

  // Phím tắt ⌘S / Ctrl+S
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s")) return;
      e.preventDefault();
      if (selectedView === "shared") {
        if (isSharedProfileDirty) void handleSaveSharedProfile();
      } else if (subTab === "memory") {
        if (isAgentMemDirty) void handleSaveAgentMemory();
      } else if (isAgentDirty) {
        void handleSaveAgent();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    handleSaveAgent,
    handleSaveAgentMemory,
    handleSaveSharedProfile,
    isAgentDirty,
    isAgentMemDirty,
    isSharedProfileDirty,
    selectedView,
    subTab,
  ]);

  // Tính số đếm hiển thị ở header & tab
  const effectiveSkillsCount = equippedSkillNames.filter((name) =>
    allSkills.some((s) => s.name.toLowerCase() === name.toLowerCase() && s.enabled),
  ).length;

  const effectiveMcpsCount = equippedMcpIds.filter((id) =>
    allMcps.some((m) => m.id.toLowerCase() === id.toLowerCase() && m.enabled),
  ).length;

  const skillBudget = formatSkillBudgetBadge(effectiveSkillsCount, isVi);

  const memoryDirLabel = useMemo(() => {
    if (isCreating) {
      return isVi ? "Sẽ tạo khi lưu chuyên gia" : "Created upon save";
    }
    if (!selectedAgent) return "";
    if (selectedAgent.useRootMemory) return "~/.codex-hub/memory/";
    return `~/.codex-hub/agents/${selectedAgent.id}/memory/`;
  }, [isCreating, isVi, selectedAgent]);

  const activeAgentMemFile =
    agentMemTab === "archive"
      ? "archive.md"
      : agentMemTab === "notes"
        ? "notes.md"
        : selectedAgent?.useRootMemory
          ? "preferences.md"
          : "playbook.md";

  const activeAgentMemContent =
    agentMemTab === "archive"
      ? agentMemory?.archive || ""
      : agentMemDraft[agentMemTab];

  const summarizeEquipment = (ag: AgentProfileItem) => {
    const skPart =
      ag.enabledSkills == null
        ? isVi
          ? "Tất cả skill"
          : "All skills"
        : `${ag.enabledSkills.length} skill`;
    const mcpPart =
      ag.enabledMcps == null
        ? isVi
          ? "Tất cả MCP"
          : "All MCP"
        : `${ag.enabledMcps.length} MCP`;
    return `${skPart} · ${mcpPart}`;
  };

  const sharedProfileLines = countLines(sharedProfileText);

  return (
    <div className="agents-workspace">
      {/* Cột trái: Danh sách Chuyên gia & Hồ sơ chung */}
      <aside className="agents-rail" aria-label={isVi ? "Danh sách Chuyên gia" : "Specialists"}>
        <div className="assistant-search-wrap">
          <Search size={14} className="assistant-search-icon" />
          <input
            className="input assistant-search-input"
            placeholder={isVi ? "Tìm chuyên gia, bộ nhớ..." : "Search agents, memory..."}
            value={rosterQuery}
            onChange={(e) => setRosterQuery(e.target.value)}
          />
          {rosterQuery && (
            <button
              type="button"
              className="assistant-search-clear"
              aria-label={isVi ? "Xóa tìm kiếm" : "Clear search"}
              onClick={() => setRosterQuery("")}
            >
              <X size={12} />
            </button>
          )}
        </div>

        {/* Ghim cố định: Hồ sơ cá nhân (Chung) */}
        <button
          type="button"
          className={`agents-shared-card ${selectedView === "shared" ? "active" : ""}`}
          onClick={() => {
            setIsCreating(false);
            setSelectedView("shared");
          }}
        >
          <span className="agents-card-icon-box" aria-hidden="true">
            <UserRound size={15} strokeWidth={1.8} />
          </span>
          <div className="agents-card-body">
            <div className="agents-card-title-row">
              <span className="agents-card-name">
                {isVi ? "Hồ sơ cá nhân (Chung)" : "Shared Profile"}
              </span>
            </div>
            <div className="agents-card-sub mono">
              profile.md · T1 · {sharedProfileLines} {isVi ? "dòng" : "lines"}
            </div>
          </div>
        </button>

        {/* Nhóm Đội ngũ Chuyên gia */}
        <div className="agents-rail-section-head">
          <span className="specialist-col-label">
            {isVi ? `ĐỘI NGŨ (${agents.length})` : `TEAM (${agents.length})`}
          </span>
          <button
            type="button"
            className="agents-create-btn"
            onClick={startCreateNew}
          >
            <Plus size={12} />
            <span>{isVi ? "Tạo mới" : "New"}</span>
          </button>
        </div>

        <div className="agents-roster-list">
          {filteredRosterAgents.map((ag) => {
            const active = selectedView === "agent" && !isCreating && selectedAgent?.id === ag.id;
            return (
              <button
                key={ag.id}
                type="button"
                className={`agents-roster-item ${active ? "active" : ""}`}
                onClick={() => {
                  setIsCreating(false);
                  setSelectedView("agent");
                  setSelectedAgentId(ag.id);
                }}
              >
                <span className="agents-card-icon-box" aria-hidden="true">
                  <AgentIcon icon={ag.icon} size={15} />
                </span>
                <div className="agents-card-body">
                  <div className="agents-card-title-row">
                    <span className="agents-card-name">{ag.name}</span>
                    {ag.isDefault && (
                      <span className="agents-mini-badge">
                        {isVi ? "Mặc định" : "Default"}
                      </span>
                    )}
                    {ag.telegramDefault && (
                      <span className="agents-mini-badge mono">TG</span>
                    )}
                  </div>
                  <div className="agents-card-handle mono">{ag.handle}</div>
                  <div className="agents-card-equip">{summarizeEquipment(ag)}</div>
                </div>
              </button>
            );
          })}

          {filteredRosterAgents.length === 0 && !loading && (
            <div className="agents-rail-empty">
              {isVi ? "Không tìm thấy chuyên gia phù hợp." : "No matching specialists."}
            </div>
          )}
        </div>

        {/* Kết quả tìm kiếm FTS5 trong bộ nhớ */}
        {memSearchHits && rosterQuery.trim().length >= 2 && (
          <div className="agents-mem-hits">
            <div className="specialist-col-label" style={{ padding: "0 4px 4px" }}>
              {isVi ? `BỘ NHỚ (${memSearchHits.length})` : `MEMORY (${memSearchHits.length})`}
            </div>
            {memSearchHits.length === 0 ? (
              <div className="agents-rail-empty" style={{ padding: "4px 6px" }}>
                {isVi ? "Không có mục bộ nhớ khớp." : "No memory hits."}
              </div>
            ) : (
              memSearchHits.slice(0, 6).map((hit) => (
                <button
                  key={`${hit.tab}-${hit.entryId}`}
                  type="button"
                  className="agents-mem-hit-btn"
                  onClick={() => {
                    if (hit.tab === "profile") {
                      setIsCreating(false);
                      setSelectedView("shared");
                    } else {
                      setIsCreating(false);
                      setSelectedView("agent");
                      setSubTab("memory");
                      if (hit.tab === "preferences" || hit.tab === "notes") {
                        setAgentMemTab(hit.tab);
                      }
                    }
                  }}
                >
                  <span className="badge neutral" style={{ fontSize: 10 }}>
                    {hit.tab}
                  </span>
                  <span className="agents-mem-hit-text">{hit.content}</span>
                </button>
              ))
            )}
          </div>
        )}

        <div className="assistant-sidebar-footer">
          <FolderOpen size={13} />
          <span className="mono">~/.codex-hub/agents.json</span>
        </div>
      </aside>

      {/* Cột phải: Nội dung chi tiết */}
      <section className="agents-main">
        {selectedView === "shared" ? (
          <>
            <header className="agents-header">
              <div className="agents-header-inner">
              <div className="agents-header-left">
                <span className="agents-header-icon-box" aria-hidden="true">
                  <UserRound size={18} strokeWidth={1.8} />
                </span>
                <div className="agents-header-meta">
                  <div className="agents-header-title-row">
                    <h1 className="agents-header-title">
                      {isVi ? "Hồ sơ cá nhân (Chung)" : "Shared User Profile"}
                    </h1>
                    <span className="badge neutral mono">profile.md · Tầng 1</span>
                    {isSharedProfileDirty && (
                      <span className="badge warning">
                        {isVi ? "Chưa lưu" : "Unsaved"}
                      </span>
                    )}
                  </div>
                  <div className="agents-header-sub mono">
                    {sharedProfileDir}/profile.md ·{" "}
                    {isVi
                      ? "Mọi chuyên gia đều đọc nền tảng này ở Turn 1"
                      : "Loaded by every specialist at Turn 1"}
                  </div>
                </div>
              </div>
              <div className="agents-header-actions">
                <div className="asst-settings-tabs" role="tablist">
                  <button
                    type="button"
                    role="tab"
                    aria-selected={memViewMode === "preview"}
                    className={`asst-settings-tab ${memViewMode === "preview" ? "active" : ""}`}
                    onClick={() => setMemViewMode("preview")}
                  >
                    <Eye size={13} />
                    <span>{isVi ? "Xem trước" : "Preview"}</span>
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={memViewMode === "edit"}
                    className={`asst-settings-tab ${memViewMode === "edit" ? "active" : ""}`}
                    onClick={() => setMemViewMode("edit")}
                  >
                    <Pencil size={13} />
                    <span>{isVi ? "Chỉnh sửa" : "Edit"}</span>
                  </button>
                </div>
                <button
                  type="button"
                  className="btn primary"
                  disabled={savingMem || !isSharedProfileDirty}
                  onClick={() => void handleSaveSharedProfile()}
                >
                  <Save size={14} />
                  <span>{savingMem ? (isVi ? "Đang lưu..." : "Saving...") : isVi ? "Lưu (⌘S)" : "Save (⌘S)"}</span>
                </button>
              </div>
              </div>
            </header>

            <div className="agents-scroll">
              <div className="agents-memory-card">
                {memViewMode === "preview" ? (
                  <div
                    className="assistant-preview-wrap"
                    onDoubleClick={() => setMemViewMode("edit")}
                  >
                    {sharedProfileText.trim() ? (
                      <MarkdownView content={sharedProfileText} />
                    ) : (
                      <div className="assistant-empty-doc">
                        <p>{isVi ? "Hồ sơ cá nhân đang trống." : "Shared profile is empty."}</p>
                        <button
                          type="button"
                          className="btn primary"
                          onClick={() => setMemViewMode("edit")}
                        >
                          <Pencil size={13} />
                          <span>{isVi ? "Bắt đầu viết" : "Start writing"}</span>
                        </button>
                      </div>
                    )}
                  </div>
                ) : (
                  <textarea
                    className="input mono agents-memory-editor"
                    value={sharedProfileText}
                    onChange={(e) => setSharedProfileText(e.target.value)}
                    placeholder={
                      isVi
                        ? "# Hồ sơ cá nhân\n- Nghề nghiệp, múi giờ, phong cách làm việc..."
                        : "# User Profile\n- Role, timezone, preferred tone..."
                    }
                  />
                )}
                <footer className="assistant-doc-footer">
                  <span>
                    {sharedProfileLines} {isVi ? "dòng" : "lines"} · {countWords(sharedProfileText)}{" "}
                    {isVi ? "từ" : "words"} · {sharedProfileText.length} {isVi ? "ký tự" : "chars"}
                  </span>
                  <span>
                    <kbd className="assistant-kbd">⌘S</kbd> {isVi ? "để lưu" : "to save"}
                  </span>
                </footer>
              </div>
            </div>
          </>
        ) : (
          <>
            {/* Header sticky của Chuyên gia */}
            <header className="agents-header">
              <div className="agents-header-inner">
              <div className="agents-header-left">
                <AgentIconPicker
                  value={draft.icon || "bot"}
                  isVi={isVi}
                  onChange={(next) => setDraft((prev) => ({ ...prev, icon: next }))}
                />
                <div className="agents-header-meta">
                  <div className="agents-header-title-row">
                    <h1 className="agents-header-title">
                      {isCreating
                        ? draft.name.trim() || (isVi ? "Chuyên gia mới" : "New Specialist")
                        : selectedAgent?.name || draft.name || (isVi ? "Chuyên gia" : "Specialist")}
                    </h1>
                    <span className="badge neutral mono">
                      {draft.handle?.trim() || (selectedAgent?.handle ?? "@agent")}
                    </span>
                    {isAgentDirty && (
                      <span className="badge warning">
                        {isVi ? "Chưa lưu" : "Unsaved"}
                      </span>
                    )}
                  </div>
                  <div className="agents-header-sub mono">
                    {memoryDirLabel}
                    {!isCreating && selectedAgent?.useRootMemory
                      ? isVi
                        ? " · Giữ nguyên bộ nhớ gốc"
                        : " · Root memory preserved"
                      : ""}
                  </div>
                </div>
              </div>

              <div className="agents-header-actions">
                {!isCreating && selectedAgent && (
                  <button
                    type="button"
                    className="btn"
                    onClick={() => onOpenChatWithAgent(selectedAgent.id)}
                  >
                    <MessageSquare size={14} />
                    <span>{isVi ? "Mở Chat" : "Open Chat"}</span>
                  </button>
                )}
                {!isCreating && selectedAgent && agents.length > 1 && (
                  <button
                    type="button"
                    className={`btn ${confirmDelete ? "danger" : ""}`}
                    onClick={() => void handleDeleteAgent()}
                  >
                    <Trash2 size={14} />
                    <span>
                      {confirmDelete
                        ? isVi
                          ? "Xác nhận xóa"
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
                  disabled={savingAgent || (!isCreating && !isAgentDirty)}
                  onClick={() => void handleSaveAgent()}
                >
                  <Save size={14} />
                  <span>
                    {savingAgent
                      ? isVi
                        ? "Đang lưu..."
                        : "Saving..."
                      : isCreating
                        ? isVi
                          ? "Tạo chuyên gia"
                          : "Create specialist"
                        : isVi
                          ? "Lưu thay đổi"
                          : "Save changes"}
                  </span>
                </button>
              </div>
              </div>
            </header>

            {/* Thanh Segmented Sub-tabs ngang */}
            <div className="agents-subtabs-bar">
              <div className="agents-subtabs-inner">
              <div className="asst-settings-tabs" role="tablist">
                <button
                  type="button"
                  role="tab"
                  aria-selected={subTab === "equip"}
                  className={`asst-settings-tab ${subTab === "equip" ? "active" : ""}`}
                  onClick={() => setSubTab("equip")}
                >
                  <Wrench size={13} />
                  <span>{isVi ? "Skills & MCP" : "Skills & MCP"}</span>
                  <span className="agents-tab-pill">
                    {`${effectiveSkillsCount}/${allSkills.length} · ${effectiveMcpsCount}/${allMcps.length}`}
                  </span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={subTab === "profile"}
                  className={`asst-settings-tab ${subTab === "profile" ? "active" : ""}`}
                  onClick={() => setSubTab("profile")}
                >
                  <SlidersHorizontal size={13} />
                  <span>{isVi ? "Hồ sơ & Hành vi" : "Profile & Behavior"}</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={subTab === "memory"}
                  className={`asst-settings-tab ${subTab === "memory" ? "active" : ""}`}
                  onClick={() => setSubTab("memory")}
                >
                  <StickyNote size={13} />
                  <span>{isVi ? "Bộ nhớ riêng" : "Memory"}</span>
                </button>
              </div>
              </div>
            </div>

            <div
              className={`agents-scroll ${subTab === "equip" ? "agents-scroll-locked" : ""}`}
            >
              {/* TAB 1: SKILLS & MCP */}
              {subTab === "equip" && (
                <div className="equip-grid">
                  {/* Card Skills */}
                  <section className="equip-card">
                      <div className="equip-card-head">
                        <div>
                          <h2 className="equip-card-title">
                            {isVi ? "Kỹ năng (Skills)" : "Skills"}
                          </h2>
                          <div className="equip-card-sub">
                            {isVi
                              ? "Chọn SKILL.md nạp vào prompt Turn 1."
                              : "Choose SKILL.md entries for Turn-1 prompt."}
                          </div>
                        </div>
                        <span className={`badge ${skillBudget.cls}`} style={{ flexShrink: 0 }}>
                          {skillBudget.text}
                        </span>
                      </div>

                      {/* Equipped Chips */}
                          <div className="equip-chips-box">
                            <div className="equip-chips-head">
                              <span className="specialist-col-label">
                                {isVi
                                  ? `ĐANG TRANG BỊ (${equippedSkillNames.length})`
                                  : `EQUIPPED (${equippedSkillNames.length})`}
                              </span>
                              <div className="equip-chips-actions">
                                {missingSkills.length > 0 && (
                                  <button
                                    type="button"
                                    className="equip-clean-btn"
                                    onClick={handleCleanMissingSkills}
                                  >
                                    <AlertTriangle size={12} />
                                    <span>
                                      {isVi
                                        ? `Dọn ${missingSkills.length} mục thiếu`
                                        : `Clean ${missingSkills.length} missing`}
                                    </span>
                                  </button>
                                )}
                                {equippedSkillNames.length === 0 ? (
                                  <button
                                    type="button"
                                    className="btn-link"
                                    onClick={() =>
                                      setDraft((prev) => ({
                                        ...prev,
                                        enabledSkills: allSkills
                                          .filter((s) => s.enabled)
                                          .map((s) => s.name),
                                      }))
                                    }
                                  >
                                    {isVi
                                      ? `Nạp tất cả đang bật (${enabledGlobalSkillsCount})`
                                      : `Load all enabled (${enabledGlobalSkillsCount})`}
                                  </button>
                                ) : (
                                  <button
                                    type="button"
                                    className="btn-link"
                                    onClick={() => {
                                      setSkillsChipsExpanded(false);
                                      setDraft((prev) => ({ ...prev, enabledSkills: [] }));
                                    }}
                                  >
                                    {isVi ? "Bỏ chọn hết" : "Clear all"}
                                  </button>
                                )}
                              </div>
                            </div>
                            {equippedSkillNames.length === 0 ? (
                              <div className="equip-chips-empty">
                                {isVi
                                  ? "Chưa chọn skill nào. Bật công tắc ở danh sách bên dưới."
                                  : "No skills selected. Toggle items below."}
                              </div>
                            ) : (
                              <div className="equip-chips-list">
                                {visibleEquippedSkills.map((name) => {
                                  const match = allSkills.find(
                                    (s) => s.name.toLowerCase() === name.toLowerCase(),
                                  );
                                  const isMissing = !match;
                                  const isGloballyOff = Boolean(match && !match.enabled);
                                  return (
                                    <span
                                      key={name}
                                      className={`equip-chip mono ${isMissing || isGloballyOff ? "warning" : ""}`}
                                      title={
                                        isMissing
                                          ? isVi
                                            ? "Không có trên máy"
                                            : "Missing on disk"
                                          : isGloballyOff
                                            ? isVi
                                              ? "Đang tắt ở Settings → Skills"
                                              : "Disabled in Settings → Skills"
                                            : name
                                      }
                                    >
                                      {(isMissing || isGloballyOff) && <AlertTriangle size={11} />}
                                      <span>{name}</span>
                                      <button
                                        type="button"
                                        className="equip-chip-remove"
                                        aria-label={`${isVi ? "Gỡ" : "Remove"} ${name}`}
                                        onClick={() => toggleSkill(name)}
                                      >
                                        <X size={11} />
                                      </button>
                                    </span>
                                  );
                                })}
                                {hiddenSkillsCount > 0 && (
                                  <button
                                    type="button"
                                    className="equip-chip-more"
                                    onClick={() => setSkillsChipsExpanded((prev) => !prev)}
                                  >
                                    {skillsChipsExpanded
                                      ? isVi
                                        ? "Thu gọn"
                                        : "Collapse"
                                      : isVi
                                        ? `+${hiddenSkillsCount} nữa`
                                        : `+${hiddenSkillsCount} more`}
                                  </button>
                                )}
                              </div>
                            )}
                          </div>

                          {/* Thanh tìm kiếm & lọc */}
                          <div className="equip-toolbar">
                            <div className="equip-search-wrap">
                              <Search size={13} className="equip-search-icon" />
                              <input
                                className="input equip-search-input"
                                placeholder={
                                  isVi ? "Tìm tên hoặc mô tả skill..." : "Filter skills..."
                                }
                                value={skillQuery}
                                onChange={(e) => setSkillQuery(e.target.value)}
                              />
                              {skillQuery && (
                                <button
                                  type="button"
                                  className="assistant-search-clear"
                                  onClick={() => setSkillQuery("")}
                                >
                                  <X size={11} />
                                </button>
                              )}
                            </div>
                            <div className="equip-filter-row">
                              <div className="equip-filter-pills">
                                {(
                                  [
                                    ["all", isVi ? "Tất cả" : "All"],
                                    [
                                      "selected",
                                      isVi
                                        ? `Đã chọn (${equippedSkillNames.length})`
                                        : `Selected (${equippedSkillNames.length})`,
                                    ],
                                    ["personal", isVi ? "Cá nhân" : "Personal"],
                                    ["builtin", "Built-in"],
                                    ["project", isVi ? "Dự án" : "Project"],
                                  ] as Array<[SkillSourceFilter, string]>
                                ).map(([id, label]) => (
                                  <button
                                    key={id}
                                    type="button"
                                    className={`equip-pill ${skillSourceFilter === id ? "active" : ""}`}
                                    onClick={() => setSkillSourceFilter(id)}
                                  >
                                    {label}
                                  </button>
                                ))}
                              </div>
                              <div className="equip-bulk-actions">
                                <button
                                  type="button"
                                  className="btn-link"
                                  onClick={() => {
                                    setDraft((prev) => {
                                      const cur =
                                        prev.enabledSkills != null
                                          ? [...prev.enabledSkills]
                                          : allSkills
                                              .filter((s) => s.enabled)
                                              .map((s) => s.name);
                                      for (const sk of filteredSkills) {
                                        if (
                                          sk.enabled &&
                                          !cur.some(
                                            (x) => x.toLowerCase() === sk.name.toLowerCase(),
                                          )
                                        ) {
                                          cur.push(sk.name);
                                        }
                                      }
                                      return { ...prev, enabledSkills: cur };
                                    });
                                  }}
                                >
                                  {isVi ? "Chọn hết" : "Select all"}
                                </button>
                                <span className="equip-dot-sep">·</span>
                                <button
                                  type="button"
                                  className="btn-link"
                                  onClick={() =>
                                    setDraft((prev) => ({ ...prev, enabledSkills: [] }))
                                  }
                                >
                                  {isVi ? "Bỏ chọn" : "Clear"}
                                </button>
                              </div>
                            </div>
                          </div>

                          {/* Danh sách hàng thoáng */}
                          <div className="equip-list">
                            {filteredSkills.map((sk) => {
                              const checked = equippedSkillNames.some(
                                (x) => x.toLowerCase() === sk.name.toLowerCase(),
                              );
                              return (
                                <div
                                  key={`${sk.source}:${sk.name}`}
                                  className={`equip-row ${checked ? "selected" : ""}`}
                                >
                                  <div className="equip-row-body">
                                    <div className="equip-row-title-row">
                                      <span className="equip-row-name mono">{sk.name}</span>
                                      <span className="badge neutral" style={{ fontSize: 10 }}>
                                        {skillSourceLabel(sk.kind, isVi)}
                                      </span>
                                      {!sk.enabled && (
                                        <>
                                          <span className="badge warning" style={{ fontSize: 10 }}>
                                            {isVi ? "Đang tắt ở Settings" : "Off in Settings"}
                                          </span>
                                          <button
                                            type="button"
                                            className="btn-link"
                                            onClick={() => onOpenSettings("skills")}
                                          >
                                            {isVi ? "Bật" : "Enable"}
                                          </button>
                                        </>
                                      )}
                                    </div>
                                    <div className="equip-row-desc">
                                      {sk.description || (isVi ? "Chưa có mô tả." : "No description.")}
                                    </div>
                                  </div>
                                  <SwitchControl
                                    checked={checked}
                                    label={sk.name}
                                    onChange={() => toggleSkill(sk.name)}
                                  />
                                </div>
                              );
                            })}
                            {filteredSkills.length === 0 && (
                              <div className="equip-list-empty">
                                {isVi ? "Không tìm thấy skill phù hợp." : "No matching skills."}
                              </div>
                            )}
                          </div>
                  </section>

                  {/* Card MCP Servers */}
                  <section className="equip-card">
                      <div className="equip-card-head">
                        <div>
                          <h2 className="equip-card-title">
                            {isVi ? "Máy chủ MCP" : "MCP Servers"}
                          </h2>
                          <div className="equip-card-sub">
                            {isVi
                              ? "Phân quyền cấp server; tool ngoài luôn nạp lazy."
                              : "Server-level access; external tools load lazily."}
                          </div>
                        </div>
                        <span className="badge neutral mono" style={{ flexShrink: 0 }}>
                          {`${effectiveMcpsCount}/${allMcps.length} server`}
                        </span>
                      </div>

                      <div className="equip-chips-box">
                            <div className="equip-chips-head">
                              <span className="specialist-col-label">
                                {isVi
                                  ? `ĐANG TRANG BỊ (${equippedMcpIds.length})`
                                  : `EQUIPPED (${equippedMcpIds.length})`}
                              </span>
                              <div className="equip-chips-actions">
                                {missingMcps.length > 0 && (
                                  <button
                                    type="button"
                                    className="equip-clean-btn"
                                    onClick={handleCleanMissingMcps}
                                  >
                                    <AlertTriangle size={12} />
                                    <span>
                                      {isVi
                                        ? `Dọn ${missingMcps.length} mục thiếu`
                                        : `Clean ${missingMcps.length} missing`}
                                    </span>
                                  </button>
                                )}
                                {equippedMcpIds.length === 0 ? (
                                  <button
                                    type="button"
                                    className="btn-link"
                                    onClick={() =>
                                      setDraft((prev) => ({
                                        ...prev,
                                        enabledMcps: allMcps
                                          .filter((m) => m.enabled)
                                          .map((m) => m.id),
                                      }))
                                    }
                                  >
                                    {isVi
                                      ? `Nạp tất cả đang bật (${enabledGlobalMcpsCount})`
                                      : `Load all enabled (${enabledGlobalMcpsCount})`}
                                  </button>
                                ) : (
                                  <button
                                    type="button"
                                    className="btn-link"
                                    onClick={() => {
                                      setMcpsChipsExpanded(false);
                                      setDraft((prev) => ({ ...prev, enabledMcps: [] }));
                                    }}
                                  >
                                    {isVi ? "Bỏ chọn hết" : "Clear all"}
                                  </button>
                                )}
                              </div>
                            </div>
                            {equippedMcpIds.length === 0 ? (
                              <div className="equip-chips-empty">
                                {isVi
                                  ? "Chưa chọn MCP server nào. Bật công tắc bên dưới."
                                  : "No MCP servers selected. Toggle items below."}
                              </div>
                            ) : (
                              <div className="equip-chips-list">
                                {visibleEquippedMcps.map((id) => {
                                  const match = allMcps.find(
                                    (m) => m.id.toLowerCase() === id.toLowerCase(),
                                  );
                                  const isMissing = !match;
                                  const isGloballyOff = Boolean(match && !match.enabled);
                                  return (
                                    <span
                                      key={id}
                                      className={`equip-chip mono ${isMissing || isGloballyOff ? "warning" : ""}`}
                                      title={
                                        isMissing
                                          ? isVi
                                            ? "Không tìm thấy MCP server"
                                            : "MCP server not found"
                                          : isGloballyOff
                                            ? isVi
                                              ? "Đang tắt ở Settings → MCP Servers"
                                              : "Disabled in Settings → MCP Servers"
                                            : id
                                      }
                                    >
                                      {(isMissing || isGloballyOff) && <AlertTriangle size={11} />}
                                      <span>{id}</span>
                                      <button
                                        type="button"
                                        className="equip-chip-remove"
                                        aria-label={`${isVi ? "Gỡ" : "Remove"} ${id}`}
                                        onClick={() => toggleMcp(id)}
                                      >
                                        <X size={11} />
                                      </button>
                                    </span>
                                  );
                                })}
                                {hiddenMcpsCount > 0 && (
                                  <button
                                    type="button"
                                    className="equip-chip-more"
                                    onClick={() => setMcpsChipsExpanded((prev) => !prev)}
                                  >
                                    {mcpsChipsExpanded
                                      ? isVi
                                        ? "Thu gọn"
                                        : "Collapse"
                                      : isVi
                                        ? `+${hiddenMcpsCount} nữa`
                                        : `+${hiddenMcpsCount} more`}
                                  </button>
                                )}
                              </div>
                            )}
                          </div>

                          <div className="equip-toolbar">
                            <div className="equip-search-wrap">
                              <Search size={13} className="equip-search-icon" />
                              <input
                                className="input equip-search-input"
                                placeholder={
                                  isVi ? "Tìm tên hoặc mô tả MCP server..." : "Filter MCP servers..."
                                }
                                value={mcpQuery}
                                onChange={(e) => setMcpQuery(e.target.value)}
                              />
                              {mcpQuery && (
                                <button
                                  type="button"
                                  className="assistant-search-clear"
                                  onClick={() => setMcpQuery("")}
                                >
                                  <X size={11} />
                                </button>
                              )}
                            </div>
                            <div className="equip-filter-row">
                              <div className="equip-filter-pills">
                                {(
                                  [
                                    ["all", isVi ? "Tất cả" : "All"],
                                    [
                                      "selected",
                                      isVi
                                        ? `Đã chọn (${equippedMcpIds.length})`
                                        : `Selected (${equippedMcpIds.length})`,
                                    ],
                                    ["system", "System MCP"],
                                    ["external", "External MCP"],
                                  ] as Array<[McpSourceFilter, string]>
                                ).map(([id, label]) => (
                                  <button
                                    key={id}
                                    type="button"
                                    className={`equip-pill ${mcpSourceFilter === id ? "active" : ""}`}
                                    onClick={() => setMcpSourceFilter(id)}
                                  >
                                    {label}
                                  </button>
                                ))}
                              </div>
                              <div className="equip-bulk-actions">
                                <button
                                  type="button"
                                  className="btn-link"
                                  onClick={() => {
                                    setDraft((prev) => {
                                      const cur =
                                        prev.enabledMcps != null
                                          ? [...prev.enabledMcps]
                                          : allMcps.filter((m) => m.enabled).map((m) => m.id);
                                      for (const m of filteredMcps) {
                                        if (
                                          m.enabled &&
                                          !cur.some((x) => x.toLowerCase() === m.id.toLowerCase())
                                        ) {
                                          cur.push(m.id);
                                        }
                                      }
                                      return { ...prev, enabledMcps: cur };
                                    });
                                  }}
                                >
                                  {isVi ? "Chọn hết" : "Select all"}
                                </button>
                                <span className="equip-dot-sep">·</span>
                                <button
                                  type="button"
                                  className="btn-link"
                                  onClick={() =>
                                    setDraft((prev) => ({ ...prev, enabledMcps: [] }))
                                  }
                                >
                                  {isVi ? "Bỏ chọn" : "Clear"}
                                </button>
                              </div>
                            </div>
                          </div>

                          <div className="equip-list">
                            {filteredMcps.map((m) => {
                              const checked = equippedMcpIds.some(
                                (x) => x.toLowerCase() === m.id.toLowerCase(),
                              );
                              return (
                                <div
                                  key={`${m.kind}:${m.id}`}
                                  className={`equip-row ${checked ? "selected" : ""}`}
                                >
                                  <div className="equip-row-body">
                                    <div className="equip-row-title-row">
                                      <span className="equip-row-name mono">{m.id}</span>
                                      <span className="badge neutral" style={{ fontSize: 10 }}>
                                        {m.kind === "system" ? "System" : "External"}
                                      </span>
                                      <span className="equip-row-tool-meta mono">
                                        {m.toolCount != null
                                          ? `${m.toolCount} tools${m.kind === "external" ? " · lazy" : ""}`
                                          : m.transportLabel}
                                      </span>
                                      {!m.enabled && (
                                        <>
                                          <span className="badge warning" style={{ fontSize: 10 }}>
                                            {isVi ? "Đang tắt ở Settings" : "Off in Settings"}
                                          </span>
                                          <button
                                            type="button"
                                            className="btn-link"
                                            onClick={() => onOpenSettings("mcp")}
                                          >
                                            {isVi ? "Bật" : "Enable"}
                                          </button>
                                        </>
                                      )}
                                    </div>
                                    <div className="equip-row-desc">
                                      {m.description || (isVi ? "Chưa có mô tả." : "No description.")}
                                    </div>
                                  </div>
                                  <SwitchControl
                                    checked={checked}
                                    label={m.id}
                                    onChange={() => toggleMcp(m.id)}
                                  />
                                </div>
                              );
                            })}
                            {filteredMcps.length === 0 && (
                              <div className="equip-list-empty">
                                {isVi
                                  ? "Không tìm thấy MCP server phù hợp."
                                  : "No matching MCP servers."}
                              </div>
                            )}
                          </div>
                  </section>
                </div>
              )}

              {/* TAB 2: HỒ SƠ & HÀNH VI */}
              {subTab === "profile" && (
                <div className="agents-profile-wrap">
                  <div className="settings-section">
                    <div className="settings-section-title">
                      {isVi ? "Bản sắc" : "Identity"}
                    </div>
                    <div className="specialist-form-grid">
                      <label className="field">
                        <span>{isVi ? "Tên hiển thị" : "Display name"}</span>
                        <div className="row" style={{ gap: 8 }}>
                          <AgentIconPicker
                            value={draft.icon || "bot"}
                            isVi={isVi}
                            onChange={(next) => setDraft((prev) => ({ ...prev, icon: next }))}
                          />
                          <input
                            className="input"
                            style={{ flex: 1 }}
                            value={draft.name}
                            placeholder={isVi ? "Vd: Kỹ sư Backend" : "e.g. Backend Engineer"}
                            onChange={(e) => setDraft((prev) => ({ ...prev, name: e.target.value }))}
                          />
                        </div>
                      </label>
                      <label className="field">
                        <span>{isVi ? "Mã gọi nhanh (@handle)" : "Mention handle (@handle)"}</span>
                        <input
                          className="input mono"
                          value={draft.handle ?? ""}
                          placeholder="@kysu"
                          onChange={(e) =>
                            setDraft((prev) => ({ ...prev, handle: e.target.value }))
                          }
                        />
                      </label>
                    </div>
                    <label className="field" style={{ marginTop: 10 }}>
                      <span>{isVi ? "Mô tả ngắn chuyên môn" : "Short specialty summary"}</span>
                      <input
                        className="input"
                        value={draft.description ?? ""}
                        placeholder={
                          isVi
                            ? "Dùng để điều phối và hiển thị trên thẻ chọn Chuyên gia."
                            : "Used for routing and specialist selection."
                        }
                        onChange={(e) =>
                          setDraft((prev) => ({ ...prev, description: e.target.value }))
                        }
                      />
                    </label>
                  </div>

                  <div className="settings-section">
                    <div className="settings-section-title">
                      {isVi ? "Mô hình mặc định" : "Default Model"}
                    </div>
                    <div className="specialist-form-grid">
                      <label className="field">
                        <span>{isVi ? "Model mặc định" : "Default model"}</span>
                        <select
                          className="select"
                          value={draft.defaultModel ?? ""}
                          onChange={(e) =>
                            setDraft((prev) => ({
                              ...prev,
                              defaultModel: e.target.value || null,
                            }))
                          }
                        >
                          <option value="">
                            {isVi
                              ? `Theo mặc định hệ thống (${defaultModel})`
                              : `System default (${defaultModel})`}
                          </option>
                          {modelOptions.map((opt) => (
                            <option key={opt.id} value={opt.id}>
                              {opt.label}
                            </option>
                          ))}
                        </select>
                      </label>
                      <label className="field">
                        <span>{isVi ? "Mức suy luận (Effort)" : "Reasoning effort"}</span>
                        <select
                          className="select"
                          value={draft.defaultReasoningEffort ?? ""}
                          onChange={(e) =>
                            setDraft((prev) => ({
                              ...prev,
                              defaultReasoningEffort: e.target.value || null,
                            }))
                          }
                        >
                          <option value="">{isVi ? "Mặc định hệ thống" : "System default"}</option>
                          <option value="low">Low</option>
                          <option value="medium">Medium</option>
                          <option value="high">High</option>
                          <option value="xhigh">XHigh / Max</option>
                        </select>
                      </label>
                    </div>
                  </div>

                  <div className="settings-section">
                    <div className="settings-section-title">
                      {isVi ? "Chỉ dẫn chuyên môn (Instructions)" : "Specialist Instructions"}
                    </div>
                    <textarea
                      className="input"
                      style={{ width: "100%", minHeight: 150, lineHeight: 1.55, resize: "vertical" }}
                      value={draft.instructions ?? ""}
                      placeholder={
                        isVi
                          ? "Phong cách phản hồi, nguyên tắc chuyên môn, quy chuẩn đầu ra..."
                          : "Tone, specialist rules, output standards..."
                      }
                      onChange={(e) =>
                        setDraft((prev) => ({ ...prev, instructions: e.target.value }))
                      }
                    />
                  </div>

                  <div className="settings-section">
                    <div className="settings-section-title">
                      {isVi ? "Quyền hạn & Kênh mặc định" : "Permissions & Defaults"}
                    </div>
                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-label">
                          {isVi
                            ? "Cho phép chạy lệnh & sửa tệp (exec_command / apply_patch)"
                            : "Allow shell & patch tools (exec_command / apply_patch)"}
                        </div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "Tắt trên chuyên gia nội dung/nghiên cứu để ẩn toàn bộ schema công cụ shell khỏi prompt Turn 1."
                            : "Turn off for writing/research specialists to keep Turn-1 context clean."}
                        </div>
                      </div>
                      <SwitchControl
                        checked={Boolean(draft.allowExec)}
                        label="allowExec"
                        onChange={(next) => setDraft((prev) => ({ ...prev, allowExec: next }))}
                      />
                    </div>

                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-label">
                          {isVi
                            ? "Cho phép ủy quyền sang Chuyên gia khác (ask_agent)"
                            : "Allow delegation via ask_agent"}
                        </div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "Hỗ trợ gọi đồng bộ hoặc chạy nền (background: true) kèm Fan-in tự động về cuộc trò chuyện chính."
                            : "Supports both synchronous and background (Fan-in) delegation."}
                        </div>
                      </div>
                      <SwitchControl
                        checked={Boolean(draft.allowDelegate)}
                        label="allowDelegate"
                        onChange={(next) => setDraft((prev) => ({ ...prev, allowDelegate: next }))}
                      />
                    </div>

                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-label">
                          {isVi
                            ? "Đặt làm Chuyên gia mặc định trên Desktop"
                            : "Default Desktop Specialist"}
                        </div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "Được chọn sẵn khi mở cuộc trò chuyện mới không gắn dự án."
                            : "Pre-selected for new chats outside a project."}
                        </div>
                      </div>
                      <SwitchControl
                        checked={Boolean(draft.isDefault)}
                        label="isDefault"
                        onChange={(next) => setDraft((prev) => ({ ...prev, isDefault: next }))}
                      />
                    </div>

                    <div className="settings-row">
                      <div className="settings-row-info">
                        <div className="settings-row-label">
                          {isVi
                            ? "Đặt làm cổng chính trên Telegram"
                            : "Default Telegram Specialist"}
                        </div>
                        <div className="settings-row-desc">
                          {isVi
                            ? "Phụ trách tin nhắn Telegram mặc định khi chưa gõ /use <handle>."
                            : "Handles Telegram messages unless /use <handle> is used."}
                        </div>
                      </div>
                      <SwitchControl
                        checked={Boolean(draft.telegramDefault)}
                        label="telegramDefault"
                        onChange={(next) =>
                          setDraft((prev) => ({ ...prev, telegramDefault: next }))
                        }
                      />
                    </div>
                  </div>
                </div>
              )}

              {/* TAB 3: BỘ NHỚ RIÊNG */}
              {subTab === "memory" && (
                isCreating ? (
                  <div className="agents-memory-empty-state">
                    <StickyNote size={22} />
                    <p>
                      {isVi
                        ? "Hãy bấm “Tạo chuyên gia” trước để hệ thống khởi tạo thư mục bộ nhớ riêng."
                        : "Create this specialist first to initialize its isolated memory directory."}
                    </p>
                  </div>
                ) : (
                  <div className="agents-memory-card">
                    <div className="agents-memory-toolbar">
                      <div className="asst-settings-tabs" role="tablist">
                        <button
                          type="button"
                          role="tab"
                          aria-selected={agentMemTab === "preferences"}
                          className={`asst-settings-tab ${agentMemTab === "preferences" ? "active" : ""}`}
                          onClick={() => setAgentMemTab("preferences")}
                        >
                          <SlidersHorizontal size={13} />
                          <span>
                            {selectedAgent?.useRootMemory ? "preferences.md" : "playbook.md"}
                          </span>
                        </button>
                        <button
                          type="button"
                          role="tab"
                          aria-selected={agentMemTab === "notes"}
                          className={`asst-settings-tab ${agentMemTab === "notes" ? "active" : ""}`}
                          onClick={() => setAgentMemTab("notes")}
                        >
                          <StickyNote size={13} />
                          <span>notes.md</span>
                        </button>
                        <button
                          type="button"
                          role="tab"
                          aria-selected={agentMemTab === "archive"}
                          className={`asst-settings-tab ${agentMemTab === "archive" ? "active" : ""}`}
                          onClick={() => setAgentMemTab("archive")}
                        >
                          <Archive size={13} />
                          <span>archive.md</span>
                        </button>
                      </div>

                      <div className="row" style={{ gap: 8 }}>
                        <button
                          type="button"
                          className="btn eco-compact-btn"
                          onClick={() => {
                            setQuickOpen((prev) => !prev);
                            window.setTimeout(() => quickInputRef.current?.focus(), 40);
                          }}
                        >
                          <Plus size={13} />
                          <span>{isVi ? "Ghi nhớ nhanh" : "Quick note"}</span>
                        </button>
                        {agentMemTab !== "archive" && (
                          <>
                            <div className="asst-settings-tabs" role="tablist">
                              <button
                                type="button"
                                role="tab"
                                aria-selected={memViewMode === "preview"}
                                className={`asst-settings-tab ${memViewMode === "preview" ? "active" : ""}`}
                                onClick={() => setMemViewMode("preview")}
                              >
                                <Eye size={13} />
                              </button>
                              <button
                                type="button"
                                role="tab"
                                aria-selected={memViewMode === "edit"}
                                className={`asst-settings-tab ${memViewMode === "edit" ? "active" : ""}`}
                                onClick={() => setMemViewMode("edit")}
                              >
                                <Pencil size={13} />
                              </button>
                            </div>
                            <button
                              type="button"
                              className="btn primary eco-compact-btn"
                              disabled={savingMem || !isAgentMemDirty}
                              onClick={() => void handleSaveAgentMemory()}
                            >
                              <Save size={13} />
                              <span>{isVi ? "Lưu (⌘S)" : "Save (⌘S)"}</span>
                            </button>
                          </>
                        )}
                      </div>
                    </div>

                    {quickOpen && (
                      <div className="agents-quick-note-bar">
                        <input
                          ref={quickInputRef}
                          className="input"
                          style={{ flex: 1, height: 32 }}
                          placeholder={
                            isVi
                              ? `Ghi chú nhanh cho ${selectedAgent?.name ?? "chuyên gia"}...`
                              : `Quick note for ${selectedAgent?.name ?? "specialist"}...`
                          }
                          value={quickNote}
                          onChange={(e) => setQuickNote(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") void handleQuickRemember();
                            if (e.key === "Escape") setQuickOpen(false);
                          }}
                        />
                        <button
                          type="button"
                          className="btn primary eco-compact-btn"
                          onClick={() => void handleQuickRemember()}
                        >
                          {isVi ? "Thêm" : "Add"}
                        </button>
                      </div>
                    )}

                    {agentMemTab === "archive" || memViewMode === "preview" ? (
                      <div
                        className="assistant-preview-wrap"
                        onDoubleClick={() => {
                          if (agentMemTab !== "archive") setMemViewMode("edit");
                        }}
                      >
                        {activeAgentMemContent.trim() ? (
                          <MarkdownView content={activeAgentMemContent} />
                        ) : (
                          <div className="assistant-empty-doc">
                            <p>
                              {isVi
                                ? `Tệp ${activeAgentMemFile} đang trống.`
                                : `${activeAgentMemFile} is empty.`}
                            </p>
                          </div>
                        )}
                      </div>
                    ) : (
                      <textarea
                        className="input mono agents-memory-editor"
                        value={agentMemDraft[agentMemTab]}
                        onChange={(e) =>
                          setAgentMemDraft((prev) => ({
                            ...prev,
                            [agentMemTab]: e.target.value,
                          }))
                        }
                      />
                    )}

                    <footer className="assistant-doc-footer">
                      <span>
                        {activeAgentMemFile} · {countLines(activeAgentMemContent)}{" "}
                        {isVi ? "dòng" : "lines"} · {countWords(activeAgentMemContent)}{" "}
                        {isVi ? "từ" : "words"}
                      </span>
                      <span>
                        {agentMemTab === "archive" ? (
                          isVi ? "Tệp lưu trữ chỉ đọc (quyền 0600)" : "Read-only archive (mode 0600)"
                        ) : (
                          <>
                            <kbd className="assistant-kbd">⌘S</kbd> {isVi ? "để lưu" : "to save"}
                          </>
                        )}
                      </span>
                    </footer>
                  </div>
                )
              )}
            </div>
          </>
        )}
      </section>
    </div>
  );
}
