import { useEffect, useState } from "react";
import { Activity, BarChart3, Gauge, Stethoscope, Users } from "lucide-react";
import type { DashboardStreamState } from "../lib/api";
import { useI18n } from "../lib/i18n";
import { AppRoute, DashboardPage } from "./DashboardPage";
import { MonitoringPage } from "./MonitoringPage";
import type { SettingsSectionId } from "./SettingsPage";

export type MonitorTab = "overview" | "profiles" | "usage" | "performance" | "diagnostics";

export function MonitorPage({
  notify,
  gatewayStartupError,
  deepLink,
  onConsumeDeepLink,
  onNavigate,
  onOpenSettings,
}: {
  notify: (msg: string) => void;
  gatewayStartupError?: string | null;
  deepLink?: { tab: MonitorTab; diagId?: string } | null;
  onConsumeDeepLink?: () => void;
  onNavigate: (route: AppRoute) => void;
  onOpenSettings: (section: SettingsSectionId) => void;
}) {
  const { lang, t } = useI18n();
  const isVi = lang === "vi";
  const [tab, setTab] = useState<MonitorTab>("overview");
  const [streamState, setStreamState] = useState<DashboardStreamState>("live");
  const [diagDeepLink, setDiagDeepLink] = useState<{
    tab: Exclude<MonitorTab, "overview">;
    diagId?: string;
  } | null>(null);

  useEffect(() => {
    if (!deepLink) return;
    setTab(deepLink.tab);
    if (deepLink.tab !== "overview") {
      setDiagDeepLink({ tab: deepLink.tab, diagId: deepLink.diagId });
    }
    onConsumeDeepLink?.();
  }, [deepLink, onConsumeDeepLink]);

  const openDiagnostic = (rpId: string) => {
    setTab("diagnostics");
    setDiagDeepLink({ tab: "diagnostics", diagId: rpId });
  };

  // Chỉ hiện badge SSE khi mất/đang kết nối lại (Calm UI: khỏe thì im lặng).
  const showSseWarning = tab === "overview" && streamState !== "live";
  const streamBadgeClass =
    streamState === "polling" || streamState === "connecting" ? "warning" : "error";
  const streamBadgeText =
    streamState === "polling"
      ? t("dash.streamPolling")
      : streamState === "connecting"
        ? t("dash.streamConnecting")
        : t("dash.streamOffline");

  const tabs: Array<{ id: MonitorTab; label: string; icon: typeof Activity }> = [
    { id: "overview", label: t("monitor.tabOverview"), icon: Activity },
    { id: "profiles", label: "Profiles", icon: Users },
    { id: "usage", label: isVi ? "Mức sử dụng" : "Usage", icon: BarChart3 },
    { id: "performance", label: isVi ? "Hiệu năng" : "Performance", icon: Gauge },
    { id: "diagnostics", label: isVi ? "Chẩn đoán" : "Diagnostics", icon: Stethoscope },
  ];

  return (
    <div className="page-container">
      <div className="monitor-header">
        <div>
          <h1 className="page-title">{t("nav.monitor")}</h1>
          <p className="page-desc">
            {isVi
              ? "Tổng quan trực tiếp gateway, trạng thái & hạn mức profiles, mức sử dụng, hiệu năng và chẩn đoán."
              : t("monitor.desc")}
          </p>
        </div>
        <div className="monitor-header-controls">
          {showSseWarning && (
            <span className={`badge ${streamBadgeClass}`}>
              <span className="dot-live" /> {streamBadgeText}
            </span>
          )}
          <div className="asst-settings-tabs" role="tablist" aria-label={t("nav.monitor")}>
            {tabs.map((item) => {
              const Icon = item.icon;
              return (
                <button
                  key={item.id}
                  type="button"
                  role="tab"
                  aria-selected={tab === item.id}
                  className={`asst-settings-tab ${tab === item.id ? "active" : ""}`}
                  onClick={() => setTab(item.id)}
                >
                  <Icon size={14} />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </div>
        </div>
      </div>

      {tab === "overview" ? (
        <DashboardPage
          embedded
          onStreamStateChange={setStreamState}
          notify={notify}
          gatewayStartupError={gatewayStartupError}
          onNavigate={onNavigate}
          onOpenSettings={onOpenSettings}
          onOpenMonitoringTab={(nextTab) => setTab(nextTab)}
          onOpenDiagnostic={openDiagnostic}
        />
      ) : (
        <MonitoringPage
          embedded
          activeTabOverride={tab}
          onSwitchTab={setTab}
          onOpenSettings={onOpenSettings}
          notify={notify}
          deepLink={diagDeepLink}
          onConsumeDeepLink={() => setDiagDeepLink(null)}
        />
      )}
    </div>
  );
}
