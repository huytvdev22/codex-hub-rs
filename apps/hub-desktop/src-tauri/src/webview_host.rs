//! `TauriWebviewHost` và `HybridDesktopHost`: chạy Native WebView (`WKWebView` / `WebView2`)
//! song song với `ManagedChromeHost` (CDP) theo cấu hình `BrowserEngineMode`.

use async_trait::async_trait;
#[cfg(target_os = "macos")]
use hub_browser_host::parse_apple_binary_cookies;
use hub_browser_host::{
    default_login_url, sanitize_portable_cookie, LimitStore, ManagedBrowserController,
    ManagedChromeHost, PortableWebviewCookie, ProfileAuthStatus, ProfileRuntimeInfo, ProfileStore,
};
use hub_cdp::{
    build_nav_ready_expr, build_nav_sentinel_script, build_promise_poll_script,
    generate_nav_sentinel_token, is_same_document_hash_navigation, parse_webview_eval_callback,
    register_webview_page, unregister_webview_page, urls_match_for_reload,
    wrap_eval_script_for_envelope, NativeWebviewPage, WebviewEvalOutcome, WEBVIEW_URL_PREFIX,
};
use hub_core::{
    AcquiredSurfaceDescriptor, BrowserEngineMode, BrowserSurfaceHost, BrowserWindowMode, HubError,
    LowResourceConfig, ProviderId, SurfaceAcquireRequest,
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::webview::cookie::time::OffsetDateTime;
use tauri::webview::cookie::{Cookie, Expiration, SameSite};
use tauri::webview::{DownloadEvent, PageLoadEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

const DEFAULT_WEBVIEW_URL: &str = "about:blank";
const INITIAL_LOAD_WAIT: Duration = Duration::from_secs(5);
const DEFAULT_MAX_TOTAL_WEBVIEW_TABS: usize = 4;
const DEFAULT_MAX_IDLE_WEBVIEW_TABS: usize = 2;
const DEFAULT_WEBVIEW_IDLE_TTL: Duration = Duration::from_secs(8 * 60);
const LOW_RESOURCE_WEBVIEW_IDLE_TTL: Duration = Duration::from_secs(4 * 60);
const WORKER_WINDOW_WIDTH: f64 = 860.0;
const WORKER_WINDOW_HEIGHT: f64 = 740.0;
const WORKER_MIN_WIDTH: f64 = 480.0;
const WORKER_MIN_HEIGHT: f64 = 520.0;
const LOGIN_WINDOW_WIDTH: f64 = 960.0;
const LOGIN_WINDOW_HEIGHT: f64 = 760.0;
const LOGIN_MIN_WIDTH: f64 = 640.0;
const LOGIN_MIN_HEIGHT: f64 = 520.0;

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn resolve_window_dimensions(hide_on_close: bool) -> ((f64, f64), (f64, f64)) {
    if hide_on_close {
        (
            (WORKER_WINDOW_WIDTH, WORKER_WINDOW_HEIGHT),
            (WORKER_MIN_WIDTH, WORKER_MIN_HEIGHT),
        )
    } else {
        (
            (LOGIN_WINDOW_WIDTH, LOGIN_WINDOW_HEIGHT),
            (LOGIN_MIN_WIDTH, LOGIN_MIN_HEIGHT),
        )
    }
}

/// Script giữ `document.visibilityState` = `'visible'` và duy trì `requestAnimationFrame`
/// qua `setTimeout` khi cửa sổ worker WebView bị ẩn trên macOS/Windows để tránh đóng băng streaming UI.
const WEBVIEW_BG_KEEPALIVE_INIT_SCRIPT: &str = r#"(() => {
  if (window.__codexHubBgKeepAliveInstalled) return;
  window.__codexHubBgKeepAliveInstalled = true;

  const origHiddenDesc = Object.getOwnPropertyDescriptor(Document.prototype, 'hidden');
  const isNativelyHidden = () => {
    try {
      if (origHiddenDesc && typeof origHiddenDesc.get === 'function') {
        return Boolean(origHiddenDesc.get.call(document));
      }
    } catch {}
    return false;
  };

  const defineVisibleGetter = (prop, value) => {
    try {
      Object.defineProperty(Document.prototype, prop, {
        configurable: true,
        enumerable: true,
        get: () => value,
      });
    } catch {}
  };

  defineVisibleGetter('hidden', false);
  defineVisibleGetter('visibilityState', 'visible');
  defineVisibleGetter('webkitHidden', false);
  defineVisibleGetter('webkitVisibilityState', 'visible');

  try {
    const origHasFocus = typeof Document.prototype.hasFocus === 'function'
      ? Document.prototype.hasFocus
      : null;
    if (origHasFocus) {
      Object.defineProperty(Document.prototype, 'hasFocus', {
        configurable: true,
        writable: true,
        value: function hasFocus() {
          if (isNativelyHidden()) return true;
          return origHasFocus.call(this);
        },
      });
    }
  } catch {}

  try {
    document.addEventListener(
      'visibilitychange',
      (e) => {
        if (isNativelyHidden()) {
          e.stopImmediatePropagation();
        }
      },
      true
    );
  } catch {}

  const origRaf = typeof window.requestAnimationFrame === 'function'
    ? window.requestAnimationFrame.bind(window)
    : null;
  const origCaf = typeof window.cancelAnimationFrame === 'function'
    ? window.cancelAnimationFrame.bind(window)
    : null;

  if (origRaf && origCaf) {
    let nextFakeId = -1;
    const fakeTimers = new Map();

    window.requestAnimationFrame = (cb) => {
      if (!isNativelyHidden()) {
        return origRaf(cb);
      }
      const fakeId = nextFakeId--;
      const timer = setTimeout(() => {
        fakeTimers.delete(fakeId);
        if (typeof cb === 'function') {
          cb(performance.now());
        }
      }, 16);
      fakeTimers.set(fakeId, timer);
      return fakeId;
    };

    window.cancelAnimationFrame = (id) => {
      if (fakeTimers.has(id)) {
        const timer = fakeTimers.get(id);
        fakeTimers.delete(id);
        clearTimeout(timer);
        return;
      }
      origCaf(id);
    };
  }

  try {
    if (navigator.locks && typeof navigator.locks.request === 'function') {
      navigator.locks
        .request('codex-hub-bg-keepalive', () => new Promise(() => {}))
        .catch(() => {});
    }
  } catch {}
})();"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WebviewPoolLimits {
    max_total_tabs: usize,
    max_idle_tabs: usize,
    idle_ttl: Duration,
}

