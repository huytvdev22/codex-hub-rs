import { useCallback, useEffect, useRef, useState } from "react";
import { AssistantChatTab } from "../components/AssistantChatTab";
import { AssistantConfig, hubApi, ModelItem } from "../lib/api";
import type { SettingsSectionId } from "./SettingsPage";

export function ChatPage({
  isActive = true,
  initialThreadId,
  onConsumeInitialThread,
  initialAgentId,
  onConsumeInitialAgent,
  onNavigateAssistantTab,
  onOpenSettings,
  onBusyChange,
  onActiveThreadChange,
  unreadThreadIds,
  notify,
}: {
  isActive?: boolean;
  initialThreadId?: string | null;
  onConsumeInitialThread?: () => void;
  initialAgentId?: string | null;
  onConsumeInitialAgent?: () => void;
  onNavigateAssistantTab?: (tab: "agents" | "memory" | "schedules" | "settings") => void;
  onOpenSettings?: (section: SettingsSectionId) => void;
  onBusyChange?: (busy: boolean) => void;
  onActiveThreadChange?: (threadId: string | null) => void;
  unreadThreadIds?: string[];
  notify: (msg: string) => void;
}) {
  const [cfg, setCfg] = useState<AssistantConfig>({
    enabled: true,
    defaultModel: "gemini/auto",
    defaultReasoningEffort: null,
    personaPrompt: null,
    maxHistoryTurns: 20,
    securityFullAccess: false,
  });
  const [models, setModels] = useState<ModelItem[]>([]);
  const mountedOnceRef = useRef(false);

  const loadMeta = useCallback(async () => {
    try {
      const [a, mdl] = await Promise.all([
        hubApi.getAssistant(),
        hubApi.listModels().catch(() => ({ data: [] })),
      ]);
      setCfg({
        enabled: a.enabled,
        defaultModel: a.defaultModel,
        defaultReasoningEffort: a.defaultReasoningEffort ?? null,
        personaPrompt: a.personaPrompt,
        maxHistoryTurns: a.maxHistoryTurns,
        codexMcpEnabled: Boolean(a.codexMcpEnabled),
        memoryEnabled: a.memoryEnabled ?? true,
        skillsEnabled: a.skillsEnabled ?? true,
        learningToolsEnabled: a.learningToolsEnabled ?? true,
        securityFullAccess: Boolean(a.securityFullAccess),
      });
      setModels(mdl.data);
    } catch {
      // Giữ cấu hình mặc định nếu gateway chưa sẵn sàng.
    }
  }, []);

  useEffect(() => {
    void loadMeta();
  }, [loadMeta]);

  useEffect(() => {
    if (!mountedOnceRef.current) {
      mountedOnceRef.current = true;
      return;
    }
    if (isActive) {
      void loadMeta();
    }
  }, [isActive, loadMeta]);

  return (
    <AssistantChatTab
      fullBleed
      isActive={isActive}
      onBusyChange={onBusyChange}
      onActiveThreadChange={onActiveThreadChange}
      unreadThreadIds={unreadThreadIds}
      models={models}
      defaultModel={cfg.defaultModel}
      defaultReasoningEffort={cfg.defaultReasoningEffort ?? null}
      securityFullAccess={Boolean(cfg.securityFullAccess)}
      initialThreadId={initialThreadId}
      onConsumeInitialThread={onConsumeInitialThread}
      initialAgentId={initialAgentId}
      onConsumeInitialAgent={onConsumeInitialAgent}
      onNavigateAssistantTab={onNavigateAssistantTab}
      onOpenSettings={onOpenSettings}
      onRefreshConfig={loadMeta}
      notify={notify}
    />
  );
}
