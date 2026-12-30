import { useCallback, useEffect, useMemo, useState } from "react";
import {
  CalendarClock,
  ChevronDown,
  Clock,
  FolderOpen,
  MessageSquare,
  Play,
  Plus,
  Save,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { AgentIcon } from "../components/AgentIcon";
import {
  AgentProfileItem,
  hubApi,
  ModelItem,
  ScheduleEntryItem,
  UpsertSchedulePayload,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

type CronFilterMode = "all" | "enabled" | "paused";

const EMPTY_DRAFT: UpsertSchedulePayload = {
  title: "",
  cronOrTime: "0 8 * * *",
  timezone: "Asia/Ho_Chi_Minh",
  prompt: "",
  model: null,
  agentId: null,
  preScript: null,
  preCommand: null,
  targetThreadId: null,
  deliveryMode: "telegram",
  deliveryChatId: null,
  deliveryTopicId: null,
  graceMinutes: 15,
  allowExec: false,
  enabled: true,
};

function buildOneTimePlusOneHourIso(): string {
  const d = new Date(Date.now() + 60 * 60 * 1000);
  d.setSeconds(0, 0);
  const pad = (n: number) => String(n).padStart(2, "0");
  const offsetMin = -d.getTimezoneOffset();
  const sign = offsetMin >= 0 ? "+" : "-";
  const abs = Math.abs(offsetMin);
  const tz = `${sign}${pad(Math.floor(abs / 60))}:${pad(abs % 60)}`;
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}:00${tz}`;
}

function humanizeSchedule(expr: string, isVi: boolean): string {
  const s = (expr || "").trim();
  if (!s) return isVi ? "Chưa nhập biểu thức lịch chạy" : "No schedule expression yet";

  const everyMatch = s.match(/^every\s+(\d+)\s*([smhd])$/i);
  if (everyMatch) {
    const unitMapVi: Record<string, string> = { s: "giây", m: "phút", h: "giờ", d: "ngày" };
    const unitMapEn: Record<string, string> = { s: "sec", m: "min", h: "hr", d: "day" };
    const u = everyMatch[2].toLowerCase();
    return isVi
      ? `Lặp lại mỗi ${everyMatch[1]} ${unitMapVi[u] ?? u}`
      : `Every ${everyMatch[1]} ${unitMapEn[u] ?? u}`;
  }

  const isoMatch = s.match(/^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/);
  if (isoMatch) {
    return isVi
      ? `Một lần · ${isoMatch[3]}/${isoMatch[2]}/${isoMatch[1]} lúc ${isoMatch[4]}:${isoMatch[5]}`
      : `Once · ${isoMatch[1]}-${isoMatch[2]}-${isoMatch[3]} at ${isoMatch[4]}:${isoMatch[5]}`;
  }

  const parts = s.split(/\s+/);
  if (parts.length === 5) {
    const [min, hr, dom, mon, dow] = parts;
    const isNum = (v: string) => /^\d+$/.test(v);
    if (isNum(min) && isNum(hr)) {
      const hh = hr.padStart(2, "0");
      const mm = min.padStart(2, "0");
      if (dom === "*" && mon === "*" && dow === "*") {
        return isVi ? `Hằng ngày lúc ${hh}:${mm}` : `Daily at ${hh}:${mm}`;
      }
      const dayVi: Record<string, string> = {
        "0": "Chủ Nhật",
        "1": "Thứ Hai",
        "2": "Thứ Ba",
        "3": "Thứ Tư",
        "4": "Thứ Năm",
        "5": "Thứ Sáu",
        "6": "Thứ Bảy",
        "7": "Chủ Nhật",
      };
      const dayEn: Record<string, string> = {
        "0": "Sunday",
        "1": "Monday",
        "2": "Tuesday",
        "3": "Wednesday",
        "4": "Thursday",
        "5": "Friday",
        "6": "Saturday",
        "7": "Sunday",
      };
      if (dom === "*" && mon === "*" && dayVi[dow]) {
        return isVi
          ? `Mỗi ${dayVi[dow]} lúc ${hh}:${mm}`
          : `Every ${dayEn[dow]} at ${hh}:${mm}`;
      }
    }
  }

  return isVi ? `Biểu thức Cron: ${s}` : `Cron expression: ${s}`;
}

function shortHumanSchedule(expr: string, isVi: boolean): string {
  const full = humanizeSchedule(expr, isVi);
  if (isVi) {
    return full
      .replace("Lặp lại mỗi ", "Mỗi ")
      .replace("Hằng ngày lúc ", "Hằng ngày · ")
      .replace("Một lần · ", "1 lần · ");
  }
  return full.replace("Daily at ", "Daily · ").replace("Once · ", "Once · ");
}

function formatDateTime(ms?: number | null, isVi = true): string {
  if (!ms) return "—";
  try {
    return new Date(ms).toLocaleString(isVi ? "vi-VN" : "en-US", {
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return "—";
  }
}

function jobToDraft(job: ScheduleEntryItem): UpsertSchedulePayload {
  return {
    title: job.title,
    cronOrTime: job.cronOrTime,
    timezone: job.timezone || "Asia/Ho_Chi_Minh",
    prompt: job.prompt,
    model: job.model ?? null,
    agentId: job.agentId ?? null,
    preScript: job.preScript ?? null,
    preCommand: job.preCommand ?? null,
    targetThreadId: job.targetThreadId ?? null,
    deliveryMode: job.deliveryMode || "telegram",
    deliveryChatId: job.deliveryChatId ?? null,
    deliveryTopicId: job.deliveryTopicId ?? null,
    graceMinutes: job.graceMinutes ?? 15,
    allowExec: Boolean(job.allowExec),
    enabled: job.enabled,
  };
}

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

export function CronPage({
  onOpenCronThread,
  notify,
}: {
  onOpenCronThread: (scheduleId: string) => void;
  notify: (msg: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";

  const [jobs, setJobs] = useState<ScheduleEntryItem[]>([]);
  const [models, setModels] = useState<ModelItem[]>([]);
  const [agents, setAgents] = useState<AgentProfileItem[]>([]);
  const [defaultModel, setDefaultModel] = useState("gemini/auto");
  const [loading, setLoading] = useState(true);

  const [query, setQuery] = useState("");
  const [filterMode, setFilterMode] = useState<CronFilterMode>("all");
  const [selectedId, setSelectedId] = useState<string>("");
  const [isCreating, setIsCreating] = useState(false);
  const [draft, setDraft] = useState<UpsertSchedulePayload>(EMPTY_DRAFT);
  const [advOpen, setAdvOpen] = useState(false);

  const [saving, setSaving] = useState(false);
  const [toggling, setToggling] = useState(false);
  const [runningId, setRunningId] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);

  const loadSchedules = useCallback(
    async (preferId?: string) => {
      try {
        const res = await hubApi.listSchedules();
        setJobs(res.data);
        setSelectedId((prev) => {
          if (preferId && res.data.some((j) => j.id === preferId)) return preferId;
          if (prev && res.data.some((j) => j.id === prev)) return prev;
          return res.data[0]?.id ?? "";
        });
      } catch (e) {
        notify(t("assistant.cron.loadErr").replace("{e}", (e as Error).message));
      }
    },
    [notify, t],
  );

  const loadAll = useCallback(async () => {
    try {
      const [schedRes, cfg, mdl, agRes] = await Promise.all([
        hubApi.listSchedules().catch(() => ({ data: [] })),
        hubApi.getAssistant().catch(() => null),
        hubApi.listModels().catch(() => ({ data: [] })),
        hubApi.listAssistantAgents().catch(() => ({ data: [] })),
      ]);
      setJobs(schedRes.data);
      if (cfg?.defaultModel) setDefaultModel(cfg.defaultModel);
      setModels(mdl.data);
      setAgents(agRes.data);
      setSelectedId((prev) => {
        if (prev && schedRes.data.some((j) => j.id === prev)) return prev;
        return schedRes.data[0]?.id ?? "";
      });
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setLoading(false);
    }
  }, [notify]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    const onAgentsUpdated = () => {
      void hubApi
        .listAssistantAgents()
        .then((res) => setAgents(res.data))
        .catch(() => {});
    };
    window.addEventListener("codex-hub:agents-updated", onAgentsUpdated);
    return () => {
      window.removeEventListener("codex-hub:agents-updated", onAgentsUpdated);
    };
  }, []);

  const selectedJob = useMemo(
    () => (isCreating ? null : jobs.find((j) => j.id === selectedId) ?? jobs[0] ?? null),
    [isCreating, jobs, selectedId],
  );

  useEffect(() => {
    if (!isCreating && selectedJob) {
      setDraft(jobToDraft(selectedJob));
      setConfirmDelete(false);
      if (selectedJob.preScript || selectedJob.preCommand || selectedJob.allowExec) {
        setAdvOpen(true);
      }
    }
  }, [isCreating, selectedJob]);

  const defaultAgent = useMemo(
    () => agents.find((a) => a.isDefault) ?? agents[0] ?? null,
    [agents],
  );

  const modelOptions = useMemo(() => {
    const map = new Map<string, string>();
    for (const m of models) {
      if (m.enabled) map.set(m.id, `${m.display_name} (${m.id})`);
    }
    if (defaultModel && !map.has(defaultModel)) map.set(defaultModel, defaultModel);
    return Array.from(map.entries()).map(([id, label]) => ({ id, label }));
  }, [models, defaultModel]);

  const enabledCount = useMemo(() => jobs.filter((j) => j.enabled).length, [jobs]);
  const pausedCount = jobs.length - enabledCount;

  const filteredJobs = useMemo(() => {
    const q = query.trim().toLowerCase();
    return jobs.filter((j) => {
      if (filterMode === "enabled" && !j.enabled) return false;
      if (filterMode === "paused" && j.enabled) return false;
      if (!q) return true;
      const ag = agents.find((a) => a.id === (j.agentId || defaultAgent?.id || ""));
      return (
        j.title.toLowerCase().includes(q) ||
        j.cronOrTime.toLowerCase().includes(q) ||
        j.prompt.toLowerCase().includes(q) ||
        (ag?.name.toLowerCase().includes(q) ?? false) ||
        (ag?.handle.toLowerCase().includes(q) ?? false)
      );
    });
  }, [agents, defaultAgent, filterMode, jobs, query]);

  const isDirty = useMemo(() => {
    if (isCreating) return Boolean(draft.title.trim() || draft.prompt.trim());
    if (!selectedJob) return false;
    const orig = jobToDraft(selectedJob);
    const norm = (v: unknown) => (v == null ? "" : String(v).trim());
    return (
      norm(draft.title) !== norm(orig.title) ||
      norm(draft.cronOrTime) !== norm(orig.cronOrTime) ||
      norm(draft.timezone) !== norm(orig.timezone) ||
      Number(draft.graceMinutes ?? 15) !== Number(orig.graceMinutes ?? 15) ||
      norm(draft.agentId) !== norm(orig.agentId) ||
      norm(draft.model) !== norm(orig.model) ||
      norm(draft.deliveryMode) !== norm(orig.deliveryMode) ||
      norm(draft.deliveryChatId) !== norm(orig.deliveryChatId) ||
      norm(draft.deliveryTopicId) !== norm(orig.deliveryTopicId) ||
      norm(draft.targetThreadId) !== norm(orig.targetThreadId) ||
      norm(draft.prompt) !== norm(orig.prompt) ||
      norm(draft.preScript) !== norm(orig.preScript) ||
      norm(draft.preCommand) !== norm(orig.preCommand) ||
      Boolean(draft.allowExec) !== Boolean(orig.allowExec)
    );
  }, [draft, isCreating, selectedJob]);

  const startCreateNew = () => {
    setIsCreating(true);
    setConfirmDelete(false);
    setAdvOpen(false);
    setDraft({
      ...EMPTY_DRAFT,
      model: null,
      agentId: null,
      enabled: true,
    });
  };

  const handleSave = useCallback(async () => {
    if (!draft.title.trim() || !draft.cronOrTime.trim() || !draft.prompt.trim()) {
      notify(t("assistant.cron.requiredErr"));
      return;
    }
    setSaving(true);
    try {
      const payload: UpsertSchedulePayload = {
        ...draft,
        title: draft.title.trim(),
        cronOrTime: draft.cronOrTime.trim(),
        timezone: draft.timezone?.trim() || "Asia/Ho_Chi_Minh",
        prompt: draft.prompt.trim(),
        model: draft.model?.trim() || null,
        agentId: draft.agentId?.trim() || null,
        preScript: draft.preScript?.trim() || null,
        preCommand: draft.preCommand?.trim() || null,
        targetThreadId: draft.targetThreadId?.trim() || null,
        deliveryMode: draft.deliveryMode || "telegram",
        deliveryChatId: draft.deliveryChatId != null && Number.isFinite(Number(draft.deliveryChatId))
          ? Number(draft.deliveryChatId)
          : null,
        deliveryTopicId:
          draft.deliveryTopicId != null && Number.isFinite(Number(draft.deliveryTopicId))
            ? Number(draft.deliveryTopicId)
            : null,
        graceMinutes: Math.max(0, Number(draft.graceMinutes) || 0),
        allowExec: Boolean(draft.allowExec),
        enabled: Boolean(draft.enabled),
      };
      if (isCreating || !selectedJob) {
        const created = await hubApi.createSchedule(payload);
        setIsCreating(false);
        await loadSchedules(created.id);
      } else {
        const updated = await hubApi.updateSchedule(selectedJob.id, payload);
        await loadSchedules(updated.id);
      }
      notify(t("assistant.cron.saved"));
    } catch (e) {
      notify(t("assistant.cron.saveErr").replace("{e}", (e as Error).message));
    } finally {
      setSaving(false);
    }
  }, [draft, isCreating, loadSchedules, notify, selectedJob, t]);

  const handleToggleEnabled = async () => {
    if (isCreating || !selectedJob) {
      setDraft((prev) => ({ ...prev, enabled: !prev.enabled }));
      return;
    }
    setToggling(true);
    try {
      const next = !selectedJob.enabled;
      await hubApi.toggleSchedule(selectedJob.id, next);
      setDraft((prev) => ({ ...prev, enabled: next }));
      await loadSchedules(selectedJob.id);
      notify(
        next
          ? isVi
            ? "Đã bật lịch chạy."
            : "Schedule enabled."
          : isVi
            ? "Đã tạm dừng lịch chạy."
            : "Schedule paused.",
      );
    } catch (e) {
      notify((e as Error).message);
    } finally {
      setToggling(false);
    }
  };

  const handleRunNow = async () => {
    if (!selectedJob) return;
    setRunningId(selectedJob.id);
    try {
      await hubApi.runScheduleNow(selectedJob.id);
      notify(t("assistant.cron.runOk").replace("{title}", selectedJob.title));
      await loadSchedules(selectedJob.id);
    } catch (e) {
      notify(t("assistant.cron.runErr").replace("{e}", (e as Error).message));
    } finally {
      setRunningId(null);
    }
  };

  const handleDelete = async () => {
    if (!selectedJob) return;
    if (!confirmDelete) {
      setConfirmDelete(true);
      return;
    }
    try {
      await hubApi.deleteSchedule(selectedJob.id);
      setConfirmDelete(false);
      notify(t("assistant.cron.deleted"));
      const remaining = jobs.filter((j) => j.id !== selectedJob.id);
      setJobs(remaining);
      setSelectedId(remaining[0]?.id ?? "");
    } catch (e) {
      notify((e as Error).message);
    }
  };

  // Phím tắt ⌘S / Ctrl+S
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s")) return;
      e.preventDefault();
      if (isCreating || isDirty) void handleSave();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleSave, isCreating, isDirty]);

  const humanText = humanizeSchedule(draft.cronOrTime, isVi);
  const advTags: string[] = [];
  if (draft.preScript?.trim()) advTags.push(draft.preScript.trim());
  if (draft.preCommand?.trim()) advTags.push("preCmd");
  if (draft.allowExec) advTags.push("allowExec");

  const statusMeta = useMemo(() => {
    if (isCreating) {
      return { cls: "neutral", text: isVi ? "Bản nháp" : "Draft" };
    }
    if (!selectedJob) return { cls: "neutral", text: "" };
    if (selectedJob.lastStatus === "error" || selectedJob.failureStreak > 0) {
      return {
        cls: "error",
        text: isVi
          ? `Lỗi ×${selectedJob.failureStreak || 1}`
          : `Error ×${selectedJob.failureStreak || 1}`,
      };
    }
    if (selectedJob.enabled) {
      return { cls: "ready", text: isVi ? "Đang bật" : "Active" };
    }
    return { cls: "neutral", text: isVi ? "Tạm dừng" : "Paused" };
  }, [isCreating, isVi, selectedJob]);

  return (
    <div className="cron-workspace">
      {/* Cột trái: Danh sách lịch chạy */}
      <aside className="cron-rail" aria-label={isVi ? "Danh sách lịch chạy" : "Schedules"}>
        <div className="cron-rail-top">
          <div className="assistant-search-wrap">
            <Search size={14} className="assistant-search-icon" />
            <input
              className="input assistant-search-input"
              placeholder={isVi ? "Tìm lịch chạy..." : "Search schedules..."}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
            {query && (
              <button
                type="button"
                className="assistant-search-clear"
                aria-label={isVi ? "Xóa tìm kiếm" : "Clear search"}
                onClick={() => setQuery("")}
              >
                <X size={12} />
              </button>
            )}
          </div>

          <div className="equip-filter-pills">
            {(
              [
                ["all", isVi ? `Tất cả (${jobs.length})` : `All (${jobs.length})`],
                ["enabled", isVi ? `Đang bật (${enabledCount})` : `Active (${enabledCount})`],
                ["paused", isVi ? `Tạm dừng (${pausedCount})` : `Paused (${pausedCount})`],
              ] as Array<[CronFilterMode, string]>
            ).map(([id, label]) => (
              <button
                key={id}
                type="button"
                className={`equip-pill ${filterMode === id ? "active" : ""}`}
                onClick={() => setFilterMode(id)}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        <div className="agents-rail-section-head" style={{ padding: "8px 12px 2px" }}>
          <span className="specialist-col-label">
            {isVi ? `LỊCH CHẠY (${jobs.length})` : `SCHEDULES (${jobs.length})`}
          </span>
          <button type="button" className="agents-create-btn" onClick={startCreateNew}>
            <Plus size={12} />
            <span>{isVi ? "Tạo mới" : "New"}</span>
          </button>
        </div>

        <div className="cron-roster-list">
          {filteredJobs.map((job) => {
            const active = !isCreating && selectedJob?.id === job.id;
            const ag =
              agents.find((a) => a.id === (job.agentId || defaultAgent?.id || "")) ?? null;
            const dotCls =
              job.lastStatus === "error" || job.failureStreak > 0
                ? "error"
                : job.enabled
                  ? "ready"
                  : "paused";
            return (
              <button
                key={job.id}
                type="button"
                title={job.title}
                className={`cron-roster-item ${active ? "active" : ""}`}
                onClick={() => {
                  setIsCreating(false);
                  setSelectedId(job.id);
                }}
              >
                <div className="cron-roster-title-row">
                  <div className="cron-roster-title-left">
                    <span className={`cron-status-dot ${dotCls}`} aria-hidden="true" />
                    <span className="cron-roster-name">{job.title}</span>
                  </div>
                  {job.failureStreak > 0 && (
                    <span className="badge error" style={{ fontSize: 10, padding: "1px 6px" }}>
                      ×{job.failureStreak}
                    </span>
                  )}
                </div>
                <div className="cron-roster-sub">{shortHumanSchedule(job.cronOrTime, isVi)}</div>
                <div className="cron-roster-meta">
                  {ag && (
                    <span className="cron-meta-chip">
                      <AgentIcon icon={ag.icon} size={11} />
                      <span>{ag.name}</span>
                    </span>
                  )}
                  <span className="cron-meta-chip muted">
                    {job.deliveryMode === "telegram" ? "Telegram" : "Desktop"}
                  </span>
                  {job.allowExec && <span className="badge warning" style={{ fontSize: 10 }}>exec</span>}
                </div>
              </button>
            );
          })}

          {filteredJobs.length === 0 && !loading && (
            <div className="agents-rail-empty">
              {isVi ? "Không có lịch chạy phù hợp." : "No matching schedules."}
            </div>
          )}
        </div>

        <div className="assistant-sidebar-footer" style={{ padding: "8px 12px 10px" }}>
          <FolderOpen size={13} />
          <span className="mono">~/.codex-hub/schedules.json</span>
        </div>
      </aside>

      {/* Cột phải: Chi tiết & Soạn thảo (1 header sticky duy nhất) */}
      <section className="cron-main">
        {!isCreating && !selectedJob ? (
          <div className="cron-empty-wrap">
            <div className="agents-memory-empty-state">
              <CalendarClock size={26} />
              <p>
                {isVi
                  ? "Chưa có lịch chạy tự động nào. Tạo lịch đầu tiên để giao việc định kỳ cho chuyên gia."
                  : "No automated schedules yet. Create one to run recurring tasks."}
              </p>
              <button type="button" className="btn primary" onClick={startCreateNew}>
                <Plus size={14} />
                <span>{isVi ? "Tạo lịch mới" : "Create schedule"}</span>
              </button>
            </div>
          </div>
        ) : (
          <>
            <header className="agents-header">
              <div className="agents-header-inner">
              <div className="agents-header-left">
                <span className="agents-header-icon-box" aria-hidden="true">
                  <CalendarClock size={18} strokeWidth={1.8} />
                </span>
                <div className="agents-header-meta">
                  <div className="agents-header-title-row">
                    <h1 className="agents-header-title">
                      {isCreating
                        ? draft.title.trim() || (isVi ? "Lịch chạy mới" : "New Schedule")
                        : draft.title || selectedJob?.title}
                    </h1>
                    {statusMeta.text && (
                      <span className={`badge ${statusMeta.cls}`}>{statusMeta.text}</span>
                    )}
                    {isDirty && (
                      <span className="badge warning">{isVi ? "Chưa lưu" : "Unsaved"}</span>
                    )}
                  </div>
                  <div className="agents-header-sub">
                    {humanText} · <span className="mono">{draft.timezone || "Asia/Ho_Chi_Minh"}</span>
                  </div>
                </div>
              </div>

              <div className="agents-header-actions">
                <div className="cron-header-switch-wrap">
                  <SwitchControl
                    checked={Boolean(isCreating ? draft.enabled : selectedJob?.enabled)}
                    disabled={toggling}
                    label={isVi ? "Bật hoặc tạm dừng lịch chạy" : "Toggle schedule"}
                    onChange={() => void handleToggleEnabled()}
                  />
                  <span className="cron-header-switch-label">
                    {(isCreating ? draft.enabled : selectedJob?.enabled)
                      ? isVi
                        ? "Đang bật"
                        : "Active"
                      : isVi
                        ? "Tạm dừng"
                        : "Paused"}
                  </span>
                </div>

                {!isCreating && selectedJob && (
                  <>
                    <button
                      type="button"
                      className="btn"
                      disabled={runningId === selectedJob.id}
                      onClick={() => void handleRunNow()}
                    >
                      <Play size={13} />
                      <span>
                        {runningId === selectedJob.id
                          ? isVi
                            ? "Đang chạy..."
                            : "Running..."
                          : isVi
                            ? "Chạy ngay"
                            : "Run now"}
                      </span>
                    </button>
                    <button
                      type="button"
                      className="btn"
                      onClick={() => onOpenCronThread(selectedJob.id)}
                    >
                      <MessageSquare size={13} />
                      <span>{isVi ? "Mở Chat" : "Open Chat"}</span>
                    </button>
                    <button
                      type="button"
                      className={`btn ${confirmDelete ? "danger" : ""}`}
                      onClick={() => void handleDelete()}
                    >
                      <Trash2 size={13} />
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
                  </>
                )}

                <button
                  type="button"
                  className="btn primary"
                  disabled={saving || (!isCreating && !isDirty)}
                  onClick={() => void handleSave()}
                >
                  <Save size={13} />
                  <span>
                    {saving
                      ? isVi
                        ? "Đang lưu..."
                        : "Saving..."
                      : isCreating
                        ? isVi
                          ? "Tạo lịch"
                          : "Create"
                        : isVi
                          ? "Lưu thay đổi"
                          : "Save changes"}
                  </span>
                </button>
              </div>
              </div>
            </header>

            <div className="agents-scroll" key={isCreating ? "cron-create" : selectedJob?.id ?? "cron"}>
              <div className="cron-detail-stack">
                {/* Dải trạng thái lần chạy */}
                {isCreating ? (
                  <div className="cron-health-strip">
                    <span className="cron-health-hint">
                      {isVi
                        ? "Chọn biểu thức lịch biểu, chuyên gia phụ trách và nội dung prompt rồi bấm Tạo lịch."
                        : "Configure schedule expression, specialist, and prompt, then click Create."}
                    </span>
                  </div>
                ) : selectedJob?.lastError ? (
                  <div className="cron-health-strip error">
                    <div className="cron-health-error-body">
                      <div className="cron-health-error-title">
                        {isVi
                          ? `Lần chạy gần nhất gặp lỗi (${formatDateTime(selectedJob.lastRunAtMs, isVi)})`
                          : `Last run failed (${formatDateTime(selectedJob.lastRunAtMs, isVi)})`}
                      </div>
                      <div className="cron-health-error-msg">{selectedJob.lastError}</div>
                    </div>
                    <div className="cron-health-stats mono">
                      {isVi ? "Lỗi liên tiếp" : "Streak"}: {selectedJob.failureStreak} ·{" "}
                      {isVi ? "Đã chạy" : "Runs"}: {selectedJob.runCount}
                    </div>
                  </div>
                ) : (
                  <div className="cron-health-strip">
                    <div className="cron-health-metrics">
                      <span>
                        {isVi ? "Lần chạy kế:" : "Next run:"}{" "}
                        <strong>{formatDateTime(selectedJob?.nextRunAtMs, isVi)}</strong>
                      </span>
                      <span>
                        {isVi ? "Gần nhất:" : "Last run:"}{" "}
                        <strong>{formatDateTime(selectedJob?.lastRunAtMs, isVi)}</strong>
                      </span>
                      <span>
                        {isVi ? "Tổng số lần:" : "Total runs:"}{" "}
                        <strong className="mono">{selectedJob?.runCount ?? 0}</strong>
                      </span>
                    </div>
                    <span
                      className={`badge ${selectedJob?.lastStatus === "ok" ? "ready" : "neutral"}`}
                    >
                      {selectedJob?.lastStatus === "ok"
                        ? isVi
                          ? "Ổn định"
                          : "Healthy"
                        : isVi
                          ? "Chưa chạy"
                          : "Pending"}
                    </span>
                  </div>
                )}

                {/* Card 1: Lịch biểu & Thời gian */}
                <section className="settings-section cron-card">
                  <div className="cron-card-head">
                    <div>
                      <div className="settings-section-title">
                        {isVi ? "Lịch biểu & Thời gian" : "Schedule & Timing"}
                      </div>
                      <div className="cron-card-sub">
                        {isVi
                          ? "Hỗ trợ Cron 5 trường, chu kỳ every Xm/Xh hoặc mốc giờ một lần ISO-8601."
                          : "Supports 5-field cron, intervals (every Xm/Xh), or one-time ISO-8601 timestamps."}
                      </div>
                    </div>
                    <div className="cron-preset-row">
                      <button
                        type="button"
                        className="equip-pill"
                        onClick={() => setDraft((f) => ({ ...f, cronOrTime: "0 8 * * *" }))}
                      >
                        {isVi ? "Hằng ngày 08:00" : "Daily 08:00"}
                      </button>
                      <button
                        type="button"
                        className="equip-pill"
                        onClick={() => setDraft((f) => ({ ...f, cronOrTime: "every 2h" }))}
                      >
                        {isVi ? "Mỗi 2 giờ" : "Every 2h"}
                      </button>
                      <button
                        type="button"
                        className="equip-pill"
                        onClick={() => setDraft((f) => ({ ...f, cronOrTime: "0 9 * * 1" }))}
                      >
                        {isVi ? "Thứ Hai 09:00" : "Mon 09:00"}
                      </button>
                      <button
                        type="button"
                        className="equip-pill"
                        onClick={() =>
                          setDraft((f) => ({ ...f, cronOrTime: buildOneTimePlusOneHourIso() }))
                        }
                      >
                        {isVi ? "Một lần +1h" : "Once +1h"}
                      </button>
                    </div>
                  </div>

                  <label className="field">
                    <span>{isVi ? "Tên lịch chạy" : "Schedule title"}</span>
                    <input
                      className="input"
                      placeholder={
                        isVi ? "Vd: Điểm tin sáng 08:00" : "e.g. Morning Tech Digest"
                      }
                      value={draft.title}
                      onChange={(e) => setDraft((f) => ({ ...f, title: e.target.value }))}
                    />
                  </label>

                  <div className="cron-timing-grid">
                    <label className="field cron-span-6">
                      <span>
                        {isVi ? "Biểu thức Cron / Chu kỳ / Mốc giờ" : "Cron / Interval / Timestamp"}
                      </span>
                      <input
                        className="input mono"
                        placeholder="0 8 * * * | every 2h"
                        value={draft.cronOrTime}
                        onChange={(e) =>
                          setDraft((f) => ({ ...f, cronOrTime: e.target.value }))
                        }
                      />
                    </label>
                    <label className="field cron-span-4">
                      <span>{isVi ? "Múi giờ" : "Timezone"}</span>
                      <input
                        className="input mono"
                        value={draft.timezone ?? "Asia/Ho_Chi_Minh"}
                        onChange={(e) => setDraft((f) => ({ ...f, timezone: e.target.value }))}
                      />
                    </label>
                    <label className="field cron-span-2">
                      <span>{isVi ? "Bù trễ (phút)" : "Grace (min)"}</span>
                      <input
                        className="input mono"
                        type="number"
                        min={0}
                        max={1440}
                        value={draft.graceMinutes ?? 15}
                        onChange={(e) =>
                          setDraft((f) => ({
                            ...f,
                            graceMinutes: Math.max(0, Number(e.target.value) || 0),
                          }))
                        }
                      />
                    </label>
                  </div>

                  <div className="cron-human-preview">
                    <Clock size={14} />
                    <span>{humanText}</span>
                  </div>
                </section>

                {/* Card 2: Chuyên gia & Kênh giao báo cáo */}
                <section className="settings-section cron-card">
                  <div className="settings-section-title">
                    {isVi ? "Chuyên gia & Kênh giao báo cáo" : "Specialist & Delivery"}
                  </div>
                  <div className="cron-three-grid">
                    <label className="field">
                      <span>{isVi ? "Giao cho Chuyên gia" : "Assigned Specialist"}</span>
                      <select
                        className="select"
                        value={draft.agentId ?? ""}
                        onChange={(e) =>
                          setDraft((f) => ({ ...f, agentId: e.target.value || null }))
                        }
                      >
                        <option value="">
                          {isVi
                            ? `Mặc định${defaultAgent ? ` (${defaultAgent.name})` : ""}`
                            : `Default${defaultAgent ? ` (${defaultAgent.name})` : ""}`}
                        </option>
                        {agents.map((ag) => (
                          <option key={ag.id} value={ag.id}>
                            {ag.name} ({ag.handle})
                          </option>
                        ))}
                      </select>
                    </label>
                    <label className="field">
                      <span>{isVi ? "Model ghi đè" : "Model override"}</span>
                      <select
                        className="select"
                        value={draft.model ?? ""}
                        onChange={(e) =>
                          setDraft((f) => ({ ...f, model: e.target.value || null }))
                        }
                      >
                        <option value="">
                          {isVi ? "Theo mặc định chuyên gia" : "Specialist default"}
                        </option>
                        {modelOptions.map((opt) => (
                          <option key={opt.id} value={opt.id}>
                            {opt.label}
                          </option>
                        ))}
                      </select>
                    </label>
                    <label className="field">
                      <span>{isVi ? "Kênh giao kết quả" : "Delivery channel"}</span>
                      <select
                        className="select"
                        value={draft.deliveryMode ?? "telegram"}
                        onChange={(e) =>
                          setDraft((f) => ({ ...f, deliveryMode: e.target.value }))
                        }
                      >
                        <option value="telegram">
                          {isVi ? "Telegram + Desktop" : "Telegram + Desktop"}
                        </option>
                        <option value="desktop_only">
                          {isVi ? "Chỉ lưu trên Desktop" : "Desktop only"}
                        </option>
                      </select>
                    </label>
                  </div>

                  {draft.deliveryMode === "telegram" && (
                    <div className="specialist-form-grid">
                      <label className="field">
                        <span>{isVi ? "Telegram Chat ID (tùy chọn)" : "Telegram Chat ID (optional)"}</span>
                        <input
                          className="input mono"
                          placeholder={isVi ? "Để trống = chat mặc định" : "Blank = default chat"}
                          value={draft.deliveryChatId ?? ""}
                          onChange={(e) => {
                            const raw = e.target.value.trim();
                            setDraft((f) => ({
                              ...f,
                              deliveryChatId: raw ? Number(raw) || null : null,
                            }));
                          }}
                        />
                      </label>
                      <label className="field">
                        <span>{isVi ? "Topic ID (tùy chọn)" : "Topic ID (optional)"}</span>
                        <input
                          className="input mono"
                          placeholder={isVi ? "Forum topic ID (nếu có)" : "Forum topic ID"}
                          value={draft.deliveryTopicId ?? ""}
                          onChange={(e) => {
                            const raw = e.target.value.trim();
                            setDraft((f) => ({
                              ...f,
                              deliveryTopicId: raw ? Number(raw) || null : null,
                            }));
                          }}
                        />
                      </label>
                    </div>
                  )}

                  <label className="field">
                    <span>
                      {isVi ? "Trả lời vào Thread ID (tùy chọn)" : "Reply to Thread ID (optional)"}
                    </span>
                    <input
                      className="input mono"
                      placeholder={
                        isVi
                          ? "Để trống = thread riêng assistant:cron:<id>"
                          : "Blank = dedicated thread assistant:cron:<id>"
                      }
                      value={draft.targetThreadId ?? ""}
                      onChange={(e) =>
                        setDraft((f) => ({ ...f, targetThreadId: e.target.value || null }))
                      }
                    />
                  </label>
                </section>

                {/* Card 3: Nội dung Prompt */}
                <section className="settings-section cron-card">
                  <div className="between">
                    <div className="settings-section-title">
                      {isVi ? "Nội dung Prompt" : "Prompt"}
                    </div>
                    <span className="mono" style={{ fontSize: 11, color: "var(--text-tertiary)" }}>
                      {draft.prompt.length} {isVi ? "ký tự" : "chars"}
                    </span>
                  </div>
                  <textarea
                    className="input"
                    style={{ width: "100%", minHeight: 132, lineHeight: 1.55, resize: "vertical" }}
                    placeholder={
                      isVi
                        ? "Mô tả rõ việc cần làm mỗi khi đến giờ chạy..."
                        : "Describe what the specialist should do on each run..."
                    }
                    value={draft.prompt}
                    onChange={(e) => setDraft((f) => ({ ...f, prompt: e.target.value }))}
                  />
                  <div className="cron-card-sub">
                    {isVi
                      ? "Mỗi lượt chạy dùng đúng bộ nhớ & đồ nghề (Skills / MCP) riêng của chuyên gia được giao."
                      : "Each run uses the assigned specialist's own memory, skills, and MCP allowlist."}
                  </div>
                </section>

                {/* Card 4: Nâng cao (Thu gọn) */}
                <section className="cron-adv-card">
                  <button
                    type="button"
                    className="cron-adv-toggle"
                    aria-expanded={advOpen}
                    onClick={() => setAdvOpen((prev) => !prev)}
                  >
                    <div className="cron-adv-title-wrap">
                      <span className="settings-section-title" style={{ margin: 0 }}>
                        {isVi
                          ? "Tiền xử lý & Quyền hạn (Nâng cao)"
                          : "Pre-processing & Permissions (Advanced)"}
                      </span>
                      <span className="cron-adv-summary mono">
                        {advTags.length > 0
                          ? `· ${advTags.join(" · ")}`
                          : isVi
                            ? "· Mặc định (tắt exec)"
                            : "· Default (exec off)"}
                      </span>
                    </div>
                    <ChevronDown
                      size={16}
                      style={{
                        transform: advOpen ? "rotate(180deg)" : "rotate(0deg)",
                        transition: "transform 150ms ease",
                        color: "var(--text-tertiary)",
                      }}
                    />
                  </button>

                  {advOpen && (
                    <div className="cron-adv-body">
                      <div className="specialist-form-grid">
                        <label className="field">
                          <span>Pre-script Node.js (.mjs)</span>
                          <input
                            className="input mono"
                            placeholder="fetch-metrics.mjs"
                            value={draft.preScript ?? ""}
                            onChange={(e) =>
                              setDraft((f) => ({ ...f, preScript: e.target.value || null }))
                            }
                          />
                        </label>
                        <label className="field">
                          <span>Pre-command (shell)</span>
                          <input
                            className="input mono"
                            placeholder={
                              isVi ? "Cần bật allowExec bên dưới" : "Requires allowExec below"
                            }
                            value={draft.preCommand ?? ""}
                            onChange={(e) =>
                              setDraft((f) => ({ ...f, preCommand: e.target.value || null }))
                            }
                          />
                        </label>
                      </div>

                      <div className="settings-row">
                        <div className="settings-row-info">
                          <div className="settings-row-label">
                            {isVi
                              ? "Cho phép chạy lệnh & sửa tệp (allowExec)"
                              : "Allow shell & file edits (allowExec)"}
                          </div>
                          <div className="settings-row-desc">
                            {isVi
                              ? "Chỉ bật khi lịch chạy thực sự cần chạy lệnh shell cục bộ."
                              : "Enable only when this job needs local shell execution."}
                          </div>
                        </div>
                        <SwitchControl
                          checked={Boolean(draft.allowExec)}
                          label="allowExec"
                          onChange={(next) => setDraft((f) => ({ ...f, allowExec: next }))}
                        />
                      </div>
                    </div>
                  )}
                </section>
              </div>
            </div>
          </>
        )}
      </section>
    </div>
  );
}