impl WebviewPoolLimits {
    fn from_low_resource(cfg: &LowResourceConfig) -> Self {
        if cfg.enabled {
            let max_total = cfg.max_total_tabs.max(1);
            Self {
                max_total_tabs: max_total,
                max_idle_tabs: cfg.max_idle_tabs.min(max_total),
                idle_ttl: LOW_RESOURCE_WEBVIEW_IDLE_TTL,
            }
        } else {
            Self {
                max_total_tabs: DEFAULT_MAX_TOTAL_WEBVIEW_TABS,
                max_idle_tabs: DEFAULT_MAX_IDLE_WEBVIEW_TABS,
                idle_ttl: DEFAULT_WEBVIEW_IDLE_TTL,
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProfileKey {
    provider: ProviderId,
    profile_id: String,
}

impl ProfileKey {
    fn new(provider: ProviderId, profile_id: &str) -> Self {
        Self {
            provider,
            profile_id: profile_id.trim().to_ascii_lowercase(),
        }
    }
}

fn fnv1a_64(seed: u64, bytes: &[u8]) -> u64 {
    let mut hash = seed;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Tạo 16 byte UUID ổn định cho từng `(provider, profile_id)` để cô lập `WKWebsiteDataStore` / `WebView2`.
pub fn webview_profile_uuid_bytes(provider: ProviderId, profile_id: &str) -> [u8; 16] {
    let key = format!(
        "codex-hub-webview:{}:{}",
        provider.as_slug(),
        profile_id.trim().to_ascii_lowercase()
    );
    let hi = fnv1a_64(0xcbf2_9ce4_8422_2325, key.as_bytes());
    let lo = fnv1a_64(0x9e37_79b9_7f4a_7c15, key.as_bytes());
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&hi.to_be_bytes());
    out[8..].copy_from_slice(&lo.to_be_bytes());
    out[6] = (out[6] & 0x0f) | 0x40;
    out[8] = (out[8] & 0x3f) | 0x80;
    out
}

/// Định dạng UUID 16 byte ổn định của profile thành chuỗi chữ thường chuẩn (`xxxxxxxx-...`).
pub fn webview_profile_uuid_string(provider: ProviderId, profile_id: &str) -> String {
    let b = webview_profile_uuid_bytes(provider, profile_id);
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

#[cfg(target_os = "macos")]
fn extract_plist_string_value(plist_xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let after_key = plist_xml
        .find(&needle)
        .map(|idx| &plist_xml[idx + needle.len()..])?;
    let trimmed = after_key.trim_start();
    let rest = trimmed.strip_prefix("<string>")?;
    let end = rest.find("</string>")?;
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

#[cfg(target_os = "macos")]
fn resolve_macos_webkit_store_dir(
    provider: ProviderId,
    profile_id: &str,
) -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    let exe = std::env::current_exe().ok()?;
    let app_key = exe
        .parent()
        .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("MacOS"))
        .and_then(|p| p.parent())
        .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("Contents"))
        .and_then(|contents| {
            let plist_path = contents.join("Info.plist");
            let xml = std::fs::read_to_string(plist_path).ok()?;
            extract_plist_string_value(&xml, "CFBundleIdentifier")
        })
        .or_else(|| {
            exe.file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
        })?;
    let uuid = webview_profile_uuid_string(provider, profile_id);
    Some(
        home.join("Library")
            .join("WebKit")
            .join(app_key)
            .join("WebsiteDataStore")
            .join(uuid),
    )
}

#[cfg(target_os = "macos")]
fn resolve_macos_webkit_cookie_file(
    provider: ProviderId,
    profile_id: &str,
) -> Option<std::path::PathBuf> {
    resolve_macos_webkit_store_dir(provider, profile_id)
        .map(|dir| dir.join("Cookies").join("Cookies.binarycookies"))
}

#[cfg(any(target_os = "macos", test))]
fn merge_disk_and_live_cookies(
    disk: Vec<PortableWebviewCookie>,
    live: Vec<PortableWebviewCookie>,
) -> Vec<PortableWebviewCookie> {
    let mut merged: Vec<PortableWebviewCookie> =
        disk.iter().filter_map(sanitize_portable_cookie).collect();
    let mut index_by_key: HashMap<(String, String, String), usize> = HashMap::new();
    for (idx, c) in merged.iter().enumerate() {
        let key = (
            c.name.clone(),
            c.domain.trim_start_matches('.').to_ascii_lowercase(),
            c.path.clone(),
        );
        index_by_key.insert(key, idx);
    }

    for raw in live {
        let Some(clean) = sanitize_portable_cookie(&raw) else {
            continue;
        };
        let key = (
            clean.name.clone(),
            clean.domain.trim_start_matches('.').to_ascii_lowercase(),
            clean.path.clone(),
        );
        if let Some(&idx) = index_by_key.get(&key) {
            let entry = &mut merged[idx];
            // Cập nhật giá trị mới từ tab đang mở nhưng giữ nguyên domain (có dấu `.`) và same_site từ đĩa.
            entry.value = clean.value;
            entry.expires_unix = clean.expires_unix.or(entry.expires_unix);
            entry.secure = clean.secure;
            entry.http_only = clean.http_only;
            if entry.same_site.as_deref() == Some("none") && !entry.secure {
                entry.same_site = None;
            }
        } else {
            let idx = merged.len();
            merged.push(clean);
            index_by_key.insert(key, idx);
        }
    }
    merged
}

#[cfg(target_os = "windows")]
fn windows_export_cookies(
    win: &tauri::WebviewWindow,
) -> Result<Vec<PortableWebviewCookie>, HubError> {
    use webview2_com::{
        take_pwstr, GetCookiesCompletedHandler,
        Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_2, COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX,
            COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE, COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT,
        },
    };
    use windows_core::{Interface, BOOL, PCWSTR, PWSTR};

    let (tx, rx) = std::sync::mpsc::channel::<Result<Vec<PortableWebviewCookie>, String>>();
    let tx_outer = tx.clone();
    win.with_webview(move |platform_wv| {
        let init_res: Result<(), String> = (|| unsafe {
            let core = platform_wv
                .controller()
                .CoreWebView2()
                .map_err(|e| format!("CoreWebView2 lỗi: {e}"))?;
            let core2 = core
                .cast::<ICoreWebView2_2>()
                .map_err(|e| format!("ICoreWebView2_2 không khả dụng: {e}"))?;
            let mgr = core2
                .CookieManager()
                .map_err(|e| format!("CookieManager lỗi: {e}"))?;
            let tx_cb = tx.clone();
            mgr.GetCookies(
                PCWSTR::null(),
                &GetCookiesCompletedHandler::create(Box::new(move |hr, list| {
                    let result = (|| -> Result<Vec<PortableWebviewCookie>, String> {
                        hr.map_err(|e| format!("GetCookies lỗi: {e}"))?;
                        let Some(cookies) = list else {
                            return Ok(Vec::new());
                        };
                        let mut count = 0u32;
                        cookies
                            .Count(&mut count)
                            .map_err(|e| format!("Count cookies lỗi: {e}"))?;
                        let mut out = Vec::with_capacity(count as usize);
                        for idx in 0..count {
                            let Ok(c) = cookies.GetValueAtIndex(idx) else {
                                continue;
                            };
                            let mut name_p = PWSTR::null();
                            let mut val_p = PWSTR::null();
                            let mut dom_p = PWSTR::null();
                            let mut path_p = PWSTR::null();
                            if c.Name(&mut name_p).is_err()
                                || c.Value(&mut val_p).is_err()
                                || c.Domain(&mut dom_p).is_err()
                                || c.Path(&mut path_p).is_err()
                            {
                                continue;
                            }
                            let name = take_pwstr(name_p);
                            let value = take_pwstr(val_p);
                            let domain = take_pwstr(dom_p);
                            let path = take_pwstr(path_p);

                            let mut http_only = BOOL(0);
                            let _ = c.IsHttpOnly(&mut http_only);
                            let mut secure = BOOL(0);
                            let _ = c.IsSecure(&mut secure);
                            let mut is_session = BOOL(0);
                            let _ = c.IsSession(&mut is_session);
                            let mut exp = -1.0f64;
                            let _ = c.Expires(&mut exp);
                            let mut ss = COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX;
                            let _ = c.SameSite(&mut ss);

                            let same_site = match ss {
                                COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT => {
                                    Some("strict".to_string())
                                }
                                COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE if secure.as_bool() => {
                                    Some("none".to_string())
                                }
                                COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX => Some("lax".to_string()),
                                _ => None,
                            };
                            let expires_unix =
                                if is_session.as_bool() || exp <= 0.0 || !exp.is_finite() {
                                    None
                                } else {
                                    Some(exp.round() as i64)
                                };
                            let candidate = PortableWebviewCookie {
                                name,
                                value,
                                domain,
                                path,
                                expires_unix,
                                secure: secure.as_bool(),
                                http_only: http_only.as_bool(),
                                same_site,
                            };
                            if let Some(clean) = sanitize_portable_cookie(&candidate) {
                                out.push(clean);
                            }
                        }
                        Ok(out)
                    })();
                    let _ = tx_cb.send(result);
                    Ok(())
                })),
            )
            .map_err(|e| format!("Gọi GetCookies thất bại: {e}"))?;
            Ok(())
        })();
        if let Err(err) = init_res {
            let _ = tx_outer.send(Err(err));
        }
    })
    .map_err(|e| {
        HubError::Upstream(format!(
            "Không chạy được with_webview để export cookie: {e}"
        ))
    })?;

    rx.recv_timeout(Duration::from_secs(12))
        .map_err(|e| HubError::Upstream(format!("Quá thời gian chờ export cookie WebView2: {e}")))?
        .map_err(HubError::Upstream)
}

#[cfg(target_os = "windows")]
fn windows_import_cookies(
    win: &tauri::WebviewWindow,
    cookies: Vec<PortableWebviewCookie>,
) -> Result<usize, HubError> {
    use webview2_com::{
        GetCookiesCompletedHandler,
        Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_2, COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX,
            COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE, COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT,
        },
    };
    use windows_core::{Interface, HSTRING, PCWSTR};

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let sanitized: Vec<PortableWebviewCookie> = cookies
        .iter()
        .filter_map(sanitize_portable_cookie)
        .filter(|c| c.expires_unix.is_none_or(|ts| ts > now_unix))
        .collect();
    if sanitized.is_empty() {
        return Ok(0);
    }

    let (tx, rx) = std::sync::mpsc::channel::<Result<usize, String>>();
    let tx_outer = tx.clone();
    win.with_webview(move |platform_wv| {
        let init_res: Result<(), String> = (|| unsafe {
            let core = platform_wv
                .controller()
                .CoreWebView2()
                .map_err(|e| format!("CoreWebView2 lỗi: {e}"))?;
            let core2 = core
                .cast::<ICoreWebView2_2>()
                .map_err(|e| format!("ICoreWebView2_2 không khả dụng: {e}"))?;
            let mgr = core2
                .CookieManager()
                .map_err(|e| format!("CookieManager lỗi: {e}"))?;

            let fallback_exp = (now_unix + 30 * 86_400) as f64;
            let mut added = 0usize;
            let mut failed = 0usize;
            for c in &sanitized {
                let is_host_prefix = c.name.starts_with("__Host-");
                let is_secure_prefix = c.name.starts_with("__Secure-");
                let domain_str = if is_host_prefix {
                    c.domain.trim_start_matches('.')
                } else {
                    c.domain.as_str()
                };
                let path_str = if is_host_prefix {
                    "/"
                } else {
                    c.path.as_str()
                };
                let is_secure = if is_host_prefix || is_secure_prefix {
                    true
                } else {
                    c.secure
                };
                let name = HSTRING::from(c.name.as_str());
                let value = HSTRING::from(c.value.as_str());
                let domain = HSTRING::from(domain_str);
                let path = HSTRING::from(path_str);
                let win32_cookie = match mgr.CreateCookie(&name, &value, &domain, &path) {
                    Ok(ck) => ck,
                    Err(err) => {
                        failed += 1;
                        eprintln!(
                            "[codex-hub-desktop] Bỏ qua cookie '{}' domain '{}': CreateCookie lỗi: {err}",
                            c.name, domain_str
                        );
                        continue;
                    }
                };
                let exp = c.expires_unix.map(|ts| ts as f64).unwrap_or(fallback_exp);
                let _ = win32_cookie.SetExpires(exp);
                let _ = win32_cookie.SetIsHttpOnly(c.http_only);
                let _ = win32_cookie.SetIsSecure(is_secure);
                let same_site = match c.same_site.as_deref() {
                    Some("strict") => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT,
                    Some("none") if is_secure => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE,
                    _ => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX,
                };
                let _ = win32_cookie.SetSameSite(same_site);
                match mgr.AddOrUpdateCookie(&win32_cookie) {
                    Ok(()) => added += 1,
                    Err(err) => {
                        failed += 1;
                        eprintln!(
                            "[codex-hub-desktop] AddOrUpdateCookie thất bại cho '{}' ({}): {err}",
                            c.name, domain_str
                        );
                    }
                }
            }
            if failed > 0 {
                eprintln!(
                    "[codex-hub-desktop] WebView2 import cookie hoàn tất: {added} thành công, {failed} thất bại."
                );
            }

            // Barrier đồng bộ Mojo pipe: đảm bảo Chromium NetworkService đã xử lý xong mọi AddOrUpdateCookie.
            let tx_cb = tx.clone();
            mgr.GetCookies(
                PCWSTR::null(),
                &GetCookiesCompletedHandler::create(Box::new(move |hr, _list| {
                    if let Err(err) = hr {
                        let _ = tx_cb.send(Err(format!("Cookie sync barrier GetCookies lỗi: {err}")));
                    } else {
                        let _ = tx_cb.send(Ok(added));
                    }
                    Ok(())
                })),
            )
            .map_err(|e| format!("Gọi cookie barrier GetCookies thất bại: {e}"))?;
            Ok(())
        })();
        if let Err(err) = init_res {
            let _ = tx_outer.send(Err(err));
        }
    })
    .map_err(|e| HubError::Upstream(format!("Không chạy được with_webview để import cookie: {e}")))?;

    rx.recv_timeout(Duration::from_secs(12))
        .map_err(|e| HubError::Upstream(format!("Quá thời gian chờ import cookie WebView2: {e}")))?
        .map_err(HubError::Upstream)
}

#[cfg(target_os = "windows")]
fn windows_delete_all_cookies(win: &tauri::WebviewWindow) -> Result<(), HubError> {
    use webview2_com::{
        GetCookiesCompletedHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2_2,
    };
    use windows_core::{Interface, PCWSTR};

    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let tx_outer = tx.clone();
    win.with_webview(move |platform_wv| {
        let init_res: Result<(), String> = (|| unsafe {
            let core = platform_wv
                .controller()
                .CoreWebView2()
                .map_err(|e| format!("CoreWebView2 lỗi: {e}"))?;
            let core2 = core
                .cast::<ICoreWebView2_2>()
                .map_err(|e| format!("ICoreWebView2_2 không khả dụng: {e}"))?;
            let mgr = core2
                .CookieManager()
                .map_err(|e| format!("CookieManager lỗi: {e}"))?;
            mgr.DeleteAllCookies()
                .map_err(|e| format!("DeleteAllCookies lỗi: {e}"))?;
            let tx_cb = tx.clone();
            mgr.GetCookies(
                PCWSTR::null(),
                &GetCookiesCompletedHandler::create(Box::new(move |hr, _list| {
                    if let Err(err) = hr {
                        let _ = tx_cb.send(Err(format!("Cookie clear barrier lỗi: {err}")));
                    } else {
                        let _ = tx_cb.send(Ok(()));
                    }
                    Ok(())
                })),
            )
            .map_err(|e| format!("Gọi cookie clear barrier GetCookies thất bại: {e}"))?;
            Ok(())
        })();
        if let Err(err) = init_res {
            let _ = tx_outer.send(Err(err));
        }
    })
    .map_err(|e| HubError::Upstream(format!("Không chạy được with_webview để xóa cookie: {e}")))?;

    rx.recv_timeout(Duration::from_secs(12))
        .map_err(|e| HubError::Upstream(format!("Quá thời gian chờ xóa cookie WebView2: {e}")))?
        .map_err(HubError::Upstream)
}

fn tauri_cookie_to_portable(cookie: &Cookie<'_>) -> Option<PortableWebviewCookie> {
    let secure = cookie.secure().unwrap_or(false);
    let same_site = cookie.same_site().and_then(|s| match s {
        SameSite::Lax => Some("lax".to_string()),
        SameSite::Strict => Some("strict".to_string()),
        SameSite::None if secure => Some("none".to_string()),
        SameSite::None => None,
    });
    let candidate = PortableWebviewCookie {
        name: cookie.name().to_string(),
        value: cookie.value().to_string(),
        domain: cookie.domain().unwrap_or_default().to_string(),
        path: cookie.path().unwrap_or("/").to_string(),
        expires_unix: cookie.expires_datetime().map(|dt| dt.unix_timestamp()),
        secure,
        http_only: cookie.http_only().unwrap_or(false),
        same_site,
    };
    sanitize_portable_cookie(&candidate)
}

fn build_cookie_header_for_url(url: &str, cookies: &[PortableWebviewCookie]) -> Option<String> {
    let parsed = tauri::Url::parse(url).ok()?;
    let scheme = parsed.scheme();
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path();
    let mut pairs = Vec::new();
    for cookie in cookies {
        if cookie.secure && scheme != "https" {
            continue;
        }
        let dom = cookie
            .domain
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if dom.is_empty() {
            continue;
        }
        let domain_matches = host == dom || host.ends_with(&format!(".{dom}"));
        if !domain_matches {
            continue;
        }
        let cp = if cookie.path.trim().is_empty() {
            "/"
        } else {
            cookie.path.trim()
        };
        let path_matches = path == cp
            || (path.starts_with(cp)
                && (cp.ends_with('/') || path.as_bytes().get(cp.len()) == Some(&b'/')));
        if !path_matches {
            continue;
        }
        let name = cookie.name.trim();
        if !name.is_empty() {
            pairs.push(format!("{name}={}", cookie.value));
        }
    }
    if pairs.is_empty() {
        None
    } else {
        Some(pairs.join("; "))
    }
}

fn portable_cookie_to_tauri(raw: &PortableWebviewCookie) -> Option<Cookie<'static>> {
    let clean = sanitize_portable_cookie(raw)?;
    // Bù hành vi `cookie::Cookie::domain()` luôn strip_prefix(".") 1 dấu chấm:
    // truyền `..example.com` để `cookie.domain()` trả đúng `.example.com` cho NSHTTPCookieDomain.
    let domain_arg = if clean.domain.starts_with('.') {
        format!(".{}", clean.domain)
    } else {
        clean.domain
    };
    let mut builder = Cookie::build((clean.name, clean.value))
        .domain(domain_arg)
        .path(clean.path)
        .secure(clean.secure)
        .http_only(clean.http_only);
    if let Some(ts) = clean.expires_unix {
        if let Ok(dt) = OffsetDateTime::from_unix_timestamp(ts) {
            builder = builder.expires(Expiration::DateTime(dt));
        }
    }
    if let Some(ss) = clean.same_site.as_deref() {
        let same_site = match ss {
            "lax" => Some(SameSite::Lax),
            "strict" => Some(SameSite::Strict),
            "none" if clean.secure => Some(SameSite::None),
            _ => None,
        };
        if let Some(val) = same_site {
            builder = builder.same_site(val);
        }
    }
    Some(builder.build())
}

fn sanitize_label_segment(raw: &str) -> String {
    let s: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if s.is_empty() {
        "default".to_string()
    } else {
        s
    }
}

#[derive(Debug, Default)]
struct WebviewDownloadState {
    allowed_dir: Option<PathBuf>,
    pending_path: Option<PathBuf>,
    completed_path: Option<PathBuf>,
    failed: bool,
}

