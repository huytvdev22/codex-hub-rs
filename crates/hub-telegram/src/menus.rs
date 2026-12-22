//! Các menu nhanh Inline Keyboard, đăng ký lệnh `setMyCommands`, và formatter hiển thị.

use crate::api_client::{
    escape_telegram_html, InlineButton, InlineKeyboardMarkup, TelegramBotCommand,
};
use crate::state::ApprovalMode;
use hub_assistant::MemoryTab;
use hub_core::ProviderId;

pub const TELEGRAM_CALLBACK_MAX_BYTES: usize = 64;

pub fn menu_back_button() -> InlineButton {
    InlineButton {
        text: "◀️ Quay lại Menu".to_string(),
        callback_data: "cmd:menu".to_string(),
    }
}

pub fn default_bot_commands() -> Vec<TelegramBotCommand> {
    let items = [
        ("menu", "Mở bảng nút bấm chọn nhanh lệnh"),
        ("status", "Xem trạng thái trợ lý & lượt chạy"),
        ("thinking", "Chọn mức độ thinking (low/medium/high)"),
        ("skills", "Xem & gắn skill cho tin kế tiếp"),
        ("mcp", "Trạng thái các MCP server"),
        ("memory", "Xem bộ nhớ trợ lý"),
        ("remember", "Ghi nhớ nhanh vào notes.md"),
        ("limits", "Xem quota tài khoản AI Web"),
        ("cron", "Xem & quản lý lịch chạy tự động"),
        ("model", "Đổi model AI cho luồng hiện tại"),
        ("approval", "Chọn chế độ duyệt thao tác (ask/auto/full)"),
        ("new", "Bắt đầu cuộc hội thoại mới"),
        ("threads", "Danh sách các luồng/Topic"),
        ("stop", "Dừng lượt xử lý đang chạy"),
        ("help", "Hướng dẫn sử dụng"),
    ];
    items
        .into_iter()
        .map(|(command, description)| TelegramBotCommand {
            command: command.to_string(),
            description: description.to_string(),
        })
        .collect()
}

pub fn build_command_menu_markup() -> InlineKeyboardMarkup {
    let btn = |text: &str, callback_data: &str| InlineButton {
        text: text.to_string(),
        callback_data: callback_data.to_string(),
    };
    InlineKeyboardMarkup {
        inline_keyboard: vec![
            vec![
                btn("📊 Trạng thái", "cmd:status"),
                btn("📈 Quota", "cmd:limits"),
                btn("🧵 Luồng", "cmd:threads"),
            ],
            vec![
                btn("🧠 Đổi Model", "cmd:model"),
                btn("💭 Thinking", "cmd:thinking"),
                btn("🧩 Skills", "cmd:skills"),
            ],
            vec![
                btn("🔌 MCP", "cmd:mcp"),
                btn("📝 Bộ nhớ", "cmd:memory"),
                btn("📌 Ghi nhớ", "cmd:remember"),
            ],
            vec![
                btn("🆕 Phiên mới", "cmd:new"),
                btn("⏹ Dừng lượt", "cmd:stop"),
                btn("🛡️ Duyệt lệnh", "cmd:approval"),
            ],
            vec![
                btn("❓ Trợ giúp", "cmd:help"),
                btn("⏰ Lịch chạy", "cmd:cron"),
                btn("📌 Ghim Menu lên đầu", "cmd:pin"),
            ],
        ],
    }
}

pub fn build_welcome_help_html() -> String {
    [
        "🤖 <b>Codex Hub Personal Assistant đã sẵn sàng</b>",
        "Bạn có thể nhắn yêu cầu bất kỳ, gửi ảnh/tài liệu, hoặc reply vào tin nhắn cũ để tiếp tục ngữ cảnh.",
        "",
        "<b>Lệnh nhanh:</b>",
        "• /menu — Mở bảng nút bấm chọn nhanh lệnh",
        "• /status — Xem trạng thái &amp; lượt đang chạy",
        "• /thinking — Chọn mức độ thinking (low/medium/high)",
        "• /skills — Xem &amp; gắn skill cho tin nhắn kế tiếp (hoặc gõ <code>$tên-skill</code>)",
        "• /mcp — Trạng thái các MCP server",
        "• /memory — Xem bộ nhớ trợ lý (notes, profile, preferences)",
        "• /remember &lt;nội dung&gt; — Ghi nhớ nhanh vào notes.md",
        "• /limits — Xem quota tài khoản AI Web",
        "• /cron — Xem, bật/tắt &amp; chạy ngay lịch tự động",
        "• /model — Chọn model AI cho luồng này",
        "• /approval (hoặc /approve) — Chọn chế độ duyệt thao tác (Ask / Approve for me / Full access)",
        "• /new — Tạo phiên hội thoại mới",
        "• /threads — Xem danh sách luồng/Topic",
        "• /stop — Dừng lượt đang chạy",
    ]
    .join("\n")
}

