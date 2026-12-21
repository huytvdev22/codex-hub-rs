//! `TauriWebviewHost` và `HybridDesktopHost`: chạy Native WebView (`WKWebView` / `WebView2`)
//! song song với `ManagedChromeHost` (CDP) theo cấu hình `BrowserEngineMode`.

use async_trait::async_trait;
use hub_browser_host::{
    default_login_url, ManagedBrowserController, ManagedChromeHost, ProfileAuthStatus,
    ProfileRuntimeInfo, ProfileStore,
};
use hub_cdp::{
    build_promise_poll_script, parse_webview_eval_callback, register_webview_page,
    unregister_webview_page, wrap_eval_script_for_envelope, NativeWebviewPage, WebviewEvalOutcome,
    WEBVIEW_URL_PREFIX,
};
use hub_core::{
    AcquiredSurfaceDescriptor, BrowserEngineMode, BrowserSurfaceHost, BrowserWindowMode, HubError,
    ProviderId, SurfaceAcquireRequest,
};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tokio::sync::{oneshot, Mutex as AsyncMutex};

const DEFAULT_WEBVIEW_URL: &str = "about:blank";
const INITIAL_LOAD_WAIT: Duration = Duration::from_secs(5);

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

/// Triển khai `NativeWebviewPage` gắn với 1 cửa sổ `tauri::WebviewWindow`.
pub struct TauriWebviewPage {
    app: AppHandle,
    label: String,
    closed: Arc<AtomicBool>,
    loaded: Arc<AtomicBool>,
    eval_lock: AsyncMutex<()>,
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

        self.loaded.store(false, Ordering::Release);
        win.navigate(parsed)
            .map_err(|e| HubError::Upstream(format!("Điều hướng WebView tới '{url}' lỗi: {e}")))?;

        let start = Instant::now();
        let expecting_non_blank = !url.trim().eq_ignore_ascii_case("about:blank");
        let ready_expr = if expecting_non_blank {
            "(location.href !== 'about:blank' && document.readyState !== 'loading') ? document.readyState : null"
        } else {
            "document.readyState === 'loading' ? null : document.readyState"
        };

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
            let remaining = timeout.saturating_sub(elapsed);
            let step = remaining.min(Duration::from_millis(1_500));
            if let Ok(val) = self.eval_value(ready_expr, step).await {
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
  const el = document.elementFromPoint({x}, {y});
  if (!el) return false;
  if (typeof el.scrollIntoView === 'function') el.scrollIntoView({{ block: 'nearest', inline: 'nearest' }});
  const opts = {{ bubbles: true, cancelable: true, view: window, clientX: {x}, clientY: {y} }};
  try {{ el.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch {{}}
  el.dispatchEvent(new MouseEvent('mousedown', opts));
  if (typeof el.focus === 'function') el.focus();
  try {{ el.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch {{}}
  el.dispatchEvent(new MouseEvent('mouseup', opts));
  if (typeof el.click === 'function') el.click();
  else el.dispatchEvent(new MouseEvent('click', opts));
  return true;
}})()"#
        );
        let _ = self.eval_value(&js, timeout).await?;
        Ok(())
    }

