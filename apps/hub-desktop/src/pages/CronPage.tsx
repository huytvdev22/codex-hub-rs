import { useCallback, useEffect, useState } from "react";
import { CalendarClock } from "lucide-react";
import { AssistantSchedulesTab } from "../components/AssistantSchedulesTab";
import { AgentProfileItem, hubApi, ModelItem } from "../lib/api";
import { useI18n } from "../lib/i18n";

export function CronPage({
  onOpenCronThread,
  notify,
}: {
  onOpenCronThread: (scheduleId: string) => void;
  notify: (msg: string) => void;
}) {
  const { lang } = useI18n();
  const isVi = lang === "vi";

  const [models, setModels] = useState<ModelItem[]>([]);
  const [agents, setAgents] = useState<AgentProfileItem[]>([]);
  const [defaultModel, setDefaultModel] = useState("gemini/auto");
  const [counts, setCounts] = useState<{ enabled: number; total: number }>({
    enabled: 0,
    total: 0,
  });

  const loadMeta = useCallback(async () => {
    try {
      const [cfg, mdl, agRes] = await Promise.all([
        hubApi.getAssistant().catch(() => null),
        hubApi.listModels().catch(() => ({ data: [] })),
        hubApi.listAssistantAgents().catch(() => ({ data: [] })),
      ]);
      if (cfg?.defaultModel) setDefaultModel(cfg.defaultModel);
      setModels(mdl.data);
      setAgents(agRes.data);
    } catch (e) {
      notify((e as Error).message);
    }
  }, [notify]);

  useEffect(() => {
    void loadMeta();
  }, [loadMeta]);

  return (
    <div className="cron-page-shell">
      <header className="cron-page-header">
        <div className="cron-page-title-wrap">
          <div className="cron-page-icon" aria-hidden="true">
            <CalendarClock size={18} strokeWidth={1.8} />
          </div>
          <div>
            <div className="row" style={{ gap: 8 }}>
              <h1 className="cron-page-title">
                {isVi ? "Lịch chạy tự động (Cron)" : "Automated Schedules (Cron)"}
              </h1>
              <span className="badge neutral mono">
                {counts.enabled}/{counts.total} {isVi ? "đang bật" : "active"}
              </span>
            </div>
            <p className="cron-page-sub">
              {isVi
                ? "Hẹn giờ giao việc định kỳ cho từng chuyên gia, chạy pre-script Node.js và gửi báo cáo về Desktop hoặc Telegram."
                : "Schedule recurring jobs for specialists, run Node.js pre-scripts, and deliver reports to Desktop or Telegram."}
            </p>
          </div>
        </div>
      </header>

      <div className="cron-page-scroll">
        <div className="cron-page-inner">
          <div className="assistant-doc-card wide">
            <AssistantSchedulesTab
              embedded
              models={models}
              agents={agents}
              defaultModel={defaultModel}
              onCountChange={(enabled, total) => setCounts({ enabled, total })}
              onOpenCronThread={onOpenCronThread}
              notify={notify}
            />
          </div>
        </div>
      </div>
    </div>
  );
}
