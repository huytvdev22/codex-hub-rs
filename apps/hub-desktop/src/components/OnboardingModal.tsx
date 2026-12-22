import { useEffect, useState } from "react";
import { CheckCircle2, Download, Plug, Sparkles } from "lucide-react";
import { DetectedBrowser, hubApi } from "../lib/api";
import { Lang, useI18n } from "../lib/i18n";

export function OnboardingModal({
  autoStart,
  onChangeAutoStart,
  onChangeLang,
  onComplete,
  notify,
}: {
  autoStart: boolean;
  onChangeAutoStart: (next: boolean) => void;
  onChangeLang: (lang: Lang) => void;
  onComplete: () => void;
  notify: (msg: string) => void;
}) {
  const { lang, t } = useI18n();
  const [browsers, setBrowsers] = useState<DetectedBrowser[]>([]);
  const [codexConnected, setCodexConnected] = useState(false);
  const [lowResource, setLowResource] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);

  useEffect(() => {
    void Promise.all([
      hubApi.listBrowsers().catch(() => ({ data: [] })),
      hubApi.getCodexStatus().catch(() => null),
      hubApi.getSettings().catch(() => null),
    ]).then(([bRes, cRes, sRes]) => {
      setBrowsers(bRes.data);
      if (cRes) setCodexConnected(cRes.connected);
      if (sRes) setLowResource(sRes.lowResource.enabled);
    });
  }, []);

  const installBrowser = async () => {
    setBusy("browser");
    try {
      const b = await hubApi.installBrowser();
      setBrowsers([b]);
      notify(`Đã cài ${b.displayName}`);
    } catch (e) {
      notify(`Lỗi: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  };

  const connectCodex = async () => {
    setBusy("codex");
    try {
      await hubApi.connectCodex(true, "compatibility-v1");
      setCodexConnected(true);
      notify("Đã kết nối Codex CLI tới Gateway.");
    } catch (e) {
      notify(`Lỗi: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  };

  const toggleLowResource = async (next: boolean) => {
    setLowResource(next);
    try {
      const current = await hubApi.getSettings();
      await hubApi.saveSettings({
        ...current,
        lowResource: { ...current.lowResource, enabled: next },
      });
    } catch {
      // Giữ nguyên state cục bộ nếu lỗi tạm thời.
    }
  };

  return (
    <div className="modal-backdrop">
      <div className="modal-card">
        <div className="row" style={{ gap: 10 }}>
          <Sparkles size={20} color="var(--primary)" />
          <div>
            <h2 style={{ margin: 0, fontSize: 18 }}>{t("onboarding.title")}</h2>
            <div style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              {t("onboarding.desc")}
            </div>
          </div>
        </div>

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <strong>{t("onboarding.lang")}</strong>
          <div className="row" style={{ gap: 8 }}>
            <button
              className={`btn ${lang === "vi" ? "primary" : ""}`}
              onClick={() => onChangeLang("vi")}
            >
              Tiếng Việt
            </button>
            <button
              className={`btn ${lang === "en" ? "primary" : ""}`}
              onClick={() => onChangeLang("en")}
            >
              English
            </button>
          </div>
        </div>

        <div className="card between" style={{ gap: 10, flexWrap: "wrap" }}>
          <div>
            <strong>{t("onboarding.browser")}</strong>
            <div style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              {browsers.length > 0
                ? `${t("onboarding.browserOk")}: ${browsers.map((b) => b.displayName).join(", ")}`
                : t("onboarding.browserMissing")}
            </div>
          </div>
          {browsers.length === 0 ? (
            <button className="btn primary" disabled={busy === "browser"} onClick={() => void installBrowser()}>
              <Download size={14} /> {t("onboarding.installCft")}
            </button>
          ) : (
            <span className="badge ready">
              <CheckCircle2 size={12} /> {browsers.length}
            </span>
          )}
        </div>

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <strong>{t("onboarding.options")}</strong>
          <label className="between" style={{ fontSize: 13 }}>
            <span>{t("settings.autoStart")}</span>
            <input
              type="checkbox"
              checked={autoStart}
              onChange={(e) => onChangeAutoStart(e.target.checked)}
            />
          </label>
          <label className="between" style={{ fontSize: 13 }}>
            <span>Low-resource mode</span>
            <input
              type="checkbox"
              checked={lowResource}
              onChange={(e) => void toggleLowResource(e.target.checked)}
            />
          </label>
        </div>

        <div className="card between" style={{ gap: 10, flexWrap: "wrap" }}>
          <div>
            <strong>{t("onboarding.codex")}</strong>
            <div style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
              {codexConnected ? t("onboarding.codexConnected") : "openai_base_url → 127.0.0.1"}
            </div>
          </div>
          {!codexConnected ? (
            <button className="btn" disabled={busy === "codex"} onClick={() => void connectCodex()}>
              <Plug size={14} /> {t("onboarding.codexConnectBtn")}
            </button>
          ) : (
            <span className="badge ready">Connected</span>
          )}
        </div>

        <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
          <button className="btn" onClick={onComplete}>
            {t("common.skip")}
          </button>
          <button className="btn primary" onClick={onComplete}>
            {t("common.finish")}
          </button>
        </div>
      </div>
    </div>
  );
}
