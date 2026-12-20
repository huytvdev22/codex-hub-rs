//! Quản lý trình duyệt Chromium đa profile, `ManagedChromeHost`, `FreshSurfacePool`,
//! `ProfileFailoverCoordinator`, `LimitStore` và tự tải *Chrome for Testing*.

pub mod downloader;
pub mod failover;
pub mod host;
pub mod limits;
pub mod locator;
pub mod pool;
pub mod profile;
pub mod ram_guard;

pub use downloader::{
    download_chrome_for_testing, extract_zip_safely, parse_cft_stable_download, CftDownloadInfo,
    CftPlatform, CFT_JSON_ENDPOINT,
};
pub use failover::{
    FailoverDecision, FailoverSettings, InFlightGuard, InitialProfileResolution,
    ProfileFailoverCoordinator, QuotaFailureContext,
};
pub use host::{ManagedChromeHost, ManagedChromeHostConfig};
pub use limits::{
    normalize_model_slug, LimitStatus, LimitStore, ProfileLimitRecord, DEFAULT_QUOTA_COOLDOWN_MS,
};
pub use locator::{detect_available_browsers, select_best_browser, BrowserKind, DetectedBrowser};
pub use pool::{
    FreshPoolStats, FreshSurfaceEntry, FreshSurfaceIdentity, FreshSurfacePool,
    DEFAULT_FRESH_POOL_TTL_MS,
};
pub use profile::{
    default_login_url, validate_profile_id, ProfileAuthStatus, ProfileMeta, ProfileStore,
};
pub use ram_guard::{MemoryProbe, RamGuard, RamGuardSnapshot, SystemMemoryProbe};