    async fn insert_text(&self, text: &str, timeout: Duration) -> Result<(), HubError> {
        let text_json = serde_json::to_string(text)
            .map_err(|e| HubError::Internal(format!("Serialize text lỗi: {e}")))?;
        let js = format!(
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
      const next = before + text;
      if (setter) setter.call(el, next);
      else el.value = next;
      el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: text }}));
      el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    }}
    return true;
  }}
  const beforeLen = (el.innerText || el.textContent || '').length;
  const expectedGain = Math.min(text.length, 16);
  try {{ document.execCommand('insertText', false, text); }} catch {{}}
  let afterLen = (el.innerText || el.textContent || '').length;
  if (afterLen < beforeLen + expectedGain) {{
    try {{
      const dt = new DataTransfer();
      dt.setData('text/plain', text);
      el.dispatchEvent(new ClipboardEvent('paste', {{ bubbles: true, cancelable: true, clipboardData: dt }}));
    }} catch {{}}
    afterLen = (el.innerText || el.textContent || '').length;
  }}
  if (afterLen < beforeLen + expectedGain) {{
    el.textContent = (el.textContent || '') + text;
    el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: text }}));
  }}
  return true;
}})()"#
        );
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
  const init = {{ key, code, bubbles: true, cancelable: true }};
  el.dispatchEvent(new KeyboardEvent('keydown', init));
  if (key === 'Enter' && el.tagName === 'TEXTAREA') {{
    const form = el.closest('form');
    if (form && typeof form.requestSubmit === 'function') form.requestSubmit();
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
}

struct WebviewSurfaceEntry {
    surface_id: String,
    key: ProfileKey,
    conversation_key: Option<String>,
    in_use: bool,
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
    state: Arc<AsyncMutex<WebviewHostState>>,
    window_modes: Arc<Mutex<HashMap<ProfileKey, BrowserWindowMode>>>,
    seq: AtomicU64,
}

impl TauriWebviewHost {
    pub fn new(hub_home: &std::path::Path) -> Self {
        Self {
            app_handle: Mutex::new(None),
            profiles: ProfileStore::new(hub_home),
            state: Arc::new(AsyncMutex::new(WebviewHostState {
                surfaces: HashMap::new(),
                retained_by_conv: HashMap::new(),
                login_windows: HashMap::new(),
            })),
            window_modes: Arc::new(Mutex::new(HashMap::new())),
            seq: AtomicU64::new(1),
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
        let title = format!("Codex Hub — {}/{}", provider.as_slug(), profile_id.trim());

        let loaded_cb = Arc::clone(&loaded);
        let closed_cb = Arc::clone(&closed);
        let label_owned = label.to_string();
        let app_cb = app.clone();
        let window_modes_cb = Arc::clone(&self.window_modes);
        let profiles_cb = self.profiles.clone();
        let key_cb = ProfileKey::new(provider, profile_id);
        let profile_id_cb = profile_id.to_string();

        let win = WebviewWindowBuilder::new(app, label, WebviewUrl::External(parsed))
            .title(title)
            .inner_size(1200.0, 820.0)
            .min_inner_size(800.0, 560.0)
            .visible(visible)
            .focused(focused)
            .profile_identifier(store_id)
            .on_page_load(move |_w, payload| {
                if payload.event() == PageLoadEvent::Finished {
                    loaded_cb.store(true, Ordering::Release);
                }
            })
            .build()
            .map_err(|e| HubError::Upstream(format!("Không tạo được Native WebView: {e}")))?;

        win.on_window_event(move |ev| match ev {
            WindowEvent::CloseRequested { api, .. } if hide_on_close => {
                api.prevent_close();
                if let Some(w) = app_cb.get_webview_window(&label_owned) {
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
            }
            _ => {}
        });

        let page = Arc::new(TauriWebviewPage {
            app: app.clone(),
            label: label.to_string(),
            closed,
            loaded,
            eval_lock: AsyncMutex::new(()),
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

        if let Some(conv_key) = &req.conversation_key {
            let ck = (key.clone(), conv_key.clone());
            if let Some(sid) = st.retained_by_conv.get(&ck).cloned() {
                if let Some(entry) = st.surfaces.get_mut(&sid) {
                    if !entry.page.is_closed() {
                        entry.in_use = true;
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
                }
                None
            } else {
                let removed = st.surfaces.remove(surface_id);
                if let Some(entry) = &removed {
                    if let Some(conv) = &entry.conversation_key {
                        st.retained_by_conv
                            .remove(&(entry.key.clone(), conv.clone()));
                    }
                }
                removed.map(|e| e.page)
            }
        };
        if let Some(page) = to_close {
            page.close();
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
                            let _ = win.unminimize();
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                        BrowserWindowMode::HeadlessNew => {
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
                    page,
                },
            );
        }
        Ok(())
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
        let _ = self
            .profiles
            .set_auth_status(provider, profile_id, ProfileAuthStatus::SignedIn);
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
            let _ =
                self.profiles
                    .set_auth_status(provider, profile_id, ProfileAuthStatus::SignedIn);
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
                .await
        } else {
            self.chrome
                .set_window_mode(provider, profile_id, mode)
                .await
        }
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
            merged.insert(k, v);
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
    }

    async fn shutdown(&self) {
        self.webview.shutdown().await;
        self.chrome.shutdown().await;
    }
}
