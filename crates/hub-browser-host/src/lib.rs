//! Quản lý trình duyệt Chromium đa profile (dò tìm đa nền tảng + khung `ManagedChromeHost` ở Chặng 2).

pub mod locator;

pub use locator::{detect_available_browsers, BrowserKind, DetectedBrowser};
