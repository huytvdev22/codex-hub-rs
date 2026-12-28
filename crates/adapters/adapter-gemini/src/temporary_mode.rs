//! Điều phối lượt chạy chế độ Cuộc trò chuyện tạm thời (Temporary Chat Dual-UI EN/VI) của Gemini Web.
//! Tách biệt hoàn toàn khỏi `saved_mode.rs`: kích hoạt nút bật Temporary Chat trên DOM (hỗ trợ cả
//! giao diện cũ lẫn giao diện mới "Bạn chỉ ghé qua chút thôi à?" / "Just visiting?"), giữ mạch
//! multi-turn bằng `window.__codexHubEphemeralNonce` và tiền tố `ephemeral:gemini:<surface_id>:<nonce>`.

use crate::selectors::{GEMINI_ASSISTANT_RESPONSE, GEMINI_TEMP_CHAT_OFF, GEMINI_TEMP_CHAT_ON};
use crate::turn_steps::{
    attach_and_prepare_prompt_step, build_turn_output, compose_and_submit_step,
    install_salvage_and_verify_ready, observe_response_step, select_capability_step,
    GeminiTurnContext,
};
use crate::url::{is_gemini_auth_url, parse_gemini_conversation_id};
use crate::{wait_for_composer, wait_for_composer_idle, GeminiAdapter};
use hub_cdp::{CdpPageSession, HumanInteractionDriver};
use hub_core::{
    format_ephemeral_conversation_id, generate_ephemeral_dom_nonce,
    parse_ephemeral_conversation_id, AcquiredSurfaceDescriptor, HubError, ProviderId,
    TurnExecutionPhase, TurnPhaseSink, WebTextTurnInput, WebTextTurnOutput,
};
use serde::Deserialize;
use std::time::{Duration, Instant};

const EPHEMERAL_NONCE_JS_VAR: &str = "window.__codexHubEphemeralNonce";
const TEMP_ON_TARGET_ATTR: &str = "data-codex-temp-on-target";
const SIDENAV_TOGGLE_TARGET_ATTR: &str = "data-codex-sidenav-toggle";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GeminiTempDomProbe {
    #[serde(default)]
    pub(crate) href: String,
    #[serde(default)]
    pub(crate) nonce: String,
    #[serde(default)]
    pub(crate) resp_count: usize,
    #[serde(default)]
    pub(crate) user_count: usize,
}

impl GeminiTempDomProbe {
    pub(crate) fn has_messages(&self) -> bool {
        self.resp_count > 0 || self.user_count > 0
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.has_messages() || !self.nonce.is_empty()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GeminiTempToggleProbe {
    #[serde(default)]
    pub(crate) temp_active: bool,
    #[serde(default)]
    pub(crate) found_turn_on: bool,
    #[serde(default)]
    pub(crate) banner_text: String,
    #[serde(default)]
    pub(crate) resp_count: usize,
}

pub(crate) fn is_gemini_temp_banner_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("just visiting?")
        || lower.contains("temporary chats won't appear")
        || lower.contains("bạn chỉ ghé qua chút thôi à")
        || lower.contains("các cuộc trò chuyện tạm thời sẽ không xuất hiện")
}

pub(crate) fn can_reuse_gemini_ephemeral_dom(
    expected_cid: &str,
    current_surface_id: &str,
    dom_nonce: &str,
    resp_count: usize,
    force_reload: bool,
) -> bool {
    if force_reload {
        return false;
    }
    let Some((sid, expected_nonce)) =
        parse_ephemeral_conversation_id(expected_cid, ProviderId::Gemini)
    else {
        return false;
    };
    sid == current_surface_id && expected_nonce == dom_nonce && resp_count > 0
}

pub(crate) async fn probe_temp_dom(ctx: &GeminiTurnContext<'_>) -> GeminiTempDomProbe {
    let resp_sel_json =
        serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => ({{
            href: location.href || '',
            nonce: typeof {EPHEMERAL_NONCE_JS_VAR} === 'string' ? {EPHEMERAL_NONCE_JS_VAR} : '',
            respCount: document.querySelectorAll({resp_sel_json}).length,
            userCount: document.querySelectorAll('user-query, .user-query-container, [data-test-id="user-query"]').length
        }}))()"#
    );
    ctx.session
        .eval_json(&js, Duration::from_secs(3))
        .await
        .unwrap_or_default()
}

