import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import type { DashboardStreamState } from "../lib/api";
import { useI18n } from "../lib/i18n";
import { AppRoute, DashboardPage } from "./DashboardPage";
import { MonitoringPage } from "./MonitoringPage";
import type { SettingsSectionId } from "./SettingsPage";

export type MonitorTab = "overview" | "usage" | "performance" | "diagnostics";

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
  const { t } = useI18n();
  const [tab, setTab] = useState<MonitorTab>("overview");
  const [refreshSeq, setRefreshSeq] = useState(0);
  const [streamState, setStreamState] = useState<DashboardStreamState>("connecting");
  const [diagDeepLink, setDiagDeepLink] = useState<{
    tab: "usage" | "performance" | "diagnostics";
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

  const streamBadgeClass =
    streamState === "live"
      ? "ready"
      : streamState === "polling" || streamState === "connecting"
        ? "cooldown"
        : "error";
  const streamBadgeText =
    streamState === "live"
      ? t("dash.streamLive")
      : streamState === "polling"
        ? t("dash.streamPolling")
        : streamState === "connecting"
          ? t("dash.streamConnecting")
          : t("dash.streamOffline");

  return (
    <div className="page-container">
      <div className="monitor-header">
        <div>
          <h1 className="page-title">{t("nav.monitor")}</h1>
          <p className="page-desc">{t("monitor.desc")}</p>
        </div>
        <div className="monitor-header-controls">
          <div className="tabs" role="tablist" aria-label={t("nav.monitor")}>
            {(["overview", "usage", "performance", "diagnostics"] as MonitorTab[]).map((k) => (
              <button
                key={k}
                type="button"
                role="tab"
                aria-selected={tab === k}
                className={`tab-btn ${tab === k ? "active" : ""}`}
                onClick={() => setTab(k)}
              >
                {k === "overview"
                  ? t("monitor.tabOverview")
                  : k === "usage"
                    ? "Usage"
                    : k === "performance"
                      ? "Performance"
                      : "Diagnostics"}
              </button>
            ))}
          </div>
          {tab === "overview" && (
            <span className={`badge ${streamBadgeClass}`}>
              <span className="dot-live" /> {streamBadgeText}
            </span>
          )}
          <button
            type="button"
            className="btn"
            style={{ height: 32 }}
            onClick={() => setRefreshSeq((s) => s + 1)}
          >
            <RefreshCw size={13} /> {t("common.refresh")}
          </button>
        </div>
      </div>

      {tab === "overview" ? (
        <DashboardPage
          embedded
          refreshSeq={refreshSeq}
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
          refreshSeq={refreshSeq}
          activeTabOverride={tab}
          notify={notify}
          deepLink={diagDeepLink}
          onConsumeDeepLink={() => setDiagDeepLink(null)}
        />
      )}
    </div>
  );
}
