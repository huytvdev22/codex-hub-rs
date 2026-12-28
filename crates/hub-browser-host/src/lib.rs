//! Quản lý trình duyệt Chromium đa profile, `ManagedChromeHost`, `FreshSurfacePool`,
//! `ProfileFailoverCoordinator`, `LimitStore` và tự tải *Chrome for Testing*.

pub mod binary_cookies;
pub mod bundle;
pub mod downloader;
pub mod failover;
pub mod failover_stores;
pub mod host;
pub mod limits;
pub mod locator;
pub mod pool;
pub mod profile;
pub mod ram_guard;
pub mod storage;

pub use binary_cookies::{parse_apple_binary_cookies, parse_apple_binary_cookies_at};

pub use bundle::{
    export_profiles_bundle, export_profiles_bundle_to_file, export_profiles_bundle_with_cookies,
    export_profiles_bundle_with_options, import_profiles_bundle,
    import_profiles_bundle_with_cookies, import_profiles_bundle_with_options,
    inspect_profiles_bundle, parse_selected_profile_keys, sanitize_portable_cookie,
    BundleExportOptions, BundleExportResult, BundleImportSummary, BundleInspectProfile,
    BundleInspectResult, BundleManifest, BundleManifestEntry, ImportedWebviewCookieBatch,
    PortableWebviewCookie, MAX_CHROME_PROFILE_FILE_BYTES,
};

pub use downloader::{
    download_chrome_for_testing, extract_zip_safely, parse_cft_stable_download, CftDownloadInfo,
    CftPlatform, CFT_JSON_ENDPOINT,
};
pub use failover::{
    FailoverDecision, FailoverSettings, InFlightGuard, InitialProfileResolution,
    ProfileFailoverCoordinator, QuotaFailureContext,
};
pub use failover_stores::{
    ProfileFailoverSettingsStore, ProfileQuotaCycleStore, QuotaCycleRecord, ThreadProfileBinding,
    ThreadProfileBindingStore,
};
pub use host::{
    ManagedBrowserController, ManagedChromeHost, ManagedChromeHostConfig, ProfileRuntimeInfo,
};
pub use limits::{
    classify_limit_status, classify_limit_status_with_buckets, format_reset_remaining_text,
    is_active_blocked_record, is_active_signed_out_record, is_unusual_traffic_summary,
    normalize_model_slug, parse_quota_reset_at_ms, LimitStatus, LimitStore, ProfileLimitRecord,
    BLOCKED_STATUS_TTL_MS, DEFAULT_QUOTA_COOLDOWN_MS,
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
pub use storage::{
    clear_profile_caches, inspect_storage, measure_total_cache_bytes, remove_orphan_storage,
    OrphanStorageItem, ProfileStorageItem, StorageCleanupResult, StorageReport,
};