pub(crate) async fn probe_and_mark_temp_toggle(
    ctx: &GeminiTurnContext<'_>,
    mark_target: bool,
) -> GeminiTempToggleProbe {
    let off_json =
        serde_json::to_string(GEMINI_TEMP_CHAT_OFF).unwrap_or_else(|_| "\"\"".to_string());
    let on_json = serde_json::to_string(GEMINI_TEMP_CHAT_ON).unwrap_or_else(|_| "\"\"".to_string());
    let resp_json =
        serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_else(|_| "\"\"".to_string());
    let attr_json =
        serde_json::to_string(TEMP_ON_TARGET_ATTR).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                if (r.width <= 0 || r.height <= 0) return false;
                const st = window.getComputedStyle(el);
                return st.visibility !== 'hidden' && st.display !== 'none';
            }};
            const attrName = {attr_json};
            for (const old of document.querySelectorAll('[' + attrName + ']')) {{
                old.removeAttribute(attrName);
            }}
            const labelOf = (el) => {{
                const parts = [
                    el.getAttribute('aria-label') || '',
                    el.getAttribute('mattooltip') || '',
                    el.getAttribute('data-tooltip') || '',
                    el.getAttribute('title') || ''
                ];
                const descId = el.getAttribute('aria-describedby');
                if (descId) {{
                    for (const id of descId.split(/\s+/)) {{
                        const d = id ? document.getElementById(id) : null;
                        if (d) parts.push(d.textContent || '');
                    }}
                }}
                return parts.join(' ').trim().toLowerCase();
            }};
            const offKeywords = [
                'turn off temporary chat',
                'close temporary chat',
                'exit temporary chat',
                'leave temporary chat',
                'tắt cuộc trò chuyện tạm thời',
                'đóng cuộc trò chuyện tạm thời',
                'thoát cuộc trò chuyện tạm thời'
            ];
            let tempActive = Array.from(document.querySelectorAll({off_json})).some(isVis)
                || Array.from(document.querySelectorAll('[data-test-id*="temp-chat"][aria-pressed="true"], button.temp-chat-on')).some(isVis);
            const allBtns = Array.from(document.querySelectorAll('button, [role="button"]')).filter(isVis);
            if (!tempActive) {{
                tempActive = allBtns.some((el) => {{
                    const lbl = labelOf(el);
                    return offKeywords.some((kw) => lbl.includes(kw));
                }});
            }}
            const respCount = document.querySelectorAll({resp_json}).length;
            let bannerText = '';
            if (!tempActive && respCount === 0) {{
                bannerText = Array.from(document.querySelectorAll('main, chat-window, h1, h2, [role="heading"]'))
                    .map((el) => (el.innerText || el.textContent || '').trim())
                    .filter(Boolean)
                    .join('\n')
                    .slice(0, 1200);
            }}
            if (tempActive) {{
                return {{ tempActive: true, foundTurnOn: false, bannerText, respCount }};
            }}

            let target = Array.from(document.querySelectorAll({on_json})).find(isVis) || null;
            if (!target) {{
                target = allBtns.find((el) => {{
                    if (el.getAttribute('aria-pressed') === 'true') return false;
                    const lbl = labelOf(el);
                    if (lbl.includes('turn on temporary chat') || lbl.includes('bật cuộc trò chuyện tạm thời')) {{
                        return true;
                    }}
                    if (lbl.includes('temporary chat') && !lbl.includes('off') && !lbl.includes('close') && !lbl.includes('exit')) {{
                        return true;
                    }}
                    if (lbl.includes('cuộc trò chuyện tạm thời') && !lbl.includes('tắt') && !lbl.includes('đóng') && !lbl.includes('thoát')) {{
                        return true;
                    }}
                    return false;
                }}) || null;
            }}
            if (!target) {{
                target = Array.from(document.querySelectorAll('[data-test-id="temp-chat-button"], [data-test-id="temp-chat-button-container"] button')).find(isVis) || null;
            }}
            if (target && {mark_target}) {{
                target.setAttribute(attrName, '1');
            }}
            return {{ tempActive: false, foundTurnOn: Boolean(target), bannerText, respCount }};
        }})()"#
    );
    let mut probe: GeminiTempToggleProbe = ctx
        .session
        .eval_json(&js, Duration::from_secs(3))
        .await
        .unwrap_or_default();
    if !probe.temp_active && probe.resp_count == 0 && is_gemini_temp_banner_text(&probe.banner_text)
    {
        probe.temp_active = true;
        probe.found_turn_on = false;
    }
    probe
}

