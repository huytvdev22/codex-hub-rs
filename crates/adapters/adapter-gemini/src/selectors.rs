//! Bộ selector kép (Dual-UI: Angular/Quill cũ & React Base UI/Lexical mới) và nhãn song ngữ EN/VI
//! cho Google Gemini Web (`gemini.google.com`).

use regex::Regex;
use std::sync::OnceLock;

/// Khung nhập tin nhắn chính của Gemini.
pub const GEMINI_COMPOSER: &str = concat!(
    "rich-textarea .ql-editor[contenteditable=\"true\"][role=\"textbox\"], ",
    "div.ql-editor[contenteditable=\"true\"][role=\"textbox\"], ",
    "[data-test-id=\"prompt-input\"][contenteditable=\"true\"][role=\"textbox\"], ",
    "[data-test-id=\"prompt-input\"][contenteditable=\"true\"], ",
    "rich-textarea [contenteditable=\"true\"], ",
    "[role=\"textbox\"][contenteditable=\"true\"]"
);

/// Nút gửi tin nhắn (Send).
pub const GEMINI_SEND_BUTTON: &str = concat!(
    "[data-test-id=\"send-button-container\"] gem-icon-button.send-button.submit button, ",
    "gem-icon-button.send-button.submit button, ",
    "[data-test-id=\"send-button-container\"] gem-icon-button.send-button:not(.stop) button, ",
    "button[data-test-id=\"send-button\"]:not([aria-label*=\"Stop\" i]):not([aria-label*=\"Ngừng\" i]), ",
    "button[aria-label=\"Send message\"], ",
    "button[aria-label=\"Gửi tin nhắn\"], ",
    "button.send-button, ",
    "button[aria-label*=\"Send\" i]"
);

/// Nút dừng sinh câu trả lời.
pub const GEMINI_STOP_BUTTON: &str = concat!(
    "[data-test-id=\"send-button-container\"] gem-icon-button.send-button.stop button, ",
    "gem-icon-button.send-button.stop button, ",
    "button[data-test-id=\"stop-button\"], ",
    "button[aria-label=\"Stop response\"], ",
    "button[aria-label=\"Ngừng tạo câu trả lời\"], ",
    "button[aria-label*=\"Stop generating\" i], ",
    "button[aria-label*=\"Stop streaming\" i], ",
    "button[aria-label*=\"Stop\" i], ",
    "button[aria-label*=\"Ngừng\" i]"
);

/// Nút mở Mode / Model Picker nằm trong khu vực composer.
pub const GEMINI_MODE_PICKER_TRIGGER: &str = "button[data-test-id=\"bard-mode-menu-button\"]";
pub const GEMINI_MODE_PICKER_PRIMARY_TEXT: &str =
    "[data-test-id=\"logo-pill-label-container\"] .picker-primary-text";
pub const GEMINI_MODE_PICKER_SECONDARY_TEXT: &str =
    "[data-test-id=\"logo-pill-label-container\"] .picker-secondary-text";

/// Menu popover Mode Picker đang mở (Angular gem-menu cũ hoặc Base UI role="menu" mới).
pub const GEMINI_MODE_MENU: &str = concat!(
    "gem-menu[data-test-id=\"gem-mode-menu\"], ",
    "[data-test-id=\"bard-mode-desktop-gem-menu\"] gem-menu[role=\"menu\"], ",
    "gem-menu[role=\"menu\"][data-visible=\"true\"], ",
    "[role=\"menu\"][data-open][aria-labelledby]:not([data-nested])"
);

/// Các tùy chọn model/mode trong danh sách radio.
pub const GEMINI_MODE_RADIO_ITEM: &str = concat!(
    "gem-menu-item[role=\"menuitemradio\"][data-mode-id], ",
    "gem-menu-item[role=\"menuitemradio\"], ",
    "[role=\"menuitemradio\"][data-test-id^=\"bard-mode-option-\"], ",
    "[role=\"menuitemradio\"]"
);

/// Mục mở submenu Thinking level (Low / Medium / High).
pub const GEMINI_THINKING_LEVEL_TRIGGER: &str =
    "gem-menu-item[value=\"thinking_level\"], [role=\"menuitem\"][aria-haspopup=\"menu\"]";

/// Submenu Thinking level đang mở.
pub const GEMINI_SUBMENU_FALLBACK: &str =
    ".submenu-container gem-menu, [role=\"menu\"][data-nested][data-open]";

/// Nút bật / tắt Temporary Chat.
pub const GEMINI_TEMP_CHAT_ON: &str = concat!(
    "button[aria-label=\"Turn on temporary chat\"], ",
    "button[aria-label=\"Bật cuộc trò chuyện tạm thời\"], ",
    "[data-test-id=\"temp-chat-button-container\"] button[aria-label*=\"Turn on\" i], ",
    "[data-test-id=\"temp-chat-button-container\"] button[aria-label*=\"Bật \" i], ",
    "button[data-test-id=\"temp-chat-button\"][aria-label*=\"Turn on\" i], ",
    "button[data-test-id=\"temp-chat-button\"][aria-label*=\"Bật \" i]"
);
pub const GEMINI_TEMP_CHAT_OFF: &str = concat!(
    "button[aria-label=\"Turn off temporary chat\"], ",
    "button[aria-label=\"Tắt cuộc trò chuyện tạm thời\"], ",
    "[data-test-id=\"temp-chat-button-container\"] button[aria-label*=\"Turn off\" i], ",
    "[data-test-id=\"temp-chat-button-container\"] button[aria-label*=\"Tắt \" i], ",
    "button[data-test-id=\"temp-chat-button\"][aria-label*=\"Turn off\" i], ",
    "button[data-test-id=\"temp-chat-button\"][aria-label*=\"Tắt \" i]"
);