fn sanitize_download_filename(raw: &str) -> String {
    let trimmed = raw
        .replace(['/', '\\', '\0'], "_")
        .trim_matches(['.', ' '])
        .to_string();
    let cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "gemini-download.bin".to_string()
    } else {
        cleaned.chars().take(120).collect()
    }
}

fn resolve_safe_download_destination(
    dir: &Path,
    suggested_dest: &Path,
    url: &tauri::Url,
) -> PathBuf {
    let candidate = suggested_dest
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            url.path_segments()
                .and_then(|mut segs| segs.next_back())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("gemini-download.bin");
    dir.join(sanitize_download_filename(candidate))
}

/// Triển khai `NativeWebviewPage` gắn với 1 cửa sổ `tauri::WebviewWindow`.
pub struct TauriWebviewPage {
    app: AppHandle,
    label: String,
    closed: Arc<AtomicBool>,
    loaded: Arc<AtomicBool>,
    eval_lock: AsyncMutex<()>,
    download_state: Arc<Mutex<WebviewDownloadState>>,
}

impl TauriWebviewPage {
    async fn wait_initial_load(&self, timeout: Duration) {
        if self.loaded.load(Ordering::Acquire) {
            return;
        }
        let deadline = Instant::now() + timeout.min(INITIAL_LOAD_WAIT);
        while !self.loaded.load(Ordering::Acquire) && !self.is_closed() && Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    async fn eval_raw(&self, js: &str, timeout: Duration) -> Result<String, HubError> {
        if self.is_closed() {
            return Err(HubError::Upstream(format!(
                "Cửa sổ Native WebView '{}' đã đóng",
                self.label
            )));
        }
        self.wait_initial_load(timeout).await;
        let Some(win) = self.app.get_webview_window(&self.label) else {
            self.closed.store(true, Ordering::Release);
            return Err(HubError::Upstream(format!(
                "Không tìm thấy cửa sổ Native WebView '{}'",
                self.label
            )));
        };

        let (tx, rx) = oneshot::channel::<String>();
        let tx_cell = Arc::new(Mutex::new(Some(tx)));
        win.eval_with_callback(js, move |res| {
            if let Ok(mut guard) = tx_cell.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.send(res);
                }
            }
        })
        .map_err(|e| HubError::Upstream(format!("Lỗi gọi eval_with_callback trên WebView: {e}")))?;

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(raw)) => Ok(raw),
            Ok(Err(_)) => Err(HubError::Upstream(format!(
                "Callback eval trên Native WebView '{}' bị hủy",
                self.label
            ))),
            Err(_) => Err(HubError::BrowserIdleTimeout {
                elapsed_ms: timeout.as_millis() as u64,
                message: format!(
                    "Quá thời gian chờ phản hồi JS từ Native WebView '{}'",
                    self.label
                ),
            }),
        }
    }
}

#[async_trait]
impl NativeWebviewPage for TauriWebviewPage {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire) || self.app.get_webview_window(&self.label).is_none()
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        unregister_webview_page(&self.label);
        if let Some(win) = self.app.get_webview_window(&self.label) {
            let _ = win.destroy();
        }
    }

    async fn navigate(&self, url: &str, timeout: Duration) -> Result<(), HubError> {
        let Some(win) = self.app.get_webview_window(&self.label) else {
            self.closed.store(true, Ordering::Release);
            return Err(HubError::Upstream(format!(
                "Không tìm thấy cửa sổ Native WebView '{}'",
                self.label
            )));
        };
        let parsed = tauri::Url::parse(url)
            .map_err(|e| HubError::InvalidRequest(format!("URL không hợp lệ '{url}': {e}")))?;

        let expecting_non_blank = !url.trim().eq_ignore_ascii_case("about:blank");
        let mut cur_href = String::new();
        let mut sentinel: Option<String> = None;
        if expecting_non_blank {
            let token = generate_nav_sentinel_token();
            let sentinel_script = build_nav_sentinel_script(&token);
            if let Ok(val) = self
                .eval_value(&sentinel_script, Duration::from_millis(1_200))
                .await
            {
                cur_href = val.as_str().unwrap_or("").to_string();
                if !is_same_document_hash_navigation(&cur_href, url) {
                    sentinel = Some(token);
                }
            }
        }
        let is_same_url = sentinel.is_some() && urls_match_for_reload(&cur_href, url);

        self.loaded.store(false, Ordering::Release);
        if is_same_url {
            if let Err(reload_err) = win.reload() {
                eprintln!(
                    "[webview_host] win.reload() lỗi cho '{}', fallback sang win.navigate: {}",
                    url, reload_err
                );
                win.navigate(parsed).map_err(|e| {
                    HubError::Upstream(format!("Điều hướng WebView tới '{url}' lỗi: {e}"))
                })?;
            }
        } else {
            win.navigate(parsed).map_err(|e| {
                HubError::Upstream(format!("Điều hướng WebView tới '{url}' lỗi: {e}"))
            })?;
        }

        let start = Instant::now();
        let ready_expr = build_nav_ready_expr(expecting_non_blank, sentinel.as_deref());
        let mut did_stall_fallback = false;

        loop {
            let elapsed = start.elapsed();
            if elapsed >= timeout {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: elapsed.as_millis() as u64,
                    message: format!("Quá thời gian chờ tải trang '{url}' trên Native WebView"),
                });
            }
            if self.is_closed() {
                return Err(HubError::Upstream(format!(
                    "Cửa sổ Native WebView '{}' bị đóng khi đang tải '{url}'",
                    self.label
                )));
            }
            if !did_stall_fallback && sentinel.is_some() && elapsed >= Duration::from_millis(3_500)
            {
                did_stall_fallback = true;
                if is_same_url {
                    let _ = win.reload();
                } else {
                    let url_json =
                        serde_json::to_string(url).unwrap_or_else(|_| "\"\"".to_string());
                    let fallback_js = format!(
                        "(() => {{ try {{ window.onbeforeunload = null; }} catch {{}} location.replace({url_json}); return true; }})()"
                    );
                    let _ = self
                        .eval_value(&fallback_js, Duration::from_millis(1_200))
                        .await;
                }
            }
            let remaining = timeout.saturating_sub(elapsed);
            let step = remaining.min(Duration::from_millis(1_500));
            if let Ok(val) = self.eval_value(&ready_expr, step).await {
                if val.is_string() {
                    return Ok(());
                }
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }

    async fn eval_value(&self, expression: &str, timeout: Duration) -> Result<Value, HubError> {
        let _guard = self.eval_lock.lock().await;
        let deadline = Instant::now() + timeout;
        let wrapped = wrap_eval_script_for_envelope(expression);
        let raw = self.eval_raw(&wrapped, timeout).await?;
        match parse_webview_eval_callback(&raw)? {
            WebviewEvalOutcome::Ready(val) => Ok(val),
            WebviewEvalOutcome::Pending(promise_id) => {
                let poll_js = build_promise_poll_script(&promise_id);
                loop {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(HubError::BrowserIdleTimeout {
                            elapsed_ms: timeout.as_millis() as u64,
                            message: "Quá thời gian chờ Promise trên Native WebView".to_string(),
                        });
                    }
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        continue;
                    }
                    let poll_raw = self.eval_raw(&poll_js, remaining).await?;
                    match parse_webview_eval_callback(&poll_raw)? {
                        WebviewEvalOutcome::Ready(val) => return Ok(val),
                        WebviewEvalOutcome::Pending(_) => continue,
                    }
                }
            }
        }
    }

    async fn click_at(&self, x: f64, y: f64, timeout: Duration) -> Result<(), HubError> {
        let js = format!(
            r#"(() => {{
  const rawEl = document.elementFromPoint({x}, {y});
  if (!rawEl) return false;
  const inSlider = Boolean(typeof rawEl.closest === 'function' && rawEl.closest('[role="slider"], [data-reasoning-slider="true"]'));
  const el = inSlider
    ? ((typeof rawEl.closest === 'function' && rawEl.closest('[role="slider"], [data-orientation="horizontal"], input')) || rawEl)
    : ((typeof rawEl.closest === 'function' && rawEl.closest('button, a, [role="button"], [role="option"], [role="menuitem"], [role="menuitemradio"], [role="menuitemcheckbox"], [role="radio"], gem-menu-item, input, textarea, [contenteditable="true"]')) || rawEl);
  if (el.disabled || (typeof el.getAttribute === 'function' && el.getAttribute('aria-disabled') === 'true')) return false;
  if (typeof el.scrollIntoView === 'function') el.scrollIntoView({{ block: 'nearest', inline: 'nearest' }});
  const opts = {{ bubbles: true, cancelable: true, composed: true, view: window, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true, clientX: {x}, clientY: {y} }};
  try {{ el.dispatchEvent(new PointerEvent('pointerdown', {{ ...opts, buttons: 1 }})); }} catch {{}}
  el.dispatchEvent(new MouseEvent('mousedown', {{ ...opts, buttons: 1 }}));
  if (typeof el.focus === 'function') el.focus();
  if (document.activeElement === el && (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT' || el.getAttribute?.('contenteditable') === 'true')) {{
    try {{ el.dispatchEvent(new FocusEvent('focus', {{ bubbles: false, composed: true }})); }} catch {{}}
    try {{ el.dispatchEvent(new FocusEvent('focusin', {{ bubbles: true, composed: true }})); }} catch {{}}
  }}
  try {{ el.dispatchEvent(new PointerEvent('pointerup', {{ ...opts, buttons: 0 }})); }} catch {{}}
  el.dispatchEvent(new MouseEvent('mouseup', {{ ...opts, buttons: 0 }}));
  if (!inSlider) {{
    if (typeof el.click === 'function') el.click();
    else el.dispatchEvent(new MouseEvent('click', opts));
  }}
  return true;
}})()"#
        );
        let _ = self.eval_value(&js, timeout).await?;
        Ok(())
    }

    async fn insert_text(&self, text: &str, timeout: Duration) -> Result<(), HubError> {
        let text_json = serde_json::to_string(text)
            .map_err(|e| HubError::Internal(format!("Serialize text lỗi: {e}")))?;
        let js = build_webview_insert_text_js(&text_json);
        let _ = self.eval_value(&js, timeout).await?;
        Ok(())
    }

    async fn press_key(
        &self,
        key: &str,
        code: &str,
        text: Option<&str>,
        timeout: Duration,
    ) -> Result<(), HubError> {
        let key_json = serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_string());
        let code_json = serde_json::to_string(code).unwrap_or_else(|_| "\"\"".to_string());
        let text_json =
            serde_json::to_string(text.unwrap_or("")).unwrap_or_else(|_| "\"\"".to_string());
        let js = format!(
            r#"(() => {{
  const el = document.activeElement || document.body;
  if (!el) return false;
  const key = {key_json};
  const code = {code_json};
  const txt = {text_json};
  const keyCodeMap = {{ Enter: 13, Escape: 27, Backspace: 8, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Home: 36, End: 35 }};
  const keyCode = keyCodeMap[key] || 0;
  const init = {{ key, code, keyCode, which: keyCode, bubbles: true, cancelable: true }};
  const readLen = () => {{
    if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') return String(el.value || '').length;
    return String(el.textContent || '').length;
  }};
  const beforeLen = key === 'Backspace' ? readLen() : 0;
  el.dispatchEvent(new KeyboardEvent('keydown', init));
  if (key === 'Enter' && el.tagName === 'TEXTAREA') {{
    const form = el.closest('form');
    if (form && typeof form.requestSubmit === 'function') form.requestSubmit();
  }} else if (key === 'Backspace') {{
    // Chỉ gọi execCommand('delete') nếu keydown chưa tự xóa ký tự (chống xóa đúp 2 ký tự trên React Lexical).
    if (readLen() >= beforeLen) {{
      try {{ document.execCommand('delete'); }} catch {{}}
    }}
  }} else if (txt && (key.length === 1)) {{
    try {{ document.execCommand('insertText', false, txt); }} catch {{}}
  }}
  el.dispatchEvent(new KeyboardEvent('keyup', init));
  return true;
}})()"#
        );
        let _ = self.eval_value(&js, timeout).await?;
        Ok(())
    }

    async fn select_all_and_delete(&self, timeout: Duration) -> Result<(), HubError> {
        let js = r#"(() => {
  const el = document.activeElement;
  if (!el) return false;
  if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {
    try { el.select(); } catch {}
    let deleted = false;
    try { deleted = document.execCommand('delete'); } catch {}
    if (!deleted || (el.value || '').length > 0) {
      const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
      if (setter) setter.call(el, '');
      else el.value = '';
      el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'deleteContentBackward' }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    }
    return true;
  }
  try { document.execCommand('selectAll'); } catch {}
  try { document.execCommand('delete'); } catch {}
  if ((el.textContent || '').trim().length > 0) {
    el.textContent = '';
    el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'deleteContentBackward' }));
  }
  return true;
})()"#;
        let _ = self.eval_value(js, timeout).await?;
        Ok(())
    }

    async fn cookie_header_for_url(&self, url: &str) -> Result<Option<String>, HubError> {
        if self.is_closed() {
            return Ok(None);
        }
        let Some(win) = self.app.get_webview_window(&self.label) else {
            self.closed.store(true, Ordering::Release);
            return Ok(None);
        };
        let raw = win.cookies().map_err(|e| {
            HubError::Upstream(format!("Không đọc được cookie từ Native WebView: {e}"))
        })?;
        let portable: Vec<PortableWebviewCookie> =
            raw.iter().filter_map(tauri_cookie_to_portable).collect();
        Ok(build_cookie_header_for_url(url, &portable))
    }

    async fn block_downloads(&self) -> Result<(), HubError> {
        if let Ok(mut st) = self.download_state.lock() {
            st.allowed_dir = None;
            st.pending_path = None;
            st.completed_path = None;
            st.failed = false;
        }
        Ok(())
    }

    async fn allow_downloads_to(&self, download_dir: &Path) -> Result<(), HubError> {
        if let Ok(mut st) = self.download_state.lock() {
            st.allowed_dir = Some(download_dir.to_path_buf());
            st.pending_path = None;
            st.completed_path = None;
            st.failed = false;
        }
        Ok(())
    }

    async fn take_completed_download(&self) -> Result<Option<PathBuf>, HubError> {
        let candidate = self
            .download_state
            .lock()
            .ok()
            .and_then(|st| st.completed_path.clone());
        let Some(path) = candidate else {
            return Ok(None);
        };
        if std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 0) {
            if let Ok(mut st) = self.download_state.lock() {
                st.completed_path = None;
                st.pending_path = None;
            }
            return Ok(Some(path));
        }
        Ok(None)
    }

    async fn has_download_started(&self) -> Result<bool, HubError> {
        Ok(self
            .download_state
            .lock()
            .is_ok_and(|st| st.pending_path.is_some() || st.completed_path.is_some()))
    }
}

