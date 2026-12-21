//! Selector DOM chuẩn hóa cho Duck.ai (`https://duck.ai/`).

pub const DUCK_COMPOSER: &str = concat!(
    "form textarea[aria-label=\"Ask anything privately\"], ",
    "form textarea[aria-label=\"Reply to Duck.ai\"], ",
    "form textarea"
);
pub const DUCK_SEND_BUTTON: &str = concat!(
    "form button[aria-label=\"Send\"], ",
    "form button[type=\"submit\"][aria-label*=\"Send\" i], ",
    "form button[type=\"submit\"]"
);
pub const DUCK_STOP_BUTTON: &str = concat!(
    "form button[aria-label*=\"Stop\" i], ",
    "button[aria-label=\"Stop generating\"], ",
    "button[aria-label=\"Stop response\"]"
);
pub const DUCK_LIVE_REGION: &str = "[aria-live=\"polite\"]";
pub const DUCK_MODEL_MENU: &str = "[role=\"menu\"][aria-label=\"Choose a model\"]";
pub const DUCK_MODEL_MENU_ITEM: &str =
    "[role=\"menu\"][aria-label=\"Choose a model\"] [role=\"menuitemradio\"]";
pub const DUCK_REASONING_TRIGGER: &str = "form button[aria-label=\"Reasoning mode\"]";
pub const DUCK_MESSAGE_ACTIONS: &str = "[data-message-actions=\"true\"]";
pub const DUCK_COPY_BUTTON: &str =
    "button[data-copyairesponse=\"true\"], button[aria-label=\"Copy to clipboard\"]";
pub const DUCK_LOCATION_DECLINE: &str = "button[aria-label=\"Don't Use\"]";
pub const DUCK_USAGE_LIMIT_BANNER: &str = "[data-testid=\"UsageLimitBanner\"]";
pub const DUCK_ERROR_BANNER: &str = "[role=\"alert\"], [role=\"status\"]";
pub const DUCK_COMPACTION_ACTION_BUTTON: &str = concat!(
    "button[aria-label*=\"Summarize\" i], ",
    "button[aria-label*=\"Start new chat\" i], ",
    "button[data-testid*=\"compact\" i]"
);
pub const DUCK_CUSTOMIZE_BUTTON: &str = concat!(
    "button[aria-label*=\"Customize\" i], ",
    "button[data-testid*=\"customize\" i]"
);
