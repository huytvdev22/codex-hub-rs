//! Định dạng Quota Dashboard (`/limits`) cho Telegram với bộ lọc provider, thanh tiến độ và phân trang an toàn.

use crate::api_client::{escape_telegram_html, InlineButton, InlineKeyboardMarkup};
use hub_browser_host::{LimitStatus, ProfileAuthStatus, ProfileLimitRecord, ProfileMeta};
use hub_core::ProviderId;
use std::collections::BTreeMap;

const DEFAULT_PAGE_MAX_CHARS: usize = 3_900;
const PAGE_FOOTER_RESERVE_CHARS: usize = 64;
const VN_UTC_OFFSET_SECS: i64 = 7 * 3_600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitsFilter {
    All,
    Warnings,
    ChatGpt,
    Gemini,
    AiStudio,
    M365,
}

impl LimitsFilter {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Warnings => "warnings",
            Self::ChatGpt => "chatgpt",
            Self::Gemini => "gemini",
            Self::AiStudio => "aistudio",
            Self::M365 => "m365",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "Tất cả",
            Self::Warnings => "Cảnh báo",
            Self::ChatGpt => "ChatGPT",
            Self::Gemini => "Gemini",
            Self::AiStudio => "Google AI Studio",
            Self::M365 => "M365 Copilot",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "warnings" | "warn" => Self::Warnings,
            "chatgpt" | "chat-gpt" | "chatgpt-web" => Self::ChatGpt,
            "gemini" | "gemini-web" | "google-gemini" => Self::Gemini,
            "aistudio" | "ai-studio" | "google-ai-studio" => Self::AiStudio,
            "m365" | "m365-copilot" | "copilot" => Self::M365,
            _ => Self::All,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TelegramLimitEntry {
    pub provider: ProviderId,
    pub profile_id: String,
    pub profile_name: String,
    pub status: LimitStatus,
    pub plan_name: Option<String>,
    pub reset_at_ms: Option<u64>,
    pub summary: String,
    pub is_active: bool,
    pub model_cooldowns: BTreeMap<String, u64>,
    pub used_percent: Option<f64>,
}

impl TelegramLimitEntry {
    pub fn from_sources(profiles: &[ProfileMeta], limits: &[ProfileLimitRecord]) -> Vec<Self> {
        let mut by_key: BTreeMap<(&'static str, String), TelegramLimitEntry> = BTreeMap::new();
        for p in profiles {
            let pid = p.id.clone();
            let key = (p.provider.as_slug(), pid.to_ascii_lowercase());
            let name = if p.display_name.trim().is_empty() {
                pid.clone()
            } else {
                p.display_name.clone()
            };
            let initial_status = if p.auth_status == ProfileAuthStatus::SignedOut {
                LimitStatus::SignedOut
            } else {
                LimitStatus::Unavailable
            };
            let initial_summary = if p.auth_status == ProfileAuthStatus::SignedOut {
                "Chưa đăng nhập".to_string()
            } else {
                "Chưa kiểm tra quota".to_string()
            };
            by_key.insert(
                key,
                Self {
                    provider: p.provider,
                    profile_id: pid,
                    profile_name: name,
                    status: initial_status,
                    plan_name: None,
                    reset_at_ms: None,
                    summary: initial_summary,
                    is_active: !p.disabled,
                    model_cooldowns: BTreeMap::new(),
                    used_percent: None,
                },
            );
        }

        for r in limits {
            let key = (r.provider.as_slug(), r.profile_id.to_ascii_lowercase());
            if let Some(entry) = by_key.get_mut(&key) {
                entry.status = r.status;
                entry.plan_name = r.plan_name.clone();
                entry.reset_at_ms = r.reset_at_ms;
                entry.summary = r.summary.clone();
                entry.model_cooldowns = r.model_cooldowns.clone();
            } else {
                by_key.insert(
                    key,
                    Self {
                        provider: r.provider,
                        profile_id: r.profile_id.clone(),
                        profile_name: r.profile_id.clone(),
                        status: r.status,
                        plan_name: r.plan_name.clone(),
                        reset_at_ms: r.reset_at_ms,
                        summary: r.summary.clone(),
                        is_active: true,
                        model_cooldowns: r.model_cooldowns.clone(),
                        used_percent: None,
                    },
                );
            }
        }

        by_key.into_values().collect()
    }

    pub fn is_warning(&self, warn_threshold: u8) -> bool {
        if matches!(
            self.status,
            LimitStatus::Warning
                | LimitStatus::Exhausted
                | LimitStatus::SignedOut
                | LimitStatus::Blocked
                | LimitStatus::Error
        ) {
            return true;
        }
        if !self.model_cooldowns.is_empty() {
            return true;
        }
        self.used_percent
            .is_some_and(|pct| pct >= f64::from(warn_threshold))
    }

    fn group_order(&self) -> (u8, &'static str, LimitsFilter) {
        match self.provider {
            ProviderId::ChatGpt => (0, "ChatGPT", LimitsFilter::ChatGpt),
            ProviderId::Gemini => (1, "Gemini", LimitsFilter::Gemini),
            ProviderId::AiStudio => (2, "Google AI Studio", LimitsFilter::AiStudio),
            ProviderId::M365Copilot => (3, "M365 Copilot", LimitsFilter::M365),
            ProviderId::Claude => (4, "Claude", LimitsFilter::All),
            ProviderId::DuckAi => (5, "Duck.ai", LimitsFilter::All),
        }
    }
}

pub struct FormattedLimitsDashboard {
    pub text_html: String,
    pub page: usize,
    pub total_pages: usize,
    pub filter: LimitsFilter,
    pub warning_count: usize,
}

pub fn render_quota_progress_bar(used_percent: f64, width: usize) -> String {
    let clamped = used_percent.clamp(0.0, 100.0);
    let filled = ((clamped / 100.0) * width as f64).round() as usize;
    let filled = filled.min(width);
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

pub fn format_vn_datetime(ms: u64) -> String {
    let secs = (ms / 1_000) as i64 + VN_UTC_OFFSET_SECS;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let hour = sod / 3_600;
    let min = (sod % 3_600) / 60;
    let (_y, m, d) = civil_from_days(days);
    format!("{d:02}/{m:02} {hour:02}:{min:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

pub fn format_limits_dashboard(
    entries: &[TelegramLimitEntry],
    warn_threshold: u8,
    filter: LimitsFilter,
    requested_page: usize,
    fetched_at_ms: u64,
    max_chars: Option<usize>,
) -> FormattedLimitsDashboard {
    let safe_threshold = warn_threshold.min(100);
    let warning_count = entries
        .iter()
        .filter(|e| e.is_warning(safe_threshold))
        .count();
    let filtered: Vec<&TelegramLimitEntry> = entries
        .iter()
        .filter(|e| match filter {
            LimitsFilter::All => true,
            LimitsFilter::Warnings => e.is_warning(safe_threshold),
            target => e.group_order().2 == target,
        })
        .collect();

    let fetched_label = format_vn_datetime(fetched_at_ms);
    let header_html = [
        "📊 <b>AI QUOTA DASHBOARD</b>".to_string(),
        format!(
            "🕒 {} (GMT+7) · Lọc: <b>{}</b>",
            escape_telegram_html(&fetched_label),
            escape_telegram_html(filter.label())
        ),
        format!("<i>🟢 Hoạt động · ⚠️ ≥{safe_threshold}% / cảnh báo · 🔴 Hết quota</i>"),
    ]
    .join("\n");

    if entries.is_empty() {
        return FormattedLimitsDashboard {
            text_html: format!("{header_html}\n\nℹ️ <i>Chưa có profile nào được đăng ký.</i>"),
            page: 0,
            total_pages: 1,
            filter,
            warning_count: 0,
        };
    }

    if filtered.is_empty() {
        let msg = if filter == LimitsFilter::Warnings {
            format!("✅ <i>Không có tài khoản nào đang cảnh báo (ngưỡng ≥{safe_threshold}%).</i>")
        } else {
            format!(
                "ℹ️ <i>Không có dữ liệu quota cho nhóm {}.</i>",
                escape_telegram_html(filter.label())
            )
        };
        return FormattedLimitsDashboard {
            text_html: format!("{header_html}\n\n{msg}"),
            page: 0,
            total_pages: 1,
            filter,
            warning_count,
        };
    }

    let mut groups: BTreeMap<(u8, &'static str), Vec<&TelegramLimitEntry>> = BTreeMap::new();
    for item in filtered {
        let (ord, label, _) = item.group_order();
        groups.entry((ord, label)).or_default().push(item);
    }

    let budget = max_chars
        .unwrap_or(DEFAULT_PAGE_MAX_CHARS)
        .clamp(400, 4_096)
        .saturating_sub(PAGE_FOOTER_RESERVE_CHARS);
    let mut pages: Vec<String> = Vec::new();
    let mut cur = header_html.clone();
    let mut has_body = false;

    for ((_, group_label), items) in groups {
        let mut first_in_group = true;
        for entry in items {
            let g_hdr = if first_in_group {
                format!("━━ <b>{}</b> ━━", escape_telegram_html(group_label))
            } else {
                format!(
                    "━━ <b>{}</b> <i>(tiếp)</i> ━━",
                    escape_telegram_html(group_label)
                )
            };
            let block = render_profile_block(entry, safe_threshold);
            let candidate = if first_in_group || !has_body {
                format!("{cur}\n\n{g_hdr}\n{block}")
            } else {
                format!("{cur}\n\n{block}")
            };

            if candidate.chars().count() <= budget || !has_body {
                cur = candidate;
                has_body = true;
                first_in_group = false;
            } else {
                pages.push(cur);
                cur = format!("{header_html}\n\n{g_hdr}\n{block}");
                has_body = true;
                first_in_group = false;
            }
        }
    }
    if has_body {
        pages.push(cur);
    }

    let total_pages = pages.len().max(1);
    let page = requested_page.min(total_pages - 1);
    let body = pages.get(page).cloned().unwrap_or(header_html);
    let text_html = if total_pages > 1 {
        format!("{body}\n\n📄 <i>Trang {}/{total_pages}</i>", page + 1)
    } else {
        body
    };

    FormattedLimitsDashboard {
        text_html,
        page,
        total_pages,
        filter,
        warning_count,
    }
}

fn render_profile_block(entry: &TelegramLimitEntry, warn_threshold: u8) -> String {
    let active_badge = if entry.is_active { " 🟢" } else { " ⏸" };
    let state_badge = match entry.status {
        LimitStatus::Exhausted => " 🔴",
        LimitStatus::Warning
        | LimitStatus::SignedOut
        | LimitStatus::Blocked
        | LimitStatus::Error => " ⚠️",
        _ if entry.is_warning(warn_threshold) => " ⚠️",
        _ => "",
    };
    let plan_part = entry
        .plan_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|p| format!(" · <i>{}</i>", escape_telegram_html(p.trim())))
        .unwrap_or_default();
    let mut lines = vec![format!(
        "<b>{}</b>{plan_part}{active_badge}{state_badge}",
        escape_telegram_html(&entry.profile_name)
    )];

    let reset_suffix = entry
        .reset_at_ms
        .filter(|&ms| ms > 0)
        .map(|ms| format!(" · ↻ {}", escape_telegram_html(&format_vn_datetime(ms))))
        .unwrap_or_default();

    if let Some(pct) = entry.used_percent {
        let bar = render_quota_progress_bar(pct, 10);
        lines.push(format!(
            "  <code>{bar}</code> <b>{pct:.0}%</b>{reset_suffix}"
        ));
    }

    match entry.status {
        LimitStatus::SignedOut => {
            lines.push("  ⚠️ Chưa đăng nhập (<code>signed_out</code>)".into())
        }
        LimitStatus::Blocked => lines.push(format!(
            "  ⚠️ Bị chặn / CAPTCHA (<code>blocked</code>){reset_suffix}"
        )),
        LimitStatus::Exhausted => lines.push(format!(
            "  🔴 Đã hết quota (<code>exhausted</code>){reset_suffix}"
        )),
        LimitStatus::Error => lines.push("  ⚠️ Lỗi kiểm tra (<code>error</code>)".into()),
        LimitStatus::Unavailable => {
            lines.push(format!(
                "  ℹ️ {}{reset_suffix}",
                escape_telegram_html(&truncate_chars(&entry.summary, 180))
            ));
        }
        LimitStatus::Warning | LimitStatus::Ok => {
            if !entry.summary.trim().is_empty() {
                lines.push(format!(
                    "  {}{reset_suffix}",
                    escape_telegram_html(&truncate_chars(&entry.summary, 180))
                ));
            } else if !reset_suffix.is_empty() {
                lines.push(format!("  OK{reset_suffix}"));
            }
        }
    }

    for (model, until_ms) in &entry.model_cooldowns {
        lines.push(format!(
            "  ⏳ Cooldown <code>{}</code> · ↻ {}",
            escape_telegram_html(model),
            escape_telegram_html(&format_vn_datetime(*until_ms))
        ));
    }

    lines.join("\n")
}

pub fn build_limits_reply_markup(
    filter: LimitsFilter,
    page: usize,
    total_pages: usize,
) -> InlineKeyboardMarkup {
    let mark = |target: LimitsFilter, label: &str| InlineButton {
        text: if filter == target {
            format!("✓ {label}")
        } else {
            label.to_string()
        },
        callback_data: format!("lim:f:{}:0", target.as_slug()),
    };

    let mut rows = vec![
        vec![
            mark(LimitsFilter::All, "📋 Tất cả"),
            mark(LimitsFilter::Warnings, "⚠️ Cảnh báo"),
        ],
        vec![
            mark(LimitsFilter::ChatGpt, "ChatGPT"),
            mark(LimitsFilter::Gemini, "Gemini"),
        ],
        vec![
            mark(LimitsFilter::AiStudio, "AI Studio"),
            mark(LimitsFilter::M365, "M365 Copilot"),
        ],
    ];

    if total_pages > 1 {
        let mut nav = Vec::new();
        if page > 0 {
            nav.push(InlineButton {
                text: "◀️ Trước".into(),
                callback_data: format!("lim:p:{}:{}", filter.as_slug(), page - 1),
            });
        }
        if page + 1 < total_pages {
            nav.push(InlineButton {
                text: "Sau ▶️".into(),
                callback_data: format!("lim:p:{}:{}", filter.as_slug(), page + 1),
            });
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
    }

    rows.push(vec![
        InlineButton {
            text: "🔄 Làm mới".into(),
            callback_data: format!("lim:r:{}:{}", filter.as_slug(), page),
        },
        InlineButton {
            text: "◀️ Menu".into(),
            callback_data: "cmd:menu".into(),
        },
    ]);

    InlineKeyboardMarkup {
        inline_keyboard: rows,
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let clean = text.trim();
    if clean.chars().count() <= max_chars {
        return clean.to_string();
    }
    let kept: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(provider: ProviderId, id: &str, status: LimitStatus) -> TelegramLimitEntry {
        TelegramLimitEntry {
            provider,
            profile_id: id.into(),
            profile_name: id.into(),
            status,
            plan_name: Some("Pro".into()),
            reset_at_ms: Some(1_797_800_000_000),
            summary: format!("Trạng thái của {id}"),
            is_active: true,
            model_cooldowns: BTreeMap::new(),
            used_percent: None,
        }
    }

    #[test]
    fn filters_paginates_and_builds_keyboard() {
        let entries = vec![
            sample_entry(ProviderId::Gemini, "main", LimitStatus::Ok),
            sample_entry(ProviderId::Gemini, "work", LimitStatus::Exhausted),
            sample_entry(ProviderId::ChatGpt, "personal", LimitStatus::Blocked),
        ];

        let warn = format_limits_dashboard(
            &entries,
            80,
            LimitsFilter::Warnings,
            0,
            1_797_780_000_000,
            None,
        );
        assert_eq!(warn.warning_count, 2);
        assert!(warn.text_html.contains("work"));
        assert!(warn.text_html.contains("personal"));
        assert!(!warn.text_html.contains("<b>main</b>"));

        let gem = format_limits_dashboard(
            &entries,
            80,
            LimitsFilter::Gemini,
            0,
            1_797_780_000_000,
            Some(450),
        );
        assert!(gem.total_pages >= 1);
        assert!(gem.text_html.chars().count() <= 4_096);

        let kb = build_limits_reply_markup(LimitsFilter::Gemini, 0, 2);
        assert_eq!(kb.inline_keyboard.len(), 5);
        assert_eq!(kb.inline_keyboard[1][1].text, "✓ Gemini");
        assert_eq!(kb.inline_keyboard[4][0].callback_data, "lim:r:gemini:0");
        assert_eq!(kb.inline_keyboard[4][1].callback_data, "cmd:menu");
    }
}