struct WebviewSurfaceEntry {
    surface_id: String,
    key: ProfileKey,
    conversation_key: Option<String>,
    in_use: bool,
    last_used_at: Instant,
    page: Arc<TauriWebviewPage>,
}

struct WebviewHostState {
    surfaces: HashMap<String, WebviewSurfaceEntry>,
    retained_by_conv: HashMap<(ProfileKey, String), String>,
    login_windows: HashMap<ProfileKey, String>,
}

/// Quản lý các cửa sổ Native WebView (`WKWebView` / `WebView2`) của Tauri v2 không dùng CDP.
pub struct TauriWebviewHost {
    app_handle: Mutex<Option<AppHandle>>,
    profiles: ProfileStore,
    limits_store: LimitStore,
    state: Arc<AsyncMutex<WebviewHostState>>,
    window_modes: Arc<Mutex<HashMap<ProfileKey, BrowserWindowMode>>>,
    limits: Arc<RwLock<WebviewPoolLimits>>,
    seq: AtomicU64,
}

impl TauriWebviewHost {
    pub fn new(hub_home: &std::path::Path, initial_low_resource: LowResourceConfig) -> Self {
        Self {
            app_handle: Mutex::new(None),
            profiles: ProfileStore::new(hub_home),
            limits_store: LimitStore::new(hub_home),
            state: Arc::new(AsyncMutex::new(WebviewHostState {
                surfaces: HashMap::new(),
                retained_by_conv: HashMap::new(),
                login_windows: HashMap::new(),
            })),
            window_modes: Arc::new(Mutex::new(HashMap::new())),
            limits: Arc::new(RwLock::new(WebviewPoolLimits::from_low_resource(
                &initial_low_resource,
            ))),
            seq: AtomicU64::new(1),
        }
    }

    fn mark_login_completed(
        profiles: &ProfileStore,
        limits_store: &LimitStore,
        provider: ProviderId,
        profile_id: &str,
    ) {
        let _ = profiles.set_auth_status(provider, profile_id, ProfileAuthStatus::SignedIn);
        let _ = profiles.touch_last_used(provider, profile_id);
        let _ = limits_store.clear_auth_signed_out(provider, profile_id, unix_now_ms());
    }

    fn current_limits(&self) -> WebviewPoolLimits {
        self.limits
            .read()
            .map(|g| *g)
            .unwrap_or_else(|_| WebviewPoolLimits::from_low_resource(&LowResourceConfig::default()))
    }

    fn is_window_visible(&self, label: &str) -> bool {
        self.app_handle
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .and_then(|app| app.get_webview_window(label))
            .and_then(|w| w.is_visible().ok())
            .unwrap_or(false)
    }

    fn remove_surface_locked(
        st: &mut WebviewHostState,
        surface_id: &str,
    ) -> Option<Arc<TauriWebviewPage>> {
        let removed = st.surfaces.remove(surface_id)?;
        if let Some(conv) = &removed.conversation_key {
            let ck = (removed.key.clone(), conv.clone());
            if st.retained_by_conv.get(&ck).map(String::as_str) == Some(surface_id) {
                st.retained_by_conv.remove(&ck);
            }
        }
        st.retained_by_conv.retain(|_, sid| sid != surface_id);
        Some(removed.page)
    }

    /// Đóng các tab WebView đang rảnh đã quá hạn `idle_ttl` hoặc vượt trần `max_idle_tabs`.
    pub async fn reap_idle_surfaces(&self) -> usize {
        self.evict_idle_surfaces(None, false).await
    }

    /// Đóng toàn bộ WebView của danh sách `providers` chỉ định (dùng khi đổi `BrowserEngineMode`).
    pub async fn stop_providers(&self, providers: &[ProviderId]) {
        if providers.is_empty() {
            return;
        }
        let (pages, login_labels) = {
            let mut st = self.state.lock().await;
            let ids: Vec<String> = st
                .surfaces
                .values()
                .filter(|e| providers.contains(&e.key.provider))
                .map(|e| e.surface_id.clone())
                .collect();
            let mut closing = Vec::new();
            for id in ids {
                if let Some(page) = Self::remove_surface_locked(&mut st, &id) {
                    closing.push(page);
                }
            }
            st.retained_by_conv
                .retain(|(k, _), _| !providers.contains(&k.provider));
            let login_keys: Vec<ProfileKey> = st
                .login_windows
                .keys()
                .filter(|k| providers.contains(&k.provider))
                .cloned()
                .collect();
            let mut logins = Vec::new();
            for k in login_keys {
                if let Some(label) = st.login_windows.remove(&k) {
                    logins.push(label);
                }
            }
            (closing, logins)
        };
        for page in pages {
            page.close();
        }
        if !login_labels.is_empty() {
            if let Ok(app) = self.require_app_handle() {
                for label in login_labels {
                    unregister_webview_page(&label);
                    if let Some(win) = app.get_webview_window(&label) {
                        let _ = win.close();
                    }
                }
            }
        }
    }

    async fn evict_idle_surfaces(
        &self,
        protect_surface_id: Option<&str>,
        allow_visible: bool,
    ) -> usize {
        let limits = self.current_limits();
        let idle_candidates: Vec<(String, Duration)> = {
            let mut st = self.state.lock().await;
            st.surfaces.retain(|sid, entry| {
                if entry.page.is_closed() {
                    unregister_webview_page(sid);
                    false
                } else {
                    true
                }
            });
            let state_ref = &mut *st;
            let surfaces_ref = &state_ref.surfaces;
            state_ref
                .retained_by_conv
                .retain(|_, sid| surfaces_ref.contains_key(sid));
            st.surfaces
                .values()
                .filter(|e| !e.in_use)
                .map(|e| (e.surface_id.clone(), e.last_used_at.elapsed()))
                .collect()
        };

        if idle_candidates.is_empty() {
            return 0;
        }

        // Đánh dấu cửa sổ đang hiển thị bên ngoài AsyncMutex để tránh deadlock.
        let mut hidden_idle: Vec<(String, Duration)> = Vec::new();
        let mut visible_idle: Vec<(String, Duration)> = Vec::new();
        for (sid, age) in idle_candidates {
            if protect_surface_id == Some(sid.as_str()) {
                continue;
            }
            if self.is_window_visible(&sid) {
                visible_idle.push((sid, age));
            } else {
                hidden_idle.push((sid, age));
            }
        }
        hidden_idle.sort_by_key(|a| std::cmp::Reverse(a.1));
        visible_idle.sort_by_key(|a| std::cmp::Reverse(a.1));

        let mut victims: Vec<String> = Vec::new();
        for (sid, age) in &hidden_idle {
            if *age >= limits.idle_ttl {
                victims.push(sid.clone());
            }
        }

        let protected_count = usize::from(protect_surface_id.is_some_and(|pid| {
            !hidden_idle.iter().any(|(s, _)| s == pid)
                && !visible_idle.iter().any(|(s, _)| s == pid)
        }));
        let remaining_idle =
            hidden_idle.len() + visible_idle.len() + protected_count - victims.len();
        if remaining_idle > limits.max_idle_tabs {
            let mut need_drop = remaining_idle - limits.max_idle_tabs;
            for (sid, _) in &hidden_idle {
                if need_drop == 0 {
                    break;
                }
                if !victims.contains(sid) {
                    victims.push(sid.clone());
                    need_drop -= 1;
                }
            }
            if allow_visible && need_drop > 0 {
                for (sid, _) in &visible_idle {
                    if need_drop == 0 {
                        break;
                    }
                    if !victims.contains(sid) {
                        victims.push(sid.clone());
                        need_drop -= 1;
                    }
                }
            }
        }

        if victims.is_empty() {
            return 0;
        }

        let pages_to_close: Vec<(String, Arc<TauriWebviewPage>)> = {
            let mut st = self.state.lock().await;
            let mut out = Vec::new();
            for sid in victims {
                let still_idle = st.surfaces.get(&sid).is_some_and(|e| !e.in_use);
                if !still_idle {
                    continue;
                }
                if let Some(page) = Self::remove_surface_locked(&mut st, &sid) {
                    out.push((sid, page));
                }
            }
            out
        };

        let closed_count = pages_to_close.len();
        for (sid, page) in pages_to_close {
            eprintln!(
                "[codex-hub-desktop] Thu hồi tab Native WebView idle '{sid}' để giải phóng RAM"
            );
            page.close();
        }
        closed_count
    }

    async fn evict_one_for_capacity(&self) {
        let limits = self.current_limits();
        let (total_count, idle_candidates): (usize, Vec<(String, Duration)>) = {
            let st = self.state.lock().await;
            (
                st.surfaces.len(),
                st.surfaces
                    .values()
                    .filter(|e| !e.in_use)
                    .map(|e| (e.surface_id.clone(), e.last_used_at.elapsed()))
                    .collect(),
            )
        };
        if total_count < limits.max_total_tabs || idle_candidates.is_empty() {
            return;
        }
        let mut need_drop = total_count + 1 - limits.max_total_tabs;
        let mut hidden = Vec::new();
        let mut visible = Vec::new();
        for (sid, age) in idle_candidates {
            if self.is_window_visible(&sid) {
                visible.push((sid, age));
            } else {
                hidden.push((sid, age));
            }
        }
        hidden.sort_by_key(|a| std::cmp::Reverse(a.1));
        visible.sort_by_key(|a| std::cmp::Reverse(a.1));

        let mut victims = Vec::new();
        for (sid, _) in hidden.into_iter().chain(visible) {
            if need_drop == 0 {
                break;
            }
            victims.push(sid);
            need_drop -= 1;
        }
        let pages_to_close: Vec<Arc<TauriWebviewPage>> = {
            let mut st = self.state.lock().await;
            let mut out = Vec::new();
            for sid in victims {
                if st.surfaces.get(&sid).is_some_and(|e| !e.in_use) {
                    if let Some(page) = Self::remove_surface_locked(&mut st, &sid) {
                        out.push(page);
                    }
                }
            }
            out
        };
        for page in pages_to_close {
            page.close();
        }
    }

    fn set_cached_window_mode(&self, key: ProfileKey, mode: BrowserWindowMode) {
        if let Ok(mut guard) = self.window_modes.lock() {
            guard.insert(key, mode);
        }
    }

    fn get_cached_window_mode(&self, key: &ProfileKey) -> BrowserWindowMode {
        self.window_modes
            .lock()
            .ok()
            .and_then(|guard| guard.get(key).copied())
            .unwrap_or(BrowserWindowMode::HeadlessNew)
    }

    pub fn attach_app_handle(&self, handle: AppHandle) {
        if let Ok(mut guard) = self.app_handle.lock() {
            *guard = Some(handle);
        }
    }