pub fn render_memory_message(tab: MemoryTab, content: &str) -> (String, InlineKeyboardMarkup) {
    let title = match tab {
        MemoryTab::Notes => "📝 <b>notes.md</b> (Ghi chú dài hạn)",
        MemoryTab::Profile => "👤 <b>profile.md</b> (Hồ sơ người dùng)",
        MemoryTab::Preferences => "⚙️ <b>preferences.md</b> (Quy tắc làm việc)",
    };
    let body = truncate_chars(
        if content.trim().is_empty() {
            "(Trống)"
        } else {
            content
        },
        3_500,
    );
    let mut tab_buttons = Vec::new();
    if tab != MemoryTab::Notes {
        tab_buttons.push(InlineButton {
            text: "📝 Xem notes.md".into(),
            callback_data: "mem:notes".into(),
        });
    }
    if tab != MemoryTab::Profile {
        tab_buttons.push(InlineButton {
            text: "👤 Xem profile.md".into(),
            callback_data: "mem:profile".into(),
        });
    }
    if tab != MemoryTab::Preferences {
        tab_buttons.push(InlineButton {
            text: "⚙️ Xem preferences.md".into(),
            callback_data: "mem:preferences".into(),
        });
    }
    let markup = InlineKeyboardMarkup {
        inline_keyboard: vec![tab_buttons, vec![menu_back_button()]],
    };
    (
        format!("{title}\n<pre>{}</pre>", escape_telegram_html(&body)),
        markup,
    )
}

pub fn render_approval_mode_view(
    user_id: i64,
    current_mode: ApprovalMode,
    session_token: &str,
) -> (String, InlineKeyboardMarkup) {
    let text_html = [
        "🛡️ <b>Chế độ duyệt (/approval · /approve)</b>".to_string(),
        format!(
            "Hiện tại: <b>{}</b> (<code>{}</code>) · User: <code>{user_id}</code>",
            escape_telegram_html(current_mode.display_label()),
            current_mode.as_slug()
        ),
        String::new(),
        "• <b>Ask for approval</b> (<code>ask</code>): Giữ chế độ mặc định, luôn ưu tiên hỏi duyệt.".into(),
        "• <b>Approve for me</b> (<code>auto</code>): Tự động duyệt các thao tác an toàn trong cấu hình trợ lý.".into(),
        "• <b>Full access</b> (<code>full</code>): Đồng bộ cờ <code>securityFullAccess</code> trên cấu hình Assistant (cần xác nhận 2 tầng).".into(),
        String::new(),
        "ℹ️ <i>Lưu ý: ở chế độ chạy in-process trên <code>WebTurnEngine</code>, Telegram Bot không tự chạy lệnh shell cục bộ; tùy chọn này đồng bộ chính sách quyền của Assistant/MCP.</i>".into(),
    ]
    .join("\n");

    let mk = |mode: ApprovalMode, icon: &str| InlineButton {
        text: format!(
            "{}{} {}",
            if current_mode == mode { "✓ " } else { "" },
            icon,
            mode.display_label()
        ),
        callback_data: format!("apr:s:{}:{session_token}", mode.as_slug()),
    };

    let markup = InlineKeyboardMarkup {
        inline_keyboard: vec![
            vec![mk(ApprovalMode::Ask, "🛡️")],
            vec![mk(ApprovalMode::Auto, "⚡")],
            vec![mk(ApprovalMode::Full, "⚠️")],
            vec![menu_back_button()],
        ],
    };
    (text_html, markup)
}

pub fn render_approval_full_confirm_view(
    user_id: i64,
    confirm_token: &str,
    session_token: &str,
) -> (String, InlineKeyboardMarkup) {
    let text_html = [
        "⚠️ <b>Xác nhận bật chế độ Full access</b>".to_string(),
        format!("Áp dụng cho user <code>{user_id}</code> (<code>full</code>)."),
        String::new(),
        "🔓 <i>Cờ <code>securityFullAccess</code> trong <code>assistant.json</code> sẽ được bật. Bạn có thể gõ /approval bất kỳ lúc nào để hạ về Ask/Auto.</i>".into(),
        String::new(),
        "Xác nhận lưu chế độ <b>Full access</b>?".into(),
    ]
    .join("\n");

    let markup = InlineKeyboardMarkup {
        inline_keyboard: vec![vec![
            InlineButton {
                text: "✅ Xác nhận Full access".into(),
                callback_data: format!("apr:cf:{confirm_token}"),
            },
            InlineButton {
                text: "❌ Hủy".into(),
                callback_data: format!("apr:bk:{session_token}"),
            },
        ]],
    };
    (text_html, markup)
}