async fn clear_temp_target_attr(ctx: &GeminiTurnContext<'_>) {
    let attr_json =
        serde_json::to_string(TEMP_ON_TARGET_ATTR).unwrap_or_else(|_| "\"\"".to_string());
    let _ = ctx
        .session
        .eval_value(
            &format!(
                "(() => {{ for (const el of document.querySelectorAll('[' + {attr_json} + ']')) el.removeAttribute({attr_json}); return true; }})()"
            ),
            Duration::from_secs(1),
        )
        .await;
}

async fn try_open_collapsed_sidenav(
    ctx: &GeminiTurnContext<'_>,
    driver: &HumanInteractionDriver,
) -> bool {
    let attr_json =
        serde_json::to_string(SIDENAV_TOGGLE_TARGET_ATTR).unwrap_or_else(|_| "\"\"".to_string());
    let mark_js = format!(
        r#"(() => {{
            const attrName = {attr_json};
            for (const old of document.querySelectorAll('[' + attrName + ']')) {{
                old.removeAttribute(attrName);
            }}
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                if (r.width <= 0 || r.height <= 0) return false;
                const st = window.getComputedStyle(el);
                return st.visibility !== 'hidden' && st.display !== 'none';
            }};
            const selectors = [
                'button[data-test-id="side-nav-menu-button"]',
                'button[aria-label="Main menu"]',
                'button[aria-label="Trình đơn chính"]',
                'button[aria-label*="Main menu" i]',
                'button[aria-label*="Trình đơn chính" i]'
            ];
            let btn = null;
            for (const sel of selectors) {{
                btn = Array.from(document.querySelectorAll(sel)).find(isVis) || null;
                if (btn) break;
            }}
            if (!btn) return false;
            if (btn.getAttribute('aria-expanded') === 'true') return false;
            btn.setAttribute(attrName, '1');
            return true;
        }})()"#
    );
    let can_open = ctx
        .session
        .eval_value(&mark_js, Duration::from_secs(2))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !can_open {
        return false;
    }

    let sel = format!("[{SIDENAV_TOGGLE_TARGET_ATTR}=\"1\"]");
    let clicked = driver
        .click_selector(ctx.session, &sel, Duration::from_secs(2))
        .await
        .is_ok();
    if !clicked {
        let sel_json = serde_json::to_string(&sel).unwrap_or_else(|_| "\"\"".to_string());
        let _ = ctx
            .session
            .eval_value(
                &format!(
                    "(() => {{ const el = document.querySelector({sel_json}); if (el) {{ el.click(); return true; }} return false; }})()"
                ),
                Duration::from_secs(2),
            )
            .await;
    }
    let _ = ctx
        .session
        .eval_value(
            &format!(
                "(() => {{ for (const el of document.querySelectorAll('[' + {attr_json} + ']')) el.removeAttribute({attr_json}); return true; }})()"
            ),
            Duration::from_secs(1),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    true
}