    fn require_app_handle(&self) -> Result<AppHandle, HubError> {
        self.app_handle
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| HubError::Internal("TauriWebviewHost chưa được gắn AppHandle".into()))
    }

    async fn with_profile_cookie_window<T, F>(
        &self,
        provider: ProviderId,
        profile_id: &str,
        flush_after: bool,
        op: F,
    ) -> Result<T, HubError>
    where
        T: Send + 'static,
        F: FnOnce(&tauri::WebviewWindow) -> Result<T, HubError> + Send + 'static,
    {
        let app = self.require_app_handle()?;
        let key = ProfileKey::new(provider, profile_id);
        let existing_label: Option<String> = {
            let st = self.state.lock().await;
            st.surfaces
                .values()
                .find(|e| e.key == key && !e.page.is_closed())
                .map(|e| e.surface_id.clone())
                .or_else(|| st.login_windows.get(&key).cloned())
        };

        if let Some(label) = existing_label {
            if let Some(win) = app.get_webview_window(&label) {
                return tokio::task::spawn_blocking(move || op(&win))
                    .await
                    .map_err(|e| HubError::Internal(format!("Lỗi task cookie WebView: {e}")))?;
            }
        }

        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let temp_label = format!(
            "wv-cookie-{}-{}-{seq}",
            provider.as_slug(),
            sanitize_label_segment(profile_id)
        );
        let parsed = tauri::Url::parse(DEFAULT_WEBVIEW_URL)
            .map_err(|e| HubError::Internal(format!("URL tạm WebView không hợp lệ: {e}")))?;
        let store_id = webview_profile_uuid_bytes(provider, profile_id);
        let temp_win = WebviewWindowBuilder::new(&app, &temp_label, WebviewUrl::External(parsed))
            .title("Codex Hub Cookie Sync")
            .inner_size(320.0, 240.0)
            .visible(false)
            .focused(false)
            .skip_taskbar(true)
            .profile_identifier(store_id)
            .build()
            .map_err(|e| {
                HubError::Upstream(format!("Không tạo được WebView tạm để đồng bộ cookie: {e}"))
            })?;

        let warmup = if cfg!(target_os = "windows") {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(120)
        };
        tokio::time::sleep(warmup).await;
        let op_win = temp_win.clone();
        let res = tokio::task::spawn_blocking(move || op(&op_win))
            .await
            .map_err(|e| HubError::Internal(format!("Lỗi task cookie WebView: {e}")))?;
        if flush_after {
            let flush_wait = if cfg!(target_os = "windows") {
                Duration::from_millis(800)
            } else {
                Duration::from_millis(450)
            };
            tokio::time::sleep(flush_wait).await;
        }
        let _ = temp_win.destroy();
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn create_window(
        &self,
        app: &AppHandle,
        label: &str,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
        visible: bool,
        focused: bool,
        hide_on_close: bool,
    ) -> Result<Arc<TauriWebviewPage>, HubError> {
        let parsed = tauri::Url::parse(url)
            .map_err(|e| HubError::InvalidRequest(format!("URL không hợp lệ '{url}': {e}")))?;
        let store_id = webview_profile_uuid_bytes(provider, profile_id);
        let closed = Arc::new(AtomicBool::new(false));
        let loaded = Arc::new(AtomicBool::new(false));
        let download_state = Arc::new(Mutex::new(WebviewDownloadState::default()));
        let title = if !hide_on_close {
            format!(
                "Đăng nhập {} ({}) — Đóng cửa sổ khi hoàn tất",
                provider.as_slug(),
                profile_id.trim()
            )
        } else {
            format!("Codex Hub — {}/{}", provider.as_slug(), profile_id.trim())
        };

        let loaded_cb = Arc::clone(&loaded);
        let closed_cb = Arc::clone(&closed);
        let label_owned = label.to_string();
        let app_cb = app.clone();
        let window_modes_cb = Arc::clone(&self.window_modes);
        let state_cb = Arc::clone(&self.state);
        let profiles_cb = self.profiles.clone();
        let limits_store_cb = self.limits_store.clone();
        let key_cb = ProfileKey::new(provider, profile_id);
        let profile_id_cb = profile_id.to_string();

        let ((win_w, win_h), (min_w, min_h)) = resolve_window_dimensions(hide_on_close);
        let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(parsed))
            .title(title)
            .inner_size(win_w, win_h)
            .min_inner_size(min_w, min_h)
            .visible(visible)
            .focused(focused)
            .skip_taskbar(!visible)
            .profile_identifier(store_id)
            .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
            .on_page_load(move |_w, payload| {
                if payload.event() == PageLoadEvent::Finished {
                    loaded_cb.store(true, Ordering::Release);
                }
            });
        if hide_on_close {
            let init_script = format!(
                "{WEBVIEW_BG_KEEPALIVE_INIT_SCRIPT}\n{}",
                hub_cdp::build_clipboard_salvage_script(true)
            );
            let dl_state_cb = Arc::clone(&download_state);
            let label_dl = label_owned.clone();
            builder = builder
                .initialization_script(&init_script)
                .on_download(move |_wv, event| match event {
                    DownloadEvent::Requested { url, destination } => {
                        let Ok(mut st) = dl_state_cb.lock() else {
                            return false;
                        };
                        let Some(dir) = st.allowed_dir.clone() else {
                            eprintln!(
                                "[webview_host][download] label={} blocked url_host={}",
                                label_dl,
                                url.host_str().unwrap_or("")
                            );
                            return false;
                        };
                        let target = resolve_safe_download_destination(&dir, destination, &url);
                        *destination = target.clone();
                        st.pending_path = Some(target.clone());
                        st.completed_path = None;
                        st.failed = false;
                        eprintln!(
                            "[webview_host][download] label={} requested host={} dest={}",
                            label_dl,
                            url.host_str().unwrap_or(""),
                            target
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("unknown")
                        );
                        true
                    }
                    DownloadEvent::Finished { path, success, .. } => {
                        let mut file_bytes = 0u64;
                        if let Ok(mut st) = dl_state_cb.lock() {
                            if success {
                                // Trên macOS WKWebView, `path` luôn là `None` nên fallback về `pending_path` đã gán ở `Requested`.
                                let resolved = path
                                    .filter(|p| !p.as_os_str().is_empty())
                                    .or_else(|| st.pending_path.clone());
                                if let Some(ref p) = resolved {
                                    file_bytes = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                                }
                                st.completed_path = resolved;
                                st.failed = false;
                            } else {
                                st.failed = true;
                            }
                        }
                        eprintln!(
                            "[webview_host][download] label={} finished success={} bytes={}",
                            label_dl, success, file_bytes
                        );
                        true
                    }
                    _ => true,
                });
        }
        let win = builder
            .build()
            .map_err(|e| HubError::Upstream(format!("Không tạo được Native WebView: {e}")))?;

        win.on_window_event(move |ev| match ev {
            WindowEvent::CloseRequested { api, .. } if hide_on_close => {
                api.prevent_close();
                if let Some(w) = app_cb.get_webview_window(&label_owned) {
                    let _ = w.set_skip_taskbar(true);
                    let _ = w.hide();
                }
                if let Ok(mut guard) = window_modes_cb.lock() {
                    guard.insert(key_cb.clone(), BrowserWindowMode::HeadlessNew);
                }
                let _ = profiles_cb.set_prefer_headed(provider, &profile_id_cb, false);
            }
            WindowEvent::Destroyed => {
                closed_cb.store(true, Ordering::Release);
                unregister_webview_page(&label_owned);
                if !hide_on_close {
                    let state_done = Arc::clone(&state_cb);
                    let profiles_done = profiles_cb.clone();
                    let limits_done = limits_store_cb.clone();
                    let key_done = key_cb.clone();
                    let label_done = label_owned.clone();
                    let profile_id_done = profile_id_cb.clone();
                    tauri::async_runtime::spawn(async move {
                        let removed = {
                            let mut st = state_done.lock().await;
                            if st.login_windows.get(&key_done).map(String::as_str)
                                == Some(label_done.as_str())
                            {
                                st.login_windows.remove(&key_done);
                                true
                            } else {
                                false
                            }
                        };
                        if removed {
                            Self::mark_login_completed(
                                &profiles_done,
                                &limits_done,
                                provider,
                                &profile_id_done,
                            );
                        }
                    });
                }
            }
            _ => {}
        });

        let page = Arc::new(TauriWebviewPage {
            app: app.clone(),
            label: label.to_string(),
            closed,
            loaded,
            eval_lock: AsyncMutex::new(()),
            download_state,
        });
        register_webview_page(label.to_string(), page.clone());
        Ok(page)
    }
}

#[async_trait]
impl BrowserSurfaceHost for TauriWebviewHost {
    async fn acquire_surface(
        &self,
        req: SurfaceAcquireRequest,
    ) -> Result<AcquiredSurfaceDescriptor, HubError> {
        let start = Instant::now();
        let app = self.require_app_handle()?;
        let key = ProfileKey::new(req.provider, &req.profile_id);
        let meta = self
            .profiles
            .get_profile(key.provider, &key.profile_id)?
            .ok_or_else(|| {
                HubError::InvalidRequest(format!(
                    "Không tìm thấy profile '{}' của {}",
                    key.profile_id, key.provider
                ))
            })?;
        if meta.disabled {
            return Err(HubError::InvalidRequest(format!(
                "Profile '{}' của {} đang tạm dừng (Paused). Hãy Resume trước khi chạy.",
                key.profile_id, key.provider
            )));
        }
        if self
            .is_login_in_progress(key.provider, &key.profile_id)
            .await
        {
            return Err(HubError::InvalidRequest(
                "Cửa sổ đăng nhập WebView đang mở — hãy hoàn tất đăng nhập rồi đóng cửa sổ trước."
                    .to_string(),
            ));
        }

        let effective_mode = if req.mode == BrowserWindowMode::Headed || meta.prefer_headed {
            BrowserWindowMode::Headed
        } else {
            BrowserWindowMode::HeadlessNew
        };

        // Đảm bảo có slot trống trước khi tạo cửa sổ mới (evict tab idle cũ nhất nếu chạm trần).
        self.evict_one_for_capacity().await;

        let mut st = self.state.lock().await;
        st.surfaces.retain(|sid, entry| {
            if entry.page.is_closed() {
                unregister_webview_page(sid);
                false
            } else {
                true
            }
        });
        let state_ref = &mut *st;
        let surfaces_ref = &state_ref.surfaces;
        state_ref
            .retained_by_conv
            .retain(|_, sid| surfaces_ref.contains_key(sid));

        // Ưu tiên 1: khớp chính xác `(profile, conversation_key)`.
        if let Some(conv_key) = &req.conversation_key {
            let ck = (key.clone(), conv_key.clone());
            if let Some(sid) = st.retained_by_conv.get(&ck).cloned() {
                if let Some(entry) = st.surfaces.get_mut(&sid) {
                    if !entry.page.is_closed() {
                        entry.in_use = true;
                        entry.last_used_at = Instant::now();
                        if effective_mode == BrowserWindowMode::Headed {
                            if let Some(w) = app.get_webview_window(&sid) {
                                let _ = w.unminimize();
                                let _ = w.show();
                            }
                            self.set_cached_window_mode(key.clone(), BrowserWindowMode::Headed);
                        }
                        let _ = self.profiles.touch_last_used(key.provider, &key.profile_id);
                        return Ok(AcquiredSurfaceDescriptor {
                            surface_id: sid.clone(),
                            provider: req.provider,
                            profile_id: key.profile_id,
                            cdp_ws_url: format!("{WEBVIEW_URL_PREFIX}{sid}"),
                            target_url: DEFAULT_WEBVIEW_URL.to_string(),
                            reused: true,
                            acquire_ms: start.elapsed().as_millis() as u64,
                        });
                    }
                }
            }
        }

        // Ưu tiên 2: tái sử dụng tab rảnh cùng `ProfileKey` (ưu tiên cửa sổ Show Browser chưa gắn hội thoại).
        let reusable_sid: Option<String> = {
            let mut unbound: Vec<(String, Instant)> = Vec::new();
            let mut bound: Vec<(String, Instant)> = Vec::new();
            for entry in st.surfaces.values() {
                if entry.key == key && !entry.in_use && !entry.page.is_closed() {
                    if entry.conversation_key.is_none() {
                        unbound.push((entry.surface_id.clone(), entry.last_used_at));
                    } else {
                        bound.push((entry.surface_id.clone(), entry.last_used_at));
                    }
                }
            }
            unbound.sort_by_key(|(_, ts)| *ts);
            bound.sort_by_key(|(_, ts)| *ts);
            unbound
                .into_iter()
                .next()
                .or_else(|| bound.into_iter().next())
                .map(|(sid, _)| sid)
        };
        if let Some(sid) = reusable_sid {
            let old_conv = st
                .surfaces
                .get(&sid)
                .and_then(|e| e.conversation_key.clone());
            if let Some(conv) = old_conv {
                let old_ck = (key.clone(), conv);
                if st.retained_by_conv.get(&old_ck).map(String::as_str) == Some(sid.as_str()) {
                    st.retained_by_conv.remove(&old_ck);
                }
            }
            if let Some(entry) = st.surfaces.get_mut(&sid) {
                entry.in_use = true;
                entry.last_used_at = Instant::now();
                entry.conversation_key = req.conversation_key.clone();
            }
            if let Some(conv_key) = &req.conversation_key {
                st.retained_by_conv
                    .insert((key.clone(), conv_key.clone()), sid.clone());
            }
            if effective_mode == BrowserWindowMode::Headed {
                if let Some(w) = app.get_webview_window(&sid) {
                    let _ = w.unminimize();
                    let _ = w.show();
                }
                self.set_cached_window_mode(key.clone(), BrowserWindowMode::Headed);
            }
            let _ = self.profiles.touch_last_used(key.provider, &key.profile_id);
            return Ok(AcquiredSurfaceDescriptor {
                surface_id: sid.clone(),
                provider: req.provider,
                profile_id: key.profile_id,
                cdp_ws_url: format!("{WEBVIEW_URL_PREFIX}{sid}"),
                target_url: DEFAULT_WEBVIEW_URL.to_string(),
                reused: true,
                acquire_ms: start.elapsed().as_millis() as u64,
            });
        }

        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let label = format!(
            "wv-{}-{}-{seq}",
            req.provider.as_slug(),
            sanitize_label_segment(&key.profile_id)
        );
        let initial_url = default_login_url(req.provider);
        let visible = effective_mode == BrowserWindowMode::Headed;
        let page = self.create_window(
            &app,
            &label,
            req.provider,
            &key.profile_id,
            initial_url,
            visible,
            false,
            true,
        )?;

        self.set_cached_window_mode(key.clone(), effective_mode);
        st.surfaces.insert(
            label.clone(),
            WebviewSurfaceEntry {
                surface_id: label.clone(),
                key: key.clone(),
                conversation_key: req.conversation_key.clone(),
                in_use: true,
                last_used_at: Instant::now(),
                page,
            },
        );
        if let Some(conv_key) = &req.conversation_key {
            st.retained_by_conv
                .insert((key.clone(), conv_key.clone()), label.clone());
        }
        let _ = self.profiles.touch_last_used(key.provider, &key.profile_id);

        Ok(AcquiredSurfaceDescriptor {
            surface_id: label.clone(),
            provider: req.provider,
            profile_id: key.profile_id,
            cdp_ws_url: format!("{WEBVIEW_URL_PREFIX}{label}"),
            target_url: initial_url.to_string(),
            reused: false,
            acquire_ms: start.elapsed().as_millis() as u64,
        })
    }

