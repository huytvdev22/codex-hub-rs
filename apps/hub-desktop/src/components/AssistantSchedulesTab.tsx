import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Check,
  Clock,
  ExternalLink,
  Pencil,
  Play,
  Plus,
  ShieldAlert,
  Trash2,
  X,
} from "lucide-react";
import { AgentIcon } from "./AgentIcon";
import {
  AgentProfileItem,
  hubApi,
  ModelItem,
  ScheduleEntryItem,
  UpsertSchedulePayload,
} from "../lib/api";
import { useI18n } from "../lib/i18n";

const PRESETS = [
  { labelVi: "Mỗi sáng 08:00", labelEn: "Daily 08:00", expr: "0 8 * * *" },
  { labelVi: "Mỗi 2 giờ", labelEn: "Every 2h", expr: "every 2h" },
  { labelVi: "Mỗi thứ Hai 09:00", labelEn: "Mondays 09:00", expr: "0 9 * * 1" },
];

const EMPTY_FORM: UpsertSchedulePayload = {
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

function formatTime(ms?: number | null, isVi = true): string {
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

export function AssistantSchedulesTab({
  models,
  agents = [],
  defaultModel,
  embedded = false,
  onCountChange,
  onOpenCronThread,
  notify,
}: {
  models: ModelItem[];
  agents?: AgentProfileItem[];
  defaultModel: string;
  embedded?: boolean;
  onCountChange?: (enabledCount: number, totalCount: number) => void;
  onOpenCronThread: (scheduleId: string) => void;
  notify: (msg: string) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";

  const [items, setItems] = useState<ScheduleEntryItem[]>([]);
  const [runningId, setRunningId] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const [formOpen, setFormOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [form, setForm] = useState<UpsertSchedulePayload>(EMPTY_FORM);
  const [saving, setSaving] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await hubApi.listSchedules();
      setItems(res.data);
    } catch (e) {
      notify(t("assistant.cron.loadErr").replace("{e}", (e as Error).message));
    }
  }, [notify, t]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    onCountChange?.(items.filter((x) => x.enabled).length, items.length);
  }, [items, onCountChange]);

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

  const openCreate = () => {
    setEditingId(null);
    setForm({ ...EMPTY_FORM, model: defaultModel || null });
    setFormOpen(true);
  };

  const openEdit = (entry: ScheduleEntryItem) => {
    setEditingId(entry.id);
    setForm({
      title: entry.title,
      cronOrTime: entry.cronOrTime,
      timezone: entry.timezone || "Asia/Ho_Chi_Minh",
      prompt: entry.prompt,
      model: entry.model ?? null,
      agentId: entry.agentId ?? null,
      preScript: entry.preScript ?? null,
      preCommand: entry.preCommand ?? null,
      targetThreadId: entry.targetThreadId ?? null,
      deliveryMode: entry.deliveryMode || "telegram",
      deliveryChatId: entry.deliveryChatId ?? null,
      deliveryTopicId: entry.deliveryTopicId ?? null,
      graceMinutes: entry.graceMinutes ?? 15,
      allowExec: Boolean(entry.allowExec),
      enabled: entry.enabled,
    });
    setFormOpen(true);
  };

  const handleSave = async () => {
    if (!form.title.trim() || !form.cronOrTime.trim() || !form.prompt.trim()) {
      notify(t("assistant.cron.requiredErr"));
      return;
    }
    setSaving(true);
    try {
      const payload: UpsertSchedulePayload = {
        ...form,
        title: form.title.trim(),
        cronOrTime: form.cronOrTime.trim(),
        timezone: form.timezone?.trim() || "Asia/Ho_Chi_Minh",
        prompt: form.prompt.trim(),
        model: form.model?.trim() || null,
        agentId: form.agentId?.trim() || null,
        preScript: form.preScript?.trim() || null,
        preCommand: form.preCommand?.trim() || null,
        targetThreadId: form.targetThreadId?.trim() || null,
        graceMinutes: Math.max(0, Number(form.graceMinutes) || 15),
      };
      if (editingId) {
        await hubApi.updateSchedule(editingId, payload);
      } else {
        await hubApi.createSchedule(payload);
      }
      setFormOpen(false);
      setEditingId(null);
      notify(t("assistant.cron.saved"));
      await load();
    } catch (e) {
      notify(t("assistant.cron.saveErr").replace("{e}", (e as Error).message));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <div className={embedded ? "cron-header-flat" : "card between"} style={{ flexWrap: "wrap", gap: 10 }}>
        <div>
          <strong>{t("assistant.cron.title")}</strong>
          <div style={{ fontSize: 12, color: "var(--text-tertiary)", marginTop: 2 }}>
            {t("assistant.cron.desc")}
          </div>
        </div>
        <div className="row" style={{ gap: 8 }}>
          <button type="button" className="btn primary" onClick={openCreate}>
            <Plus size={14} /> {t("assistant.cron.addBtn")}
          </button>
        </div>
      </div>

      {formOpen && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="between">
            <strong>
              {editingId ? t("assistant.cron.editTitle") : t("assistant.cron.createTitle")}
            </strong>
            <button
              type="button"
              className="chat-icon-btn"
              onClick={() => {
                setFormOpen(false);
                setEditingId(null);
              }}
            >
              <X size={15} />
            </button>
          </div>

          <div className="row" style={{ gap: 6 }}>
            <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
              {t("assistant.cron.presets")}:
            </span>
            {PRESETS.map((p) => (
              <button
                key={p.expr}
                type="button"
                className="chat-pill"
                onClick={() => setForm((f) => ({ ...f, cronOrTime: p.expr }))}
              >
                {isVi ? p.labelVi : p.labelEn}
              </button>
            ))}
          </div>

          <div className="cron-form-grid">
            <label className="cron-field">
              <span>{t("assistant.cron.colTitle")}</span>
              <input
                className="input"
                placeholder={isVi ? "Ví dụ: Điểm tin sáng" : "e.g. Morning Digest"}
                value={form.title}
                onChange={(e) => setForm((f) => ({ ...f, title: e.target.value }))}
              />
            </label>
            <label className="cron-field">
              <span>{t("assistant.cron.colExpr")}</span>
              <input
                className="input mono"
                placeholder="0 8 * * * | every 2h"
                value={form.cronOrTime}
                onChange={(e) => setForm((f) => ({ ...f, cronOrTime: e.target.value }))}
              />
            </label>
            <label className="cron-field">
              <span>Timezone</span>
              <input
                className="input mono"
                value={form.timezone ?? "Asia/Ho_Chi_Minh"}
                onChange={(e) => setForm((f) => ({ ...f, timezone: e.target.value }))}
              />
            </label>
            <label className="cron-field">
              <span>{isVi ? "Giao cho Chuyên gia" : "Assigned Specialist"}</span>
              <select
                className="select"
                value={form.agentId ?? ""}
                onChange={(e) => setForm((f) => ({ ...f, agentId: e.target.value || null }))}
              >
                <option value="">
                  {isVi
                    ? `Chuyên gia mặc định${defaultAgent ? ` (${defaultAgent.name})` : ""}`
                    : `Default Specialist${defaultAgent ? ` (${defaultAgent.name})` : ""}`}
                </option>
                {agents.map((ag) => (
                  <option key={ag.id} value={ag.id}>
                    {ag.name} ({ag.handle})
                  </option>
                ))}
              </select>
            </label>
            <label className="cron-field">
              <span>{t("assistant.defaultModel")}</span>
              <select
                className="select"
                value={form.model ?? ""}
                onChange={(e) => setForm((f) => ({ ...f, model: e.target.value || null }))}
              >
                <option value="">{t("assistant.effortDefault")}</option>
                {modelOptions.map((opt) => (
                  <option key={opt.id} value={opt.id}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
            <label className="cron-field">
              <span>preScript (.mjs)</span>
              <input
                className="input mono"
                placeholder="check-metrics.mjs"
                value={form.preScript ?? ""}
                onChange={(e) => setForm((f) => ({ ...f, preScript: e.target.value || null }))}
              />
            </label>
            <label className="cron-field">
              <span>{t("assistant.cron.deliveryMode")}</span>
              <select
                className="select"
                value={form.deliveryMode ?? "telegram"}
                onChange={(e) => setForm((f) => ({ ...f, deliveryMode: e.target.value }))}
              >
                <option value="telegram">Telegram</option>
                <option value="desktop_only">Desktop only</option>
              </select>
            </label>
            <label className="cron-field">
              <span>{t("assistant.cron.graceMin")}</span>
              <input
                className="input mono"
                type="number"
                min={0}
                max={1440}
                value={form.graceMinutes ?? 15}
                onChange={(e) =>
                  setForm((f) => ({ ...f, graceMinutes: Number(e.target.value) || 0 }))
                }
              />
            </label>
          </div>

          <label className="cron-field">
            <span>Prompt</span>
            <textarea
              className="input"
              rows={3}
              style={{ height: "auto", padding: 10 }}
              placeholder={
                isVi
                  ? "Ví dụ: Tóm tắt ngắn gọn công việc cần ưu tiên hôm nay."
                  : "e.g. Summarize top priorities for today."
              }
              value={form.prompt}
              onChange={(e) => setForm((f) => ({ ...f, prompt: e.target.value }))}
            />
          </label>

          <div className="row" style={{ gap: 18, fontSize: 13 }}>
            <div className="row" style={{ gap: 8 }}>
              <button
                type="button"
                role="switch"
                aria-checked={form.enabled}
                aria-label={t("assistant.enabled")}
                className={`ui-switch ${form.enabled ? "checked" : ""}`}
                onClick={() => setForm((f) => ({ ...f, enabled: !f.enabled }))}
              >
                <span className="ui-switch-thumb" />
              </button>
              <span>{t("assistant.enabled")}</span>
            </div>
            <div className="row" style={{ gap: 8, color: "var(--warning)" }}>
              <button
                type="button"
                role="switch"
                aria-checked={form.allowExec}
                aria-label={t("assistant.cron.allowExec")}
                className={`ui-switch ${form.allowExec ? "checked" : ""}`}
                onClick={() => setForm((f) => ({ ...f, allowExec: !f.allowExec }))}
              >
                <span className="ui-switch-thumb" />
              </button>
              <ShieldAlert size={13} /> <span>{t("assistant.cron.allowExec")}</span>
            </div>
          </div>

          {form.allowExec && (
            <div className="alert-item">
              {t("assistant.cron.allowExecWarn")}
            </div>
          )}

          <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
            <button
              type="button"
              className="btn"
              onClick={() => {
                setFormOpen(false);
                setEditingId(null);
              }}
            >
              {t("common.cancel")}
            </button>
            <button
              type="button"
              className="btn primary"
              disabled={saving}
              onClick={() => void handleSave()}
            >
              <Check size={14} /> {saving ? t("ecosystem.saving") : t("common.save")}
            </button>
          </div>
        </div>
      )}

      <div className="card table-wrap">
        {items.length === 0 ? (
          <div style={{ fontSize: 13, color: "var(--text-tertiary)", padding: "8px 0" }}>
            {t("assistant.cron.empty")}
          </div>
        ) : (
          <table className="table">
            <thead>
              <tr>
                <th>{t("assistant.cron.colTitle")}</th>
                <th>{t("assistant.cron.colExpr")}</th>
                <th>{t("assistant.cron.colNext")}</th>
                <th>{t("assistant.cron.colStatus")}</th>
                <th>{t("assistant.cron.colActions")}</th>
              </tr>
            </thead>
            <tbody>
              {items.map((job) => {
                const statusBadge =
                  job.lastStatus === "ok"
                    ? "ready"
                    : job.lastStatus === "error"
                      ? "error"
                      : job.lastStatus === "skipped"
                        ? "warning"
                        : "neutral";
                return (
                  <tr key={job.id}>
                    <td>
                      <div style={{ fontWeight: 500 }}>{job.title}</div>
                      <div className="row" style={{ gap: 5, marginTop: 3 }}>
                        {(() => {
                          const ag =
                            agents.find(
                              (a) => a.id === (job.agentId || defaultAgent?.id || ""),
                            ) ?? null;
                          return ag ? (
                            <span className="badge ready" style={{ gap: 4 }} title={ag.handle}>
                              <AgentIcon icon={ag.icon} size={11} /> <span>{ag.name}</span>
                            </span>
                          ) : job.agentId ? (
                            <span className="badge ready mono">@{job.agentId}</span>
                          ) : null;
                        })()}
                        <span className="badge neutral">{job.deliveryMode}</span>
                        {job.allowExec && (
                          <span className="badge warning">
                            <ShieldAlert size={10} /> exec
                          </span>
                        )}
                        {job.preScript && <span className="badge neutral mono">{job.preScript}</span>}
                        {job.preCommand && (
                          <span className="badge neutral mono" title={job.preCommand}>
                            preCmd
                          </span>
                        )}
                        {job.targetThreadId && (
                          <span className="badge ready mono" title={job.targetThreadId}>
                            reply:thread
                          </span>
                        )}
                      </div>
                      {job.lastError && (
                        <div style={{ fontSize: 11, color: "var(--danger)", marginTop: 4 }}>
                          {job.lastError}
                        </div>
                      )}
                    </td>
                    <td className="mono">
                      <div>{job.cronOrTime}</div>
                      <div style={{ fontSize: 11, color: "var(--text-tertiary)" }}>
                        {job.timezone}
                      </div>
                    </td>
                    <td className="mono" style={{ fontSize: 12 }}>
                      <Clock size={11} style={{ verticalAlign: "-1px" }} />{" "}
                      {formatTime(job.nextRunAtMs, isVi)}
                    </td>
                    <td>
                      <div className="row" style={{ gap: 8, flexWrap: "nowrap" }}>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={job.enabled}
                          className={`ui-switch ${job.enabled ? "checked" : ""}`}
                          title={job.enabled ? t("setup.pause") : t("setup.resume")}
                          onClick={async () => {
                            try {
                              await hubApi.toggleSchedule(job.id, !job.enabled);
                              await load();
                            } catch (e) {
                              notify((e as Error).message);
                            }
                          }}
                        >
                          <span className="ui-switch-thumb" />
                        </button>
                        {job.lastStatus && (
                          <span className={`badge ${statusBadge}`}>{job.lastStatus}</span>
                        )}
                        {job.failureStreak > 0 && (
                          <span className="badge error">×{job.failureStreak}</span>
                        )}
                      </div>
                    </td>
                    <td>
                      <div className="row" style={{ gap: 5, flexWrap: "nowrap" }}>
                        <button
                          type="button"
                          className="cron-icon-btn"
                          title={t("assistant.cron.runNow")}
                          disabled={runningId === job.id}
                          onClick={async () => {
                            setRunningId(job.id);
                            try {
                              await hubApi.runScheduleNow(job.id);
                              notify(t("assistant.cron.runOk").replace("{title}", job.title));
                              await load();
                            } catch (e) {
                              notify(t("assistant.cron.runErr").replace("{e}", (e as Error).message));
                            } finally {
                              setRunningId(null);
                            }
                          }}
                        >
                          <Play size={12} />
                        </button>
                        <button
                          type="button"
                          className="cron-icon-btn"
                          title={t("assistant.cron.openResult")}
                          onClick={() => onOpenCronThread(job.id)}
                        >
                          <ExternalLink size={12} />
                        </button>
                        <button
                          type="button"
                          className="cron-icon-btn"
                          title={t("ecosystem.edit")}
                          onClick={() => openEdit(job)}
                        >
                          <Pencil size={12} />
                        </button>
                        {confirmDeleteId === job.id ? (
                          <>
                            <button
                              type="button"
                              className="btn danger"
                              style={{ height: 28, fontSize: 12 }}
                              onClick={async () => {
                                try {
                                  await hubApi.deleteSchedule(job.id);
                                  setConfirmDeleteId(null);
                                  notify(t("assistant.cron.deleted"));
                                  await load();
                                } catch (e) {
                                  notify((e as Error).message);
                                }
                              }}
                            >
                              {t("assistant.confirmDelete")}
                            </button>
                            <button
                              type="button"
                              className="btn"
                              style={{ height: 28, fontSize: 12 }}
                              onClick={() => setConfirmDeleteId(null)}
                            >
                              {t("common.cancel")}
                            </button>
                          </>
                        ) : (
                          <button
                            type="button"
                            className="cron-icon-btn danger"
                            title={t("assistant.deleteThread")}
                            onClick={() => setConfirmDeleteId(job.id)}
                          >
                            <Trash2 size={12} />
                          </button>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