async fn close_sidenav_overlay_if_open(ctx: &GeminiTurnContext<'_>) {
    let closed_backdrop = ctx
        .session
        .eval_value(
            r#"(() => {
                const backdrop = document.querySelector('.mat-drawer-backdrop.mat-drawer-shown');
                if (backdrop) {
                    backdrop.click();
                    return true;
                }
                return false;
            })()"#,
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !closed_backdrop {
        let _ = ctx
            .session
            .dispatch_key_event(
                "keyDown",
                "Escape",
                "Escape",
                Some(27),
                None,
                Duration::from_millis(500),
            )
            .await;
        let _ = ctx
            .session
            .dispatch_key_event(
                "keyUp",
                "Escape",
                "Escape",
                Some(27),
                None,
                Duration::from_millis(500),
            )
            .await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// Kích hoạt Temporary Chat trên Gemini theo Dual-UI (Angular/Quill cũ + React Base UI mới).
pub(crate) async fn ensure_gemini_temporary_chat_dual_ui(
    ctx: &GeminiTurnContext<'_>,
    driver: &HumanInteractionDriver,
) -> Result<bool, HubError> {
    let wait_deadline = Instant::now() + Duration::from_millis(1_200);
    let mut found = false;
    while Instant::now() < wait_deadline {
        let state = probe_and_mark_temp_toggle(ctx, true).await;
        if state.temp_active {
            clear_temp_target_attr(ctx).await;
            return Ok(true);
        }
        if state.found_turn_on {
            found = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let mut opened_sidenav = false;
    if !found {
        opened_sidenav = try_open_collapsed_sidenav(ctx, driver).await;
        let retry_deadline = Instant::now() + Duration::from_millis(1_800);
        while Instant::now() < retry_deadline {
            let state = probe_and_mark_temp_toggle(ctx, true).await;
            if state.temp_active {
                clear_temp_target_attr(ctx).await;
                if opened_sidenav {
                    close_sidenav_overlay_if_open(ctx).await;
                }
                return Ok(true);
            }
            if state.found_turn_on {
                found = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    if !found {
        clear_temp_target_attr(ctx).await;
        if opened_sidenav {
            close_sidenav_overlay_if_open(ctx).await;
        }
        tracing::warn!(
            profile_id = %ctx.surface.profile_id,
            opened_sidenav,
            "Không tìm thấy nút Temporary Chat trên Gemini sau khi kiểm tra cả sidenav (có thể tài khoản Workspace khóa tính năng); tiếp tục an toàn"
        );
        return Ok(false);
    }

    let target_selector = format!("[{TEMP_ON_TARGET_ATTR}=\"1\"]");
    let clicked_cdp = driver
        .click_selector(ctx.session, &target_selector, Duration::from_secs(2))
        .await
        .is_ok();

    let mut active_after_click = false;
    if clicked_cdp {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let check = probe_and_mark_temp_toggle(ctx, true).await;
        active_after_click = check.temp_active || !check.found_turn_on;
    }

    if !active_after_click {
        let sel_json =
            serde_json::to_string(&target_selector).unwrap_or_else(|_| "\"\"".to_string());
        let _ = ctx
            .session
            .eval_value(
                &format!(
                    "(() => {{ const el = document.querySelector({sel_json}); if (el) {{ el.click(); return true; }} return false; }})()"
                ),
                Duration::from_secs(2),
            )
            .await;
    }

    clear_temp_target_attr(ctx).await;

    let confirm_deadline = Instant::now() + Duration::from_millis(2_500);
    while Instant::now() < confirm_deadline {
        let check = probe_and_mark_temp_toggle(ctx, false).await;
        if check.temp_active || !check.found_turn_on {
            active_after_click = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(180)).await;
    }

    if opened_sidenav {
        close_sidenav_overlay_if_open(ctx).await;
    }

    if active_after_click {
        wait_for_composer(ctx.session, Duration::from_secs(10)).await?;
        wait_for_composer_idle(ctx.session, Duration::from_secs(10)).await?;
    }
    Ok(active_after_click)
}

pub(crate) async fn prepare_temporary_navigation(
    ctx: &GeminiTurnContext<'_>,
    input: &WebTextTurnInput,
    driver: &HumanInteractionDriver,
) -> Result<(String, bool), HubError> {
    ctx.notify_phase(TurnExecutionPhase::Navigating);
    let probe = probe_temp_dom(ctx).await;
    if is_gemini_auth_url(&probe.href) {
        return Err(HubError::AuthRequired {
            provider: ProviderId::Gemini,
            profile_id: ctx.surface.profile_id.clone(),
            message: format!(
                "Chưa đăng nhập Gemini. Hãy chạy `codex-hub profiles login gemini {}`.",
                ctx.surface.profile_id
            ),
        });
    }

    if let Some(expected_cid) = input
        .existing_conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let parsed = parse_ephemeral_conversation_id(expected_cid, ProviderId::Gemini);
        let sid_match = parsed.is_some_and(|(sid, _)| sid == ctx.surface.surface_id);
        let nonce_present = !probe.nonce.is_empty();
        let nonce_match = parsed.is_some_and(|(_, expected_nonce)| expected_nonce == probe.nonce);
        if !can_reuse_gemini_ephemeral_dom(
            expected_cid,
            &ctx.surface.surface_id,
            &probe.nonce,
            probe.resp_count,
            input.force_reload_conversation,
        ) {
            let diag = format!(
                "url={}, sid_match={sid_match}, nonce_present={nonce_present}, nonce_match={nonce_match}, resp_count={}, force_reload={}",
                probe.href, probe.resp_count, input.force_reload_conversation
            );
            tracing::info!(
                profile_id = %ctx.surface.profile_id,
                expected_cid,
                %diag,
                "Gemini ephemeral DOM không tái sử dụng được; trả ConversationNotFound"
            );
            return Err(HubError::ConversationNotFound {
                provider: ProviderId::Gemini,
                conversation_id: expected_cid.to_string(),
                message: format!(
                    "Phiên Temporary Chat trên Gemini không còn trên tab hiện tại ({diag}); tự mở phiên tạm mới kèm ngữ cảnh."
                ),
            });
        }
        install_salvage_and_verify_ready(ctx).await?;
        return Ok((expected_cid.to_string(), true));
    }

    let home_url = ctx.adapter.home_url();
    let need_nav = input.force_reload_conversation
        || !probe.href.starts_with(&ctx.adapter.base_origin())
        || parse_gemini_conversation_id(&probe.href).is_some()
        || probe.is_dirty();
    if need_nav {
        ctx.session
            .navigate(&home_url, Duration::from_secs(20))
            .await?;
    }

    install_salvage_and_verify_ready(ctx).await?;
    let _ = ensure_gemini_temporary_chat_dual_ui(ctx, driver).await?;

    let post_probe = probe_temp_dom(ctx).await;
    if post_probe.is_dirty() {
        tracing::warn!(
            profile_id = %ctx.surface.profile_id,
            resp_count = post_probe.resp_count,
            user_count = post_probe.user_count,
            nonce_present = !post_probe.nonce.is_empty(),
            "Phát hiện DOM Gemini Temporary Chat cũ còn sót sau navigate; thực hiện hard clean reset"
        );
        let _ = ctx
            .session
            .navigate("about:blank", Duration::from_secs(5))
            .await;
        ctx.session
            .navigate(&home_url, Duration::from_secs(20))
            .await?;
        install_salvage_and_verify_ready(ctx).await?;
        let _ = ensure_gemini_temporary_chat_dual_ui(ctx, driver).await?;
        let final_probe = probe_temp_dom(ctx).await;
        if final_probe.has_messages() {
            return Err(HubError::Upstream(
                "Không thể xóa sạch phiên Gemini Temporary Chat cũ để mở cuộc trò chuyện mới."
                    .to_string(),
            ));
        }
    }

    let new_nonce = generate_ephemeral_dom_nonce();
    let nonce_json = serde_json::to_string(&new_nonce).unwrap_or_else(|_| "\"\"".to_string());
    if let Err(err) = ctx
        .session
        .eval_value(
            &format!("(() => {{ {EPHEMERAL_NONCE_JS_VAR} = {nonce_json}; return true; }})()"),
            Duration::from_secs(2),
        )
        .await
    {
        tracing::warn!(
            error = %err,
            profile_id = %ctx.surface.profile_id,
            "Không gắn được __codexHubEphemeralNonce trên Gemini Temporary Chat"
        );
    }

    Ok((
        format_ephemeral_conversation_id(ProviderId::Gemini, &ctx.surface.surface_id, &new_nonce),
        false,
    ))
}

pub(crate) async fn run_temporary_turn_on_session(
    adapter: &GeminiAdapter,
    session: &CdpPageSession,
    turn_start: Instant,
    cdp_connect_ms: u64,
    surface: &AcquiredSurfaceDescriptor,
    input: WebTextTurnInput,
    phase_sink: Option<&dyn TurnPhaseSink>,
) -> Result<WebTextTurnOutput, HubError> {
    let ctx = GeminiTurnContext {
        adapter,
        surface,
        session,
        phase_sink,
        turn_start,
        cdp_connect_ms,
    };
    let driver = HumanInteractionDriver::new(adapter.config.interaction_profile);

    let (ephemeral_cid, retained_existing_dom) =
        prepare_temporary_navigation(&ctx, &input, &driver).await?;
    let model_select_ms =
        select_capability_step(&ctx, &driver, &input, retained_existing_dom).await?;
    let (prompt_to_send, non_image_docs_attached, attached_long_prompt_file) =
        attach_and_prepare_prompt_step(&ctx, &driver, &input).await?;
    let (baseline, tracker, time_to_submit_ms) = compose_and_submit_step(
        &ctx,
        &driver,
        &prompt_to_send,
        non_image_docs_attached,
        attached_long_prompt_file,
    )
    .await?;
    let observed = observe_response_step(&ctx, &baseline, &tracker).await?;

    Ok(build_turn_output(
        &ctx,
        observed,
        Some(ephemeral_cid),
        model_select_ms,
        time_to_submit_ms,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_gemini_temporary_banner_in_english_and_vietnamese() {
        assert!(is_gemini_temp_banner_text("Just visiting?"));
        assert!(is_gemini_temp_banner_text(
            "Temporary chats won't appear in your recent chats."
        ));
        assert!(is_gemini_temp_banner_text("Bạn chỉ ghé qua chút thôi à?"));
        assert!(is_gemini_temp_banner_text(
            "Các cuộc trò chuyện tạm thời sẽ không xuất hiện trong phần cuộc trò chuyện gần đây"
        ));
        assert!(!is_gemini_temp_banner_text("What's next, Huy26?"));
    }

    #[test]
    fn validates_gemini_ephemeral_dom_reuse_strictly() {
        let cid = format_ephemeral_conversation_id(ProviderId::Gemini, "g-tab", "gnonce");
        assert!(can_reuse_gemini_ephemeral_dom(
            &cid, "g-tab", "gnonce", 1, false
        ));
        assert!(!can_reuse_gemini_ephemeral_dom(
            &cid, "g-tab", "gnonce", 1, true
        ));
        assert!(!can_reuse_gemini_ephemeral_dom(
            &cid, "other", "gnonce", 1, false
        ));
        assert!(!can_reuse_gemini_ephemeral_dom(
            &cid, "g-tab", "wrong", 1, false
        ));
        assert!(!can_reuse_gemini_ephemeral_dom(
            &cid, "g-tab", "gnonce", 0, false
        ));
    }
}