    async fn release_surface(&self, surface_id: &str, retain: bool) -> Result<(), HubError> {
        let to_close = {
            let mut st = self.state.lock().await;
            if retain {
                if let Some(entry) = st.surfaces.get_mut(surface_id) {
                    entry.in_use = false;
                    entry.last_used_at = Instant::now();
                }
                None
            } else {
                Self::remove_surface_locked(&mut st, surface_id)
            }
        };
        if let Some(page) = to_close {
            page.close();
        } else if retain {
            let _ = self.evict_idle_surfaces(Some(surface_id), false).await;
        }
        Ok(())
    }

    async fn set_window_mode(
        &self,
        provider: ProviderId,
        profile_id: &str,
        mode: BrowserWindowMode,
    ) -> Result<(), HubError> {
        let app = self.require_app_handle()?;
        let key = ProfileKey::new(provider, profile_id);
        let _ = self.profiles.set_prefer_headed(
            provider,
            profile_id,
            mode == BrowserWindowMode::Headed,
        )?;

        let mut st = self.state.lock().await;
        st.surfaces.retain(|sid, entry| {
            if entry.page.is_closed() {
                unregister_webview_page(sid);
                false
            } else {
                true
            }
        });
        self.set_cached_window_mode(key.clone(), mode);

        let matching_labels: Vec<String> = st
            .surfaces
            .values()
            .filter(|e| e.key == key)
            .map(|e| e.surface_id.clone())
            .collect();

        if !matching_labels.is_empty() {
            for label in matching_labels {
                if let Some(win) = app.get_webview_window(&label) {
                    match mode {
                        BrowserWindowMode::Headed => {
                            let _ = win.set_skip_taskbar(false);
                            let _ = win.unminimize();
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                        BrowserWindowMode::HeadlessNew => {
                            let _ = win.set_skip_taskbar(true);
                            let _ = win.hide();
                        }
                    }
                }
            }
            return Ok(());
        }

        if mode == BrowserWindowMode::Headed {
            let seq = self.seq.fetch_add(1, Ordering::Relaxed);
            let label = format!(
                "wv-{}-{}-{seq}",
                provider.as_slug(),
                sanitize_label_segment(&key.profile_id)
            );
            let url = default_login_url(provider);
            let page = self.create_window(
                &app,
                &label,
                provider,
                &key.profile_id,
                url,
                true,
                true,
                true,
            )?;
            st.surfaces.insert(
                label.clone(),
                WebviewSurfaceEntry {
                    surface_id: label,
                    key,
                    conversation_key: None,
                    in_use: false,
                    last_used_at: Instant::now(),
                    page,
                },
            );
        }
        Ok(())
    }

    async fn update_low_resource(&self, cfg: LowResourceConfig) {
        if let Ok(mut guard) = self.limits.write() {
            *guard = WebviewPoolLimits::from_low_resource(&cfg);
        }
        let _ = self.reap_idle_surfaces().await;
    }
}

#[async_trait]
impl ManagedBrowserController for TauriWebviewHost {
    async fn start_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
    ) -> Result<(), HubError> {
        let app = self.require_app_handle()?;
        let _ = self.complete_managed_login(provider, profile_id).await;
        self.profiles.ensure_profile(provider, profile_id, None)?;
        let key = ProfileKey::new(provider, profile_id);
        let label = format!(
            "wv-login-{}-{}",
            provider.as_slug(),
            sanitize_label_segment(&key.profile_id)
        );
        let _ = self.create_window(
            &app,
            &label,
            provider,
            &key.profile_id,
            url,
            true,
            true,
            false,
        )?;
        let mut st = self.state.lock().await;
        st.login_windows.insert(key, label);
        Ok(())
    }

    async fn complete_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<bool, HubError> {
        let key = ProfileKey::new(provider, profile_id);
        let label_opt = {
            let mut st = self.state.lock().await;
            st.login_windows.remove(&key)
        };
        let Some(label) = label_opt else {
            return Ok(false);
        };
        unregister_webview_page(&label);
        if let Ok(app) = self.require_app_handle() {
            if let Some(win) = app.get_webview_window(&label) {
                let _ = win.close();
            }
        }
        Self::mark_login_completed(&self.profiles, &self.limits_store, provider, profile_id);
        Ok(true)
    }

    async fn is_login_in_progress(&self, provider: ProviderId, profile_id: &str) -> bool {
        let key = ProfileKey::new(provider, profile_id);
        let Ok(app) = self.require_app_handle() else {
            return false;
        };
        let closed_label = {
            let mut st = self.state.lock().await;
            let Some(label) = st.login_windows.get(&key).cloned() else {
                return false;
            };
            if app.get_webview_window(&label).is_some() {
                return true;
            }
            st.login_windows.remove(&key);
            Some(label)
        };
        if let Some(label) = closed_label {
            unregister_webview_page(&label);
            Self::mark_login_completed(&self.profiles, &self.limits_store, provider, profile_id);
        }
        false
    }

    async fn stop_profile(&self, provider: ProviderId, profile_id: &str) {
        let key = ProfileKey::new(provider, profile_id);
        let (pages, login_label) = {
            let mut st = self.state.lock().await;
            let mut closing = Vec::new();
            let ids: Vec<String> = st
                .surfaces
                .values()
                .filter(|e| e.key == key)
                .map(|e| e.surface_id.clone())
                .collect();
            for id in ids {
                if let Some(entry) = st.surfaces.remove(&id) {
                    closing.push(entry.page);
                }
            }
            st.retained_by_conv.retain(|(k, _), _| k != &key);
            let login = st.login_windows.remove(&key);
            (closing, login)
        };
        for page in pages {
            page.close();
        }
        if let Some(label) = login_label {
            unregister_webview_page(&label);
            if let Ok(app) = self.require_app_handle() {
                if let Some(win) = app.get_webview_window(&label) {
                    let _ = win.close();
                }
            }
        }
    }

    async fn profile_runtime_stats(&self) -> HashMap<(ProviderId, String), ProfileRuntimeInfo> {
        let mut out: HashMap<(ProviderId, String), ProfileRuntimeInfo> = HashMap::new();
        let mut st = self.state.lock().await;
        st.surfaces.retain(|sid, entry| {
            if entry.page.is_closed() {
                unregister_webview_page(sid);
                false
            } else {
                true
            }
        });
        for entry in st.surfaces.values() {
            let mode = self.get_cached_window_mode(&entry.key);
            let info = out
                .entry((entry.key.provider, entry.key.profile_id.clone()))
                .or_insert(ProfileRuntimeInfo {
                    active_tabs: 0,
                    in_use_tabs: 0,
                    pid: None,
                    mode,
                });
            info.active_tabs += 1;
            if entry.in_use {
                info.in_use_tabs += 1;
            }
        }
        out
    }

    async fn all_managed_pids(&self) -> Vec<u32> {
        Vec::new()
    }

    async fn active_webview_tabs(&self) -> usize {
        let mut st = self.state.lock().await;
        st.surfaces.retain(|sid, entry| {
            if entry.page.is_closed() {
                unregister_webview_page(sid);
                false
            } else {
                true
            }
        });
        st.surfaces.len()
    }