/// Input file tài liệu và preview đính kèm.
pub const GEMINI_DOCUMENT_FILE_INPUT: &str =
    "input[type=\"file\"]:not([accept*=\"image\"]):not([disabled])";
pub const GEMINI_ATTACHMENT_PREVIEW: &str = concat!(
    "uploader-file-preview, gem-media-attachment, ",
    "ul[aria-label=\"Attached files\"] li, ",
    "ul[aria-label=\"Tệp đính kèm\"] li, ",
    "ul[aria-label] li img[src^=\"blob:\"]"
);
pub const GEMINI_ATTACHMENT_LOADING: &str = concat!(
    "span.gem-attachment-content.loading, .gem-attachment-loading-container, ",
    "ul[aria-label=\"Attached files\"] [role=\"progressbar\"], ",
    "ul[aria-label=\"Tệp đính kèm\"] [role=\"progressbar\"], ",
    "ul[aria-label] li [role=\"progressbar\"]"
);

/// Vùng turn & nội dung Markdown của Assistant.
pub const GEMINI_ASSISTANT_RESPONSE: &str =
    "model-response, section[data-test-id=\"model-response\"], [data-test-id=\"model-response\"]";
pub const GEMINI_ASSISTANT_MESSAGE: &str = concat!(
    "model-response message-content .markdown-main-panel, ",
    "model-response message-content, ",
    "message-content .markdown-main-panel, ",
    "[data-test-id=\"model-response\"] [data-model-response-turn-id], ",
    "[data-model-response-turn-id]"
);
pub const GEMINI_THINKING_CONTAINERS: &str = concat!(
    "thinking-overlay, model-thoughts, .thoughts-container, ",
    "[data-testid=\"chat-thought-card\"], [data-testid=\"chat-turn-thinking\"]"
);
pub const GEMINI_THINKING_ACTIVITY: &str = concat!(
    "thinking-overlay, model-thoughts, .thoughts-container, .thoughts-header, ",
    "[data-test-id=\"thoughts-header\"], [data-test-id*=\"thought\" i], ",
    "[data-testid=\"chat-thought-card\"], [data-testid=\"chat-turn-thinking\"], ",
    "[data-testid*=\"thought\" i], [data-testid=\"thinking-dots-animation\"], ",
    "pending-response, processing-state"
);

/// Nút Copy & Redo của phản hồi cuối.
pub const GEMINI_COPY_ASSISTANT_RESPONSE_BUTTON: &str = concat!(
    "copy-button button, ",
    "button[data-testid=\"response-copy-button\"], ",
    "button[data-test-id=\"response-copy-button\"], ",
    "button[aria-label=\"Copy response\"], ",
    "button[aria-label=\"Copy\"], ",
    "button[aria-label=\"Sao chép câu trả lời\"], ",
    "button[aria-label=\"Sao chép\"]"
);
pub const GEMINI_REDO_BUTTON: &str = concat!(
    "regenerate-button button, ",
    "gem-icon-button[data-test-id=\"regenerate-button\"] button, ",
    "button[data-testid=\"response-regenerate-button\"], ",
    "button[data-test-id=\"response-regenerate-button\"], ",
    "button[aria-label=\"Redo\"], ",
    "button[aria-label=\"Khôi phục\"]"
);

/// Banner lỗi / cảnh báo hệ thống và hạn mức.
pub const GEMINI_ERROR_BANNER: &str =
    ".error-banner, [role=\"alert\"], mat-snack-bar-container, simple-snack-bar";
pub const GEMINI_USAGE_LIMIT_BANNER: &str =
    ".inline-upgrade-banner-row.ai-credits-input-plate-indicator, .inline-upgrade-banner-row";
pub const GEMINI_USAGE_LIMIT_BANNER_SR_TEXT: &str = ".inline-upgrade-banner-sr-text";
pub const GEMINI_USAGE_LIMIT_BANNER_TEXT: &str = ".inline-upgrade-banner-text";

/// Hộp thoại giới thiệu tính năng (discovery card).
pub const GEMINI_DISCOVERY_CARD_DIALOG: &str = "discovery-card-dialog";
pub const GEMINI_DISCOVERY_CARD_DISMISS_BUTTON: &str = concat!(
    "discovery-card-dialog mat-dialog-actions gem-button[type=\"onSurface\"] button, ",
    "discovery-card-dialog mat-dialog-actions gem-button.gem-button-type-on-surface button, ",
    "discovery-card-dialog button[aria-label*=\"Close\" i], ",
    "discovery-card-dialog button[aria-label*=\"Dismiss\" i]"
);

/// Loại bỏ các token tên icon Material Symbols lẫn trong `innerText` của nút/menu Base UI.
pub fn strip_gemini_ui_icon_tokens(raw: &str) -> String {
    static ICON_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();
    let icon_re = ICON_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:check_small|check|done|auto_awesome|keyboard_arrow_down|keyboard_arrow_up|keyboard_arrow_right|expand_more|aspect_ratio|image_create|gif_box|attach_file)\b",
        )
        .expect("static regex valid")
    });
    let ws_re = WS_RE.get_or_init(|| Regex::new(r"\s+").expect("static regex valid"));

    let stripped = icon_re.replace_all(raw, " ");
    ws_re.replace_all(&stripped, " ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_material_symbol_icon_tokens() {
        assert_eq!(
            strip_gemini_ui_icon_tokens("Auto auto_awesome keyboard_arrow_down"),
            "Auto"
        );
        assert_eq!(strip_gemini_ui_icon_tokens("check_small Pro"), "Pro");
    }
}