pub fn render_approval_mode_saved_view(
    user_id: i64,
    saved_mode: ApprovalMode,
) -> (String, InlineKeyboardMarkup) {
    let note = if saved_mode == ApprovalMode::Full {
        "🔓 <i>Đã bật cờ <code>securityFullAccess</code> trên Assistant. Gõ /approval để hạ về Ask/Auto.</i>"
    } else {
        "🔒 <i>Đã tắt cờ <code>securityFullAccess</code> trên Assistant.</i>"
    };
    let text_html = format!(
        "🛡️ Đã đặt chế độ duyệt: <b>{}</b> (<code>{}</code>) · User: <code>{user_id}</code>\n{note}",
        escape_telegram_html(saved_mode.display_label()),
        saved_mode.as_slug()
    );
    (
        text_html,
        InlineKeyboardMarkup {
            inline_keyboard: vec![vec![menu_back_button()]],
        },
    )
}

pub fn format_duration_short(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let total_secs = ms / 1_000;
    if total_secs < 60 {
        let tenths = (ms % 1_000) / 100;
        if tenths > 0 && total_secs < 10 {
            return format!("{total_secs}.{tenths}s");
        }
        return format!("{total_secs}s");
    }
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}m{secs:02}s")
}

pub fn format_turn_footer_markdown(model: &str, effort: &str, worked_ms: u64) -> String {
    let worked = format_duration_short(worked_ms);
    let safe_model = model.replace(['`', '\r', '\n'], " ");
    let safe_effort = effort.replace(['`', '\r', '\n'], " ");
    format!("---\n🤖 `{safe_model}` · 🧠 `{safe_effort}` · ⏱ Worked {worked}")
}

pub fn format_turn_footer_html(model: &str, effort: &str, worked_ms: u64) -> String {
    let worked = format_duration_short(worked_ms);
    format!(
        "──────────\n🤖 <code>{}</code> · 🧠 <code>{}</code> · ⏱ Worked {}",
        escape_telegram_html(model),
        escape_telegram_html(effort),
        escape_telegram_html(&worked)
    )
}

pub fn format_turn_footer_plain(model: &str, effort: &str, worked_ms: u64) -> String {
    let worked = format_duration_short(worked_ms);
    format!("---\n🤖 {model} · 🧠 {effort} · ⏱ Worked {worked}")
}

pub fn format_live_progress_html(
    model: &str,
    effort: &str,
    phase_label: &str,
    elapsed_ms: u64,
) -> String {
    format!(
        "🧠 <code>{}</code> · <code>{}</code> · ⏱ {}\n\n⏳ <i>{}</i>",
        escape_telegram_html(model),
        escape_telegram_html(effort),
        escape_telegram_html(&format_duration_short(elapsed_ms)),
        escape_telegram_html(phase_label)
    )
}

pub fn parse_slash_command(raw_text: &str) -> (String, Option<String>) {
    let head = raw_text.split_whitespace().next().unwrap_or("");
    if !head.starts_with('/') {
        return (String::new(), None);
    }
    if let Some((cmd, mention)) = head.split_once('@') {
        let m = mention.trim().trim_start_matches('@').to_ascii_lowercase();
        let opt = (!m.is_empty()).then_some(m);
        (cmd.to_ascii_lowercase(), opt)
    } else {
        (head.to_ascii_lowercase(), None)
    }
}

pub fn extract_skill_mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in text.split_whitespace() {
        if let Some(rest) = token.strip_prefix('$') {
            let raw: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                .collect();
            let name = raw.trim_end_matches('.');
            if !name.is_empty()
                && name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
            {
                out.push(name.to_string());
            }
        }
    }
    out
}

pub fn infer_provider_from_slug(model_slug: &str) -> Option<ProviderId> {
    let prefix = model_slug.split('/').next()?;
    ProviderId::parse_slug(prefix)
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let clean = text.trim();
    if clean.chars().count() <= max_chars {
        return clean.to_string();
    }
    let kept: String = clean.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{kept}...")
}

pub fn build_skill_callback_data(skill_name: &str, index: usize) -> String {
    let direct = format!("sk:{skill_name}");
    if direct.len() <= TELEGRAM_CALLBACK_MAX_BYTES {
        direct
    } else {
        format!("sk:#{index}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands_mentions_and_builds_menu() {
        assert_eq!(default_bot_commands().len(), 15);
        let menu = build_command_menu_markup();
        assert_eq!(menu.inline_keyboard.len(), 5);
        let total_btns: usize = menu.inline_keyboard.iter().map(|r| r.len()).sum();
        assert_eq!(total_btns, 15);

        assert_eq!(
            parse_slash_command("/menu@MyHubBot arg"),
            ("/menu".into(), Some("myhubbot".into()))
        );
        assert_eq!(
            extract_skill_mentions("Chạy giúp $codex-hub-bridge và $my_skill."),
            vec!["codex-hub-bridge", "my_skill"]
        );
        assert_eq!(
            infer_provider_from_slug("gemini/helium"),
            Some(ProviderId::Gemini)
        );
        assert_eq!(format_duration_short(65_000), "1m05s");
    }
}