    async fn export_profile_webview_cookies(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<Vec<PortableWebviewCookie>, HubError> {
        #[cfg(target_os = "macos")]
        {
            let cookie_path = resolve_macos_webkit_cookie_file(provider, profile_id);
            let disk_cookies = match cookie_path {
                Some(path) => tokio::task::spawn_blocking(move || {
                    if !path.is_file() {
                        return Ok(Vec::new());
                    }
                    let bytes = std::fs::read(&path).map_err(|e| {
                        HubError::Upstream(format!(
                            "Không đọc được tệp Cookies.binarycookies: {e}"
                        ))
                    })?;
                    parse_apple_binary_cookies(&bytes)
                })
                .await
                .map_err(|e| HubError::Internal(format!("Lỗi task đọc cookie đĩa: {e}")))?
                .unwrap_or_else(|err| {
                    eprintln!(
                        "[codex-hub-desktop] Không parse được Cookies.binarycookies cho {}/{}: {err}",
                        provider.as_slug(),
                        profile_id
                    );
                    Vec::new()
                }),
                None => Vec::new(),
            };

            let key = ProfileKey::new(provider, profile_id);
            let existing_label: Option<String> = {
                let st = self.state.lock().await;
                st.surfaces
                    .values()
                    .find(|e| e.key == key && !e.page.is_closed())
                    .map(|e| e.surface_id.clone())
                    .or_else(|| st.login_windows.get(&key).cloned())
            };

            if let Some(label) = existing_label {
                if let Ok(app) = self.require_app_handle() {
                    if let Some(win) = app.get_webview_window(&label) {
                        let live_cookies = tokio::task::spawn_blocking(move || {
                            win.cookies()
                                .map(|raw| {
                                    raw.iter().filter_map(tauri_cookie_to_portable).collect()
                                })
                                .unwrap_or_default()
                        })
                        .await
                        .unwrap_or_default();
                        return Ok(merge_disk_and_live_cookies(disk_cookies, live_cookies));
                    }
                }
            }

            if !disk_cookies.is_empty() {
                return Ok(disk_cookies);
            }

            self.with_profile_cookie_window(provider, profile_id, false, |win| {
                let raw = win.cookies().map_err(|e| {
                    HubError::Upstream(format!("Không đọc được cookie từ Native WebView: {e}"))
                })?;
                Ok(raw.iter().filter_map(tauri_cookie_to_portable).collect())
            })
            .await
        }

        #[cfg(target_os = "windows")]
        {
            self.with_profile_cookie_window(provider, profile_id, false, windows_export_cookies)
                .await
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            self.with_profile_cookie_window(provider, profile_id, false, |win| {
                let raw = win.cookies().map_err(|e| {
                    HubError::Upstream(format!("Không đọc được cookie từ Native WebView: {e}"))
                })?;
                Ok(raw.iter().filter_map(tauri_cookie_to_portable).collect())
            })
            .await
        }
    }

    async fn import_profile_webview_cookies(
        &self,
        provider: ProviderId,
        profile_id: &str,
        cookies: &[PortableWebviewCookie],
    ) -> Result<usize, HubError> {
        if cookies.is_empty() {
            return Ok(0);
        }

        #[cfg(target_os = "windows")]
        {
            let batch: Vec<PortableWebviewCookie> = cookies
                .iter()
                .filter_map(sanitize_portable_cookie)
                .collect();
            if batch.is_empty() {
                return Ok(0);
            }
            self.with_profile_cookie_window(provider, profile_id, true, move |win| {
                windows_import_cookies(win, batch)
            })
            .await
        }

        #[cfg(not(target_os = "windows"))]
        {
            let parsed: Vec<Cookie<'static>> = cookies
                .iter()
                .filter_map(portable_cookie_to_tauri)
                .collect();
            if parsed.is_empty() {
                return Ok(0);
            }
            self.with_profile_cookie_window(provider, profile_id, true, move |win| {
                let mut imported = 0usize;
                for cookie in parsed {
                    match win.set_cookie(cookie) {
                        Ok(()) => imported += 1,
                        Err(e) => eprintln!(
                            "[codex-hub-desktop] Bỏ qua 1 cookie WebView không hợp lệ khi import: {e}"
                        ),
                    }
                }
                // Barrier đồng bộ với main-thread queue trước khi đợi flush xuống đĩa.
                let _ = win.cookies();
                Ok(imported)
            })
            .await
        }
    }

    async fn purge_profile_data(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<(), HubError> {
        self.stop_profile(provider, profile_id).await;

        if self.require_app_handle().is_ok() {
            let clear_res = self
                .with_profile_cookie_window(provider, profile_id, true, |win| {
                    if let Err(err) = win.clear_all_browsing_data() {
                        eprintln!(
                            "[codex-hub-desktop] clear_all_browsing_data lỗi khi xóa profile: {err}"
                        );
                    }
                    #[cfg(target_os = "windows")]
                    if let Err(err) = windows_delete_all_cookies(win) {
                        eprintln!(
                            "[codex-hub-desktop] windows_delete_all_cookies lỗi khi xóa profile: {err}"
                        );
                    }
                    Ok(())
                })
                .await;
            if let Err(err) = clear_res {
                eprintln!(
                    "[codex-hub-desktop] Không mở được cửa sổ dọn dữ liệu WebView cho {}/{}: {err}",
                    provider.as_slug(),
                    profile_id
                );
            }
        }

        #[cfg(target_os = "macos")]
        if let Some(store_dir) = resolve_macos_webkit_store_dir(provider, profile_id) {
            let uuid = webview_profile_uuid_string(provider, profile_id);
            let safe_target = store_dir.file_name() == Some(std::ffi::OsStr::new(&uuid))
                && store_dir.parent().and_then(|p| p.file_name())
                    == Some(std::ffi::OsStr::new("WebsiteDataStore"));
            if safe_target && store_dir.exists() {
                tokio::task::spawn_blocking(move || {
                    std::fs::remove_dir_all(&store_dir).map_err(|e| {
                        HubError::Upstream(format!(
                            "Không xóa được thư mục WebsiteDataStore '{}': {e}",
                            store_dir.display()
                        ))
                    })
                })
                .await
                .map_err(|e| HubError::Internal(format!("Lỗi task xóa WebsiteDataStore: {e}")))??;
            }
        }

        Ok(())
    }

    async fn shutdown(&self) {
        let (pages, logins) = {
            let mut st = self.state.lock().await;
            let pages: Vec<Arc<TauriWebviewPage>> =
                st.surfaces.drain().map(|(_, e)| e.page).collect();
            st.retained_by_conv.clear();
            let logins: Vec<String> = st.login_windows.drain().map(|(_, l)| l).collect();
            (pages, logins)
        };
        for page in pages {
            page.close();
        }
        if let Ok(app) = self.require_app_handle() {
            for label in logins {
                unregister_webview_page(&label);
                if let Some(win) = app.get_webview_window(&label) {
                    let _ = win.close();
                }
            }
        }
    }
}

/// Bộ định tuyến kép giữa `TauriWebviewHost` và `ManagedChromeHost` theo `BrowserEngineMode`.
pub struct HybridDesktopHost {
    webview: Arc<TauriWebviewHost>,
    chrome: Arc<ManagedChromeHost>,
    engine_mode: RwLock<BrowserEngineMode>,
    surface_backend: Mutex<HashMap<String, bool>>,
}

impl HybridDesktopHost {
    pub fn new(
        webview: Arc<TauriWebviewHost>,
        chrome: Arc<ManagedChromeHost>,
        initial_mode: BrowserEngineMode,
    ) -> Self {
        Self {
            webview,
            chrome,
            engine_mode: RwLock::new(initial_mode),
            surface_backend: Mutex::new(HashMap::new()),
        }
    }

    fn uses_webview(&self, provider: ProviderId) -> bool {
        let mode = self
            .engine_mode
            .read()
            .map(|g| *g)
            .unwrap_or(BrowserEngineMode::Auto);
        mode.uses_native_webview(provider)
    }
}

#[async_trait]
impl BrowserSurfaceHost for HybridDesktopHost {
    async fn acquire_surface(
        &self,
        req: SurfaceAcquireRequest,
    ) -> Result<AcquiredSurfaceDescriptor, HubError> {
        let use_wv = self.uses_webview(req.provider);
        let desc = if use_wv {
            self.webview.acquire_surface(req).await?
        } else {
            self.chrome.acquire_surface(req).await?
        };
        if let Ok(mut map) = self.surface_backend.lock() {
            map.insert(desc.surface_id.clone(), use_wv);
        }
        Ok(desc)
    }

    async fn acquire_chrome_surface(
        &self,
        req: SurfaceAcquireRequest,
        initial_url: Option<&str>,
    ) -> Result<AcquiredSurfaceDescriptor, HubError> {
        let desc = self
            .chrome
            .acquire_surface_with_initial_url(req, initial_url)
            .await?;
        if let Ok(mut map) = self.surface_backend.lock() {
            map.insert(desc.surface_id.clone(), false);
        }
        Ok(desc)
    }

    async fn open_chrome_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
    ) -> Result<bool, HubError> {
        self.chrome
            .start_managed_login(provider, profile_id, url)
            .await?;
        Ok(true)
    }

    async fn release_surface(&self, surface_id: &str, retain: bool) -> Result<(), HubError> {
        let is_wv = self
            .surface_backend
            .lock()
            .ok()
            .and_then(|mut map| {
                if retain {
                    map.get(surface_id).copied()
                } else {
                    map.remove(surface_id)
                }
            })
            .unwrap_or_else(|| surface_id.starts_with("wv-"));
        if is_wv {
            self.webview.release_surface(surface_id, retain).await
        } else {
            self.chrome.release_surface(surface_id, retain).await
        }
    }

    async fn set_window_mode(
        &self,
        provider: ProviderId,
        profile_id: &str,
        mode: BrowserWindowMode,
    ) -> Result<(), HubError> {
        if self.uses_webview(provider) {
            self.webview
                .set_window_mode(provider, profile_id, mode)
                .await?;
            if mode == BrowserWindowMode::HeadlessNew
                && self.chrome.has_active_process(provider, profile_id).await
            {
                let _ = self
                    .chrome
                    .set_window_mode(provider, profile_id, mode)
                    .await;
            }
            Ok(())
        } else {
            self.chrome
                .set_window_mode(provider, profile_id, mode)
                .await
        }
    }

    async fn update_low_resource(&self, cfg: LowResourceConfig) {
        self.webview.update_low_resource(cfg.clone()).await;
        self.chrome.update_low_resource(cfg).await;
    }
}

#[async_trait]
impl ManagedBrowserController for HybridDesktopHost {
    async fn start_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
    ) -> Result<(), HubError> {
        if self.uses_webview(provider) {
            self.webview
                .start_managed_login(provider, profile_id, url)
                .await
        } else {
            self.chrome
                .start_managed_login(provider, profile_id, url)
                .await
        }
    }

    async fn complete_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<bool, HubError> {
        let wv = self
            .webview
            .complete_managed_login(provider, profile_id)
            .await
            .unwrap_or(false);
        let ch = self
            .chrome
            .complete_managed_login(provider, profile_id)
            .await
            .unwrap_or(false);
        Ok(wv || ch)
    }

    async fn is_login_in_progress(&self, provider: ProviderId, profile_id: &str) -> bool {
        self.webview
            .is_login_in_progress(provider, profile_id)
            .await
            || self.chrome.is_login_in_progress(provider, profile_id).await
    }

    async fn stop_profile(&self, provider: ProviderId, profile_id: &str) {
        self.webview.stop_profile(provider, profile_id).await;
        self.chrome.stop_profile(provider, profile_id).await;
    }

    async fn profile_runtime_stats(&self) -> HashMap<(ProviderId, String), ProfileRuntimeInfo> {
        let mut merged = self.chrome.profile_runtime_stats().await;
        let wv_stats = self.webview.profile_runtime_stats().await;
        for (k, v) in wv_stats {
            merged
                .entry(k)
                .and_modify(|existing| {
                    existing.active_tabs += v.active_tabs;
                    existing.in_use_tabs += v.in_use_tabs;
                    if existing.mode != BrowserWindowMode::Headed
                        && v.mode == BrowserWindowMode::Headed
                    {
                        existing.mode = BrowserWindowMode::Headed;
                    }
                    if existing.pid.is_none() {
                        existing.pid = v.pid;
                    }
                })
                .or_insert(v);
        }
        merged
    }

    async fn all_managed_pids(&self) -> Vec<u32> {
        self.chrome.all_managed_pids().await
    }

    async fn set_browser_engine(&self, mode: BrowserEngineMode) {
        if let Ok(mut guard) = self.engine_mode.write() {
            *guard = mode;
        }
        // Dọn tiến trình Chrome cũ của các provider chuyển sang WebView.
        self.chrome.cleanup_chrome_for_engine(mode).await;
        // Đóng các cửa sổ WebView thuộc provider không còn dùng WebView.
        let chrome_providers: Vec<ProviderId> = [
            ProviderId::Gemini,
            ProviderId::ChatGpt,
            ProviderId::Claude,
            ProviderId::AiStudio,
            ProviderId::DuckAi,
            ProviderId::M365Copilot,
        ]
        .into_iter()
        .filter(|p| !mode.uses_native_webview(*p))
        .collect();
        if chrome_providers.len() == 6 {
            self.webview.shutdown().await;
        } else if !chrome_providers.is_empty() {
            self.webview.stop_providers(&chrome_providers).await;
        }
    }

    async fn active_webview_tabs(&self) -> usize {
        self.webview.active_webview_tabs().await
    }

