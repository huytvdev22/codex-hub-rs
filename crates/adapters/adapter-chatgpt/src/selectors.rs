//! Selector DOM chuẩn hóa cho ChatGPT Web (`chatgpt.com`).

pub const CHATGPT_COMPOSER: &str = concat!(
    "div.ProseMirror[data-composer-markdown][role=\"textbox\"], ",
    "div.ProseMirror[contenteditable=\"true\"][role=\"textbox\"], ",
    "#prompt-textarea"
);

pub const CHATGPT_SEND_BUTTON: &str = concat!(
    "button[type=\"submit\"][aria-label=\"Send\"], ",
    "button[data-testid=\"send-button\"], ",
    "button[aria-label=\"Send prompt\"], ",
    "button[aria-label=\"Send message\"], ",
    "button[aria-label=\"Send\"], ",
    "button[aria-label=\"Gửi\"]"
);

pub const CHATGPT_STOP_BUTTON: &str = concat!(
    "button[data-testid=\"stop-button\"], ",
    "button[aria-label=\"Stop generating\"], ",
    "button[aria-label=\"Stop streaming\"], ",
    "form button[aria-label=\"Stop\"]"
);

pub const CHATGPT_MODEL_PICKER_TRIGGER: &str = concat!(
    "button[aria-label=\"Select ChatGPT model\"], ",
    "button[data-composer-navigation-target=\"reasoning\"]"
);

pub const CHATGPT_OPEN_PICKER_MENU: &str = concat!(
    "[role=\"menu\"][data-state=\"open\"][data-radix-menu-content], ",
    "[role=\"menu\"][data-state=\"open\"]"
);

pub const CHATGPT_MODEL_VIEW_TOGGLE: &str = concat!(
    "[data-model-picker-view-toggle=\"true\"], ",
    "[role=\"menuitem\"][aria-label=\"Select model\"]"
);

pub const CHATGPT_MODEL_RADIO_ITEM: &str = "[role=\"menuitemradio\"]";

pub const CHATGPT_REASONING_SLIDER_ITEM: &str = "[data-reasoning-slider=\"true\"]";

pub const CHATGPT_REASONING_SLIDER_THUMB: &str = "[role=\"slider\"]";

pub const CHATGPT_POWER_MENU_ITEM: &str = "[role=\"menuitem\"][aria-label=\"Power\"]";

/// Selector thô cho nút Think toggle trên tài khoản Free (cần kiểm tra text "Think" trong JS).
pub const CHATGPT_THINK_TOGGLE_SELECTOR: &str = "form button[aria-pressed]";

/// Fallback đọc tên model mặc định trên tài khoản Free / không có dropdown chuẩn.
pub const CHATGPT_MODEL_BADGE_FALLBACK: &str = "button[aria-haspopup=\"menu\"][data-testid*=\"model\" i], button[data-testid=\"model-switcher-dropdown-button\"]";

pub const CHATGPT_USER_MESSAGE: &str = "[data-message-author-role=\"user\"]";

pub const CHATGPT_ASSISTANT_ROLE_MESSAGE: &str = "[data-message-author-role=\"assistant\"]";

pub const CHATGPT_ASSISTANT_MESSAGE: &str = "[data-markdown-text-style=\"assistant-message\"]";

pub const CHATGPT_COPY_ASSISTANT_BUTTON: &str = concat!(
    "button[aria-label=\"Copy\"], ",
    "button[data-testid=\"copy-turn-action-button\"]"
);

pub const CHATGPT_DOCUMENT_FILE_INPUT: &str = concat!(
    "input[type=\"file\"][aria-label=\"Attach files\"]:not([capture]):not([disabled]), ",
    "input[type=\"file\"]:not([accept*=\"image\"]):not([capture]):not([disabled])"
);

pub const CHATGPT_ANY_FILE_INPUT: &str = "input[type=\"file\"]:not([capture]):not([disabled])";

pub const CHATGPT_ERROR_BANNER: &str =
    ".text-token-text-error, [role=\"alert\"], [data-testid=\"error-banner\"]";

pub const CHATGPT_CLOUDFLARE_CHALLENGE: &str = concat!(
    "iframe[src*=\"challenges.cloudflare.com\"], #challenge-running, ",
    "#challenge-stage, .cf-turnstile, input[name=\"cf-turnstile-response\"]"
);
