//! Selector DOM chuẩn hóa cho Claude Web (`claude.ai`).

pub const CLAUDE_COMPOSER: &str =
    "div[data-testid=\"chat-input\"][contenteditable=\"true\"], [data-testid=\"chat-input\"][role=\"textbox\"]";
pub const CLAUDE_SEND_BUTTON: &str =
    "button[data-testid=\"chat-input-send\"], button[aria-label=\"Send message\"], button[aria-label*=\"Send message\" i], button[aria-label=\"Send\" i], form button[type=\"submit\"]:not([aria-label*=\"Stop\" i])";
pub const CLAUDE_STOP_BUTTON: &str =
    "button[aria-label=\"Stop response\"], button[aria-label=\"Stop generating\"], button[data-testid=\"stop-button\"], button[aria-label*=\"Stop\" i][type=\"button\"]";
pub const CLAUDE_FILE_INPUT: &str =
    "input[type=\"file\"][data-testid=\"file-upload\"], #chat-input-file-upload-onpage";
pub const CLAUDE_USER_MESSAGE: &str = "[data-testid=\"user-message\"]";
pub const CLAUDE_ASSISTANT_MESSAGE: &str = "[data-testid=\"assistant-message\"]";
pub const CLAUDE_ASSISTANT_STREAMING: &str =
    "[data-testid=\"assistant-message\"][data-is-streaming=\"true\"]";
pub const CLAUDE_ACTION_BAR_COPY: &str =
    "button[data-testid=\"action-bar-copy\"], button[data-action=\"copy\"][aria-label=\"Copy\"], [data-testid=\"message-actions\"] button[aria-label=\"Copy\"]";
pub const CLAUDE_MODEL_SELECTOR_TRIGGER: &str = "button[data-testid=\"model-selector-dropdown\"]";
pub const CLAUDE_OPEN_MENU: &str = "[role=\"menu\"]";
pub const CLAUDE_EFFORT_PICKER_TRIGGER: &str = concat!(
    "button[data-testid*=\"effort\" i], ",
    "button[aria-label*=\"effort\" i], ",
    "button[aria-label*=\"reasoning\" i], ",
    "button[aria-label*=\"thinking\" i]"
);
pub const CLAUDE_EFFORT_MENU_ITEM: &str =
    "[role=\"menu\"] [role=\"menuitemradio\"], [role=\"menu\"] [role=\"menuitem\"], [role=\"listbox\"] [role=\"option\"]";
pub const CLAUDE_PASTED_CHIP: &str =
    "[data-testid*=\"pasted\" i], [data-testid*=\"attachment\" i], [data-testid*=\"file-thumbnail\" i]";
pub const CLAUDE_BLOCKING_DIALOG: &str =
    "[role=\"dialog\"], [role=\"alertdialog\"], [aria-modal=\"true\"]";
pub const CLAUDE_BLOCKING_DIALOG_DISMISS: &str =
    "button[aria-label=\"Close\" i], button[aria-label=\"Dismiss\" i], button[data-testid*=\"close\" i]";
pub const CLAUDE_NOTICES: &str =
    "[data-testid=\"hub-composer-notices\"], [data-testid=\"hub-turn-failure-announcer\"], [role=\"alert\"], [data-cds=\"Banner\"]";
pub const CLAUDE_USAGE_LIMIT_BANNER: &str =
    "[data-composer-send-blocked], [data-cds=\"Banner\"] a[href*=\"from=ratelimit\" i], [data-cds=\"Banner\"] a[href*=\"understanding-usage-and-length-limits\" i]";
pub const CLAUDE_CLOUDFLARE_CHALLENGE: &str =
    "iframe[src*=\"challenges.cloudflare.com\"], #challenge-running, #challenge-stage, .cf-turnstile, input[name=\"cf-turnstile-response\"]";