    async fn export_profile_webview_cookies(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<Vec<PortableWebviewCookie>, HubError> {
        if self.uses_webview(provider) {
            self.webview
                .export_profile_webview_cookies(provider, profile_id)
                .await
        } else {
            Ok(Vec::new())
        }
    }

    async fn import_profile_webview_cookies(
        &self,
        provider: ProviderId,
        profile_id: &str,
        cookies: &[PortableWebviewCookie],
    ) -> Result<usize, HubError> {
        if cookies.is_empty() {
            return Ok(0);
        }
        if self.webview.require_app_handle().is_err() {
            return Ok(0);
        }
        self.webview
            .import_profile_webview_cookies(provider, profile_id, cookies)
            .await
    }

    async fn purge_profile_data(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<(), HubError> {
        let wv_res = self.webview.purge_profile_data(provider, profile_id).await;
        self.chrome.stop_profile(provider, profile_id).await;
        wv_res
    }

    async fn shutdown(&self) {
        self.webview.shutdown().await;
        self.chrome.shutdown().await;
    }
}

fn build_webview_insert_text_js(text_json: &str) -> String {
    format!(
        r#"(() => {{
  const text = {text_json};
  const el = document.activeElement;
  if (!el) return false;
  if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {{
    const before = el.value || '';
    let inserted = false;
    try {{ inserted = document.execCommand('insertText', false, text); }} catch {{}}
    if (!inserted || (el.value || '') === before) {{
      const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
      const start = typeof el.selectionStart === 'number' ? el.selectionStart : before.length;
      const end = typeof el.selectionEnd === 'number' ? el.selectionEnd : before.length;
      const next = before.slice(0, start) + text + before.slice(end);
      if (setter) setter.call(el, next);
      else el.value = next;
      const caret = start + text.length;
      try {{ el.setSelectionRange(caret, caret); }} catch {{}}
      el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: text }}));
      el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    }}
    return true;
  }}
  // Chuẩn hóa bỏ xuống dòng/zero-width để `<p><br></p>` rỗng không bị tính sai beforeLen=1.
  const normVisible = (s) => String(s || '').replace(/[\r\n\u200B\uFEFF]/g, '');
  const readVis = () => normVisible(el.textContent || el.innerText || '');
  const beforeVis = readVis();
  const expectedVisGain = normVisible(text).length;
  const minGain = expectedVisGain > 0 ? Math.min(expectedVisGain, 16) : 0;
  const isQuill = Boolean(el.classList && el.classList.contains('ql-editor')) || Boolean(el.closest && el.closest('rich-textarea'));
  const isProseMirror = Boolean(el.classList && el.classList.contains('ProseMirror'))
    || (el.getAttribute && el.getAttribute('data-testid') === 'chat-input')
    || Boolean(el.closest && el.closest('.ProseMirror'));
  // Đặt Selection vào cuối `<p>` hoặc `el` và bắn `selectionchange` để React Lexical cập nhật `$getSelection()`.
  const __ensureCaret = () => {{
    try {{
      if (typeof el.focus === 'function') el.focus({{ preventScroll: true }});
      try {{ el.dispatchEvent(new FocusEvent('focus', {{ bubbles: false, composed: true }})); }} catch {{}}
      try {{ el.dispatchEvent(new FocusEvent('focusin', {{ bubbles: true, composed: true }})); }} catch {{}}
      const selObj = window.getSelection();
      if (selObj) {{
        const target = el.querySelector('p') || el;
        const range = document.createRange();
        range.selectNodeContents(target);
        range.collapse(false);
        selObj.removeAllRanges();
        selObj.addRange(range);
      }}
      document.dispatchEvent(new Event('selectionchange'));
    }} catch {{}}
  }};
  // Với React Lexical (non-Quill, non-ProseMirror), luôn ưu tiên `paste` trước `execCommand`
  // kể cả prompt 1 dòng ngắn/vừa (150-300 ký tự khi tạo ảnh) để Lexical cập nhật `EditorState` và bật nút Send.
  // ProseMirror (Claude/ChatGPT) dùng `execCommand` trước để tránh biến thành thẻ Pasted.
  const preferPasteFirst = !isQuill && !isProseMirror && expectedVisGain > 0;
  const tryExec = () => {{
    __ensureCaret();
    let execOk = false;
    try {{ execOk = Boolean(document.execCommand('insertText', false, text)); }} catch {{}}
    const afterVis = readVis();
    return {{
      ok: expectedVisGain === 0
        ? execOk
        : (afterVis.length >= beforeVis.length + minGain || (execOk && afterVis !== beforeVis)),
      changed: afterVis !== beforeVis,
    }};
  }};
  const tryPaste = () => {{
    __ensureCaret();
    let pasteHandled = false;
    try {{
      const dt = new DataTransfer();
      dt.setData('text/plain', text);
      const pasteEvt = new ClipboardEvent('paste', {{ bubbles: true, cancelable: true, clipboardData: dt }});
      pasteHandled = !el.dispatchEvent(pasteEvt);
    }} catch {{}}
    const afterVis = readVis();
    return {{
      ok: expectedVisGain === 0
        ? pasteHandled
        : (afterVis.length >= beforeVis.length + minGain || (pasteHandled && afterVis !== beforeVis)),
      changed: afterVis !== beforeVis,
    }};
  }};
  const tryBeforeInput = () => {{
    __ensureCaret();
    try {{
      const dt = new DataTransfer();
      dt.setData('text/plain', text);
      el.dispatchEvent(new InputEvent('beforeinput', {{
        bubbles: true,
        cancelable: true,
        inputType: 'insertFromPaste',
        data: text,
        dataTransfer: dt,
      }}));
    }} catch {{
      try {{
        el.dispatchEvent(new InputEvent('beforeinput', {{
          bubbles: true,
          cancelable: true,
          inputType: 'insertText',
          data: text,
        }}));
      }} catch {{}}
    }}
    const afterVis = readVis();
    return {{
      ok: expectedVisGain > 0 && afterVis.length >= beforeVis.length + minGain,
      changed: afterVis !== beforeVis,
    }};
  }};
  if (preferPasteFirst) {{
    const pasteRes = tryPaste();
    if (pasteRes.ok) return true;
    if (!pasteRes.changed) {{
      const biRes = tryBeforeInput();
      if (biRes.ok) return true;
      if (!biRes.changed) {{
        const execRes = tryExec();
        if (execRes.ok || execRes.changed) return true;
      }} else {{
        return true;
      }}
    }} else {{
      return true;
    }}
  }} else {{
    const execRes = tryExec();
    if (execRes.ok) return true;
    const pasteRes = tryPaste();
    if (pasteRes.ok) return true;
  }}
  el.textContent = (el.textContent || '') + text;
  try {{
    const selObj = window.getSelection();
    if (selObj) {{
      const range = document.createRange();
      range.selectNodeContents(el);
      range.collapse(false);
      selObj.removeAllRanges();
      selObj.addRange(range);
    }}
  }} catch {{}}
  el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: text }}));
  return true;
}})()"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_webview_pool_limits_from_low_resource() {
        let normal = WebviewPoolLimits::from_low_resource(&LowResourceConfig::default());
        assert_eq!(normal.max_total_tabs, DEFAULT_MAX_TOTAL_WEBVIEW_TABS);
        assert_eq!(normal.max_idle_tabs, DEFAULT_MAX_IDLE_WEBVIEW_TABS);
        assert_eq!(normal.idle_ttl, DEFAULT_WEBVIEW_IDLE_TTL);

        let low = WebviewPoolLimits::from_low_resource(&LowResourceConfig {
            enabled: true,
            max_total_tabs: 2,
            max_idle_tabs: 5,
            min_free_ram_mb: 1024,
        });
        assert_eq!(low.max_total_tabs, 2);
        assert_eq!(low.max_idle_tabs, 2);
        assert_eq!(low.idle_ttl, LOW_RESOURCE_WEBVIEW_IDLE_TTL);
    }

    #[test]
    fn background_keepalive_script_patches_visibility_and_raf() {
        assert!(WEBVIEW_BG_KEEPALIVE_INIT_SCRIPT.contains("__codexHubBgKeepAliveInstalled"));
        assert!(WEBVIEW_BG_KEEPALIVE_INIT_SCRIPT.contains("visibilityState"));
        assert!(WEBVIEW_BG_KEEPALIVE_INIT_SCRIPT.contains("requestAnimationFrame"));
        assert!(WEBVIEW_BG_KEEPALIVE_INIT_SCRIPT.contains("cancelAnimationFrame"));
    }

    #[test]
    fn resolves_compact_worker_window_and_spacious_login_window() {
        let ((worker_w, worker_h), (worker_min_w, worker_min_h)) = resolve_window_dimensions(true);
        assert!((768.0..960.0).contains(&worker_w));
        assert_eq!((worker_w, worker_h), (860.0, 740.0));
        assert_eq!((worker_min_w, worker_min_h), (480.0, 520.0));

        let ((login_w, login_h), (login_min_w, login_min_h)) = resolve_window_dimensions(false);
        assert!(login_w >= 960.0);
        assert_eq!((login_w, login_h), (960.0, 760.0));
        assert_eq!((login_min_w, login_min_h), (640.0, 520.0));
    }

    #[test]
    fn converts_portable_cookies_safely_for_macos_and_windows() {
        let src = PortableWebviewCookie {
            name: "SID".to_string(),
            value: "synthetic-value".to_string(),
            domain: ".google.com".to_string(),
            path: "".to_string(),
            expires_unix: Some(1_900_000_000),
            secure: true,
            http_only: true,
            same_site: Some("lax".to_string()),
        };
        let tauri_cookie = portable_cookie_to_tauri(&src).expect("portable -> tauri");
        assert_eq!(tauri_cookie.name(), "SID");
        // Giữ nguyên dấu `.` đầu domain để NSHTTPCookieDomain / domain cookie hoạt động đúng.
        assert_eq!(tauri_cookie.domain(), Some(".google.com"));
        assert_eq!(tauri_cookie.path(), Some("/"));
        assert_eq!(tauri_cookie.secure(), Some(true));
        assert_eq!(tauri_cookie.http_only(), Some(true));
        assert_eq!(tauri_cookie.same_site(), Some(SameSite::Lax));
        assert_eq!(
            tauri_cookie.expires_datetime().map(|d| d.unix_timestamp()),
            Some(1_900_000_000)
        );

        let back = tauri_cookie_to_portable(&tauri_cookie).expect("tauri -> portable");
        assert_eq!(back.name, "SID");
        assert_eq!(back.domain, ".google.com");
        assert_eq!(back.path, "/");
        assert!(back.secure);
        assert!(back.http_only);
        assert_eq!(back.same_site.as_deref(), Some("lax"));
        assert_eq!(back.expires_unix, Some(1_900_000_000));

        // Host-only cookie không có dấu `.` phải giữ nguyên không dấu `.`.
        let host_only = PortableWebviewCookie {
            domain: "gemini.google.com".to_string(),
            ..src.clone()
        };
        assert_eq!(
            portable_cookie_to_tauri(&host_only)
                .expect("host-only")
                .domain(),
            Some("gemini.google.com")
        );

        // Không được gán SameSite=None khi secure=false.
        let insecure_none = PortableWebviewCookie {
            secure: false,
            same_site: Some("none".to_string()),
            ..src.clone()
        };
        assert_eq!(
            portable_cookie_to_tauri(&insecure_none)
                .expect("insecure none sanitized")
                .same_site(),
            None
        );

        let missing_domain = PortableWebviewCookie {
            domain: "".to_string(),
            ..src
        };
        assert!(portable_cookie_to_tauri(&missing_domain).is_none());
    }

    #[test]
    fn merges_disk_and_live_cookies_preserving_dot_domain_and_samesite() {
        let disk = vec![PortableWebviewCookie {
            name: "SID".to_string(),
            value: "old".to_string(),
            domain: ".google.com".to_string(),
            path: "/".to_string(),
            expires_unix: Some(1_900_000_000),
            secure: true,
            http_only: true,
            same_site: Some("lax".to_string()),
        }];
        let live = vec![
            PortableWebviewCookie {
                name: "SID".to_string(),
                value: "new".to_string(),
                domain: "google.com".to_string(), // cookie crate đã strip dấu '.'
                path: "/".to_string(),
                expires_unix: Some(1_900_010_000),
                secure: true,
                http_only: true,
                same_site: Some("none".to_string()), // bug wry macOS
            },
            PortableWebviewCookie {
                name: "FRESH".to_string(),
                value: "f1".to_string(),
                domain: "gemini.google.com".to_string(),
                path: "/".to_string(),
                expires_unix: None,
                secure: true,
                http_only: false,
                same_site: None,
            },
        ];
        let merged = merge_disk_and_live_cookies(disk, live);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "SID");
        assert_eq!(merged[0].value, "new");
        assert_eq!(merged[0].domain, ".google.com");
        assert_eq!(merged[0].same_site.as_deref(), Some("lax"));
        assert_eq!(merged[0].expires_unix, Some(1_900_010_000));
        assert_eq!(merged[1].name, "FRESH");
        assert_eq!(merged[1].domain, "gemini.google.com");
    }

    #[test]
    fn webview_insert_text_js_prefers_paste_for_long_lexical_and_keeps_fix_085_guards() {
        let js = build_webview_insert_text_js("\"hello\"");
        assert!(js.contains("const normVisible = (s) =>"));
        assert!(
            js.contains("const minGain = expectedVisGain > 0 ? Math.min(expectedVisGain, 16) : 0;")
        );
        assert!(js.contains(
            "const isQuill = Boolean(el.classList && el.classList.contains('ql-editor'))"
        ));
        assert!(js.contains("const isProseMirror ="));
        assert!(js.contains(
            "const preferPasteFirst = !isQuill && !isProseMirror && expectedVisGain > 0;"
        ));
        assert!(js.contains("selectionchange"));
        assert!(js.contains("beforeinput"));
        assert!(js.contains("range.collapse(false);"));
    }

    #[test]
    fn resolves_safe_webview_download_destination_without_traversal() {
        let dir = Path::new("/tmp/codex-hub-dl-unit");
        let url = tauri::Url::parse("https://lh3.googleusercontent.com/rd-gg/sample_image.png?x=1")
            .expect("url");

        let from_suggested = resolve_safe_download_destination(
            dir,
            Path::new("../../etc/Gemini_Generated.png"),
            &url,
        );
        assert_eq!(from_suggested, dir.join("Gemini_Generated.png"));

        let from_url = resolve_safe_download_destination(dir, Path::new(""), &url);
        assert_eq!(from_url, dir.join("sample_image.png"));

        let traversal = resolve_safe_download_destination(
            dir,
            Path::new(".."),
            &tauri::Url::parse("https://lh3.googleusercontent.com/").expect("root url"),
        );
        assert_eq!(traversal, dir.join("gemini-download.bin"));
    }

    #[test]
    fn builds_cookie_header_matching_rfc6265_domain_path_and_secure() {
        let cookies = vec![
            PortableWebviewCookie {
                name: "SID".to_string(),
                value: "s1".to_string(),
                domain: ".google.com".to_string(),
                path: "/".to_string(),
                expires_unix: None,
                secure: true,
                http_only: true,
                same_site: None,
            },
            PortableWebviewCookie {
                name: "IMG".to_string(),
                value: "i1".to_string(),
                domain: ".googleusercontent.com".to_string(),
                path: "/gg-dl".to_string(),
                expires_unix: None,
                secure: true,
                http_only: true,
                same_site: None,
            },
            PortableWebviewCookie {
                name: "INSEC".to_string(),
                value: "x1".to_string(),
                domain: "googleusercontent.com".to_string(),
                path: "/".to_string(),
                expires_unix: None,
                secure: false,
                http_only: false,
                same_site: None,
            },
            PortableWebviewCookie {
                name: "OTHER".to_string(),
                value: "o1".to_string(),
                domain: "evil.example".to_string(),
                path: "/".to_string(),
                expires_unix: None,
                secure: true,
                http_only: false,
                same_site: None,
            },
        ];

        assert_eq!(
            build_cookie_header_for_url("https://lh3.googleusercontent.com/gg-dl/abc", &cookies),
            Some("IMG=i1; INSEC=x1".to_string())
        );
        // Khác path prefix -> không gửi IMG.
        assert_eq!(
            build_cookie_header_for_url("https://lh3.googleusercontent.com/gg-dlx/abc", &cookies),
            Some("INSEC=x1".to_string())
        );
        // HTTP thường -> không gửi cookie secure.
        assert_eq!(
            build_cookie_header_for_url("http://lh3.googleusercontent.com/gg-dl/abc", &cookies),
            Some("INSEC=x1".to_string())
        );
        // Subdomain google.com khớp .google.com.
        assert_eq!(
            build_cookie_header_for_url("https://gemini.google.com/app", &cookies),
            Some("SID=s1".to_string())
        );
        assert_eq!(
            build_cookie_header_for_url("https://notgoogle.com/app", &cookies),
            None
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn resolves_macos_webkit_store_dir_under_website_data_store() {
        let uuid = webview_profile_uuid_string(ProviderId::Gemini, "MyProfile");
        let uuid_lower = webview_profile_uuid_string(ProviderId::Gemini, "myprofile");
        assert_eq!(uuid, uuid_lower);

        let dir =
            resolve_macos_webkit_store_dir(ProviderId::Gemini, "MyProfile").expect("store dir");
        assert_eq!(dir.file_name(), Some(std::ffi::OsStr::new(&uuid)));
        assert_eq!(
            dir.parent().and_then(|p| p.file_name()),
            Some(std::ffi::OsStr::new("WebsiteDataStore"))
        );
        let cookie_file =
            resolve_macos_webkit_cookie_file(ProviderId::Gemini, "MyProfile").expect("cookie file");
        assert_eq!(
            cookie_file,
            dir.join("Cookies").join("Cookies.binarycookies")
        );
    }
}
