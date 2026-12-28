//! Điều phối lượt chạy chế độ Ẩn danh (`/new?incognito=true` + xác minh DOM nút `Use incognito`) của Claude Web.
//! Tách biệt hoàn toàn khỏi `saved_mode.rs`: dùng `window.__codexHubEphemeralNonce` và tiền tố
//! `ephemeral:claude:<surface_id>:<nonce>` để giữ mạch multi-turn & vòng lặp Tool trên cùng tab.

use crate::selectors::{CLAUDE_ASSISTANT_MESSAGE, CLAUDE_USER_MESSAGE};
use crate::turn_steps::{
    attach_documents_step, build_turn_output, compose_and_submit_step, install_salvage_step,
    poll_and_extract_step, read_current_url_and_verify_not_auth, read_dom_baselines,
    select_capability_step, verify_cloudflare_and_wait_composer, ClaudeTurnContext,
};
use crate::{parse_claude_conversation_id, ClaudeAdapter};
use hub_cdp::HumanInteractionDriver;
use hub_core::{
    format_ephemeral_conversation_id, generate_ephemeral_dom_nonce,
    parse_ephemeral_conversation_id, AcquiredSurfaceDescriptor, HubError, ProviderId,
    TurnExecutionPhase, TurnPhaseSink, WebTextTurnInput, WebTextTurnOutput,
};
use serde::Deserialize;
use std::time::{Duration, Instant};

const EPHEMERAL_NONCE_JS_VAR: &str = "window.__codexHubEphemeralNonce";
const INCOGNITO_TARGET_ATTR: &str = "data-codex-claude-incog-target";
const INCOGNITO_EXIT_ATTR: &str = "data-codex-claude-incog-exit";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClaudeTempDomProbe {
    #[serde(default)]
    pub(crate) nonce: String,
    #[serde(default)]
    pub(crate) assistant_count: usize,
    #[serde(default)]
    pub(crate) user_count: usize,
    #[serde(default)]
    pub(crate) turn_group_count: usize,
    #[serde(default)]
    pub(crate) incognito_active: bool,
}

impl ClaudeTempDomProbe {
    pub(crate) fn has_messages(&self) -> bool {
        self.assistant_count > 0 || self.user_count > 0 || self.turn_group_count > 0
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.has_messages() || !self.nonce.is_empty()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeIncognitoToggleProbe {
    #[serde(default)]
    incognito_active: bool,
    #[serde(default)]
    found_turn_on: bool,
    #[serde(default)]
    banner_text: String,
    #[serde(default)]
    href: String,
}

pub fn build_claude_incognito_url(base_url: &str) -> String {
    format!("{}/new?incognito=true", base_url.trim_end_matches('/'))
}

pub(crate) fn is_claude_incognito_dom_text(text: &str) -> bool {
    // Chuẩn hóa dấu nháy cong (U+2019) của UI Claude thành nháy thẳng để so khớp ổn định.
    let norm = text.replace('\u{2019}', "'").to_lowercase();
    norm.contains("you're incognito")
        || norm.contains("incognito chat")
        || norm.contains("no history or claude training")
        || norm.contains("incognito sessions stay out of your history")
        || norm.contains("exit incognito")
        || norm.contains("turn off incognito")
}

pub(crate) fn can_reuse_claude_ephemeral_dom(
    expected_cid: &str,
    current_surface_id: &str,
    dom_nonce: &str,
    assistant_count: usize,
    user_count: usize,
    force_reload: bool,
) -> bool {
    if force_reload {
        return false;
    }
    let Some((sid, expected_nonce)) =
        parse_ephemeral_conversation_id(expected_cid, ProviderId::Claude)
    else {
        return false;
    };
    sid == current_surface_id
        && expected_nonce == dom_nonce
        && (assistant_count > 0 || user_count > 0)
}

pub(crate) async fn probe_temp_dom(ctx: &ClaudeTurnContext<'_>) -> ClaudeTempDomProbe {
    let msg_sel_json =
        serde_json::to_string(CLAUDE_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_sel_json =
        serde_json::to_string(CLAUDE_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                if (r.width <= 0 || r.height <= 0) return false;
                const st = window.getComputedStyle(el);
                return st.visibility !== 'hidden' && st.display !== 'none';
            }};
            const hrefLower = (location.href || '').toLowerCase();
            const exitBtns = Array.from(document.querySelectorAll(
                'button[aria-label*="Exit incognito" i], button[aria-label*="Close incognito" i], button[aria-label*="Leave incognito" i], button[aria-label*="Turn off incognito" i]'
            ));
            const incogComposer = document.querySelector('[aria-label*="Incognito chat" i]');
            const bannerText = Array.from(document.querySelectorAll('h1, h2, h3, footer, [role="banner"], main p, main span'))
                .filter(isVis)
                .map((el) => (el.innerText || el.textContent || '').trim())
                .filter(Boolean)
                .slice(0, 40)
                .join('\n')
                .slice(0, 1200);
            const incognitoActive = hrefLower.includes('incognito=true')
                || exitBtns.some(isVis)
                || Boolean(incogComposer && isVis(incogComposer));
            return {{
                nonce: typeof {EPHEMERAL_NONCE_JS_VAR} === 'string' ? {EPHEMERAL_NONCE_JS_VAR} : '',
                assistantCount: document.querySelectorAll({msg_sel_json}).length,
                userCount: document.querySelectorAll({user_sel_json}).length,
                turnGroupCount: document.querySelectorAll('[aria-label^="Message " i], [data-testid^="conversation-turn"]').length,
                incognitoActive: Boolean(incognitoActive),
                bannerText
            }};
        }})()"#
    );
    #[derive(Debug, Default, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawProbe {
        #[serde(default)]
        nonce: String,
        #[serde(default)]
        assistant_count: usize,
        #[serde(default)]
        user_count: usize,
        #[serde(default)]
        turn_group_count: usize,
        #[serde(default)]
        incognito_active: bool,
        #[serde(default)]
        banner_text: String,
    }
    let raw: RawProbe = ctx
        .session
        .eval_json(&js, Duration::from_secs(3))
        .await
        .unwrap_or_default();
    let incognito_active = raw.incognito_active || is_claude_incognito_dom_text(&raw.banner_text);
    ClaudeTempDomProbe {
        nonce: raw.nonce,
        assistant_count: raw.assistant_count,
        user_count: raw.user_count,
        turn_group_count: raw.turn_group_count,
        incognito_active,
    }
}

async fn probe_and_mark_incognito_toggle(
    ctx: &ClaudeTurnContext<'_>,
    mark_target: bool,
) -> ClaudeIncognitoToggleProbe {
    let attr_json =
        serde_json::to_string(INCOGNITO_TARGET_ATTR).unwrap_or_else(|_| "\"\"".to_string());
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
            const labelOf = (el) => [
                el.getAttribute('aria-label') || '',
                el.getAttribute('title') || '',
                el.getAttribute('data-testid') || '',
            ].join(' ').trim().toLowerCase();

            const allBtns = Array.from(document.querySelectorAll('button, a, [role="button"]')).filter(isVis);
            const hasExitBtn = allBtns.some((el) => {{
                const lbl = labelOf(el);
                return lbl.includes('exit incognito')
                    || lbl.includes('close incognito')
                    || lbl.includes('leave incognito')
                    || lbl.includes('turn off incognito');
            }});
            const hasIncogComposer = Array.from(document.querySelectorAll('[aria-label*="Incognito chat" i]')).some(isVis);
            const bannerText = Array.from(document.querySelectorAll('h1, h2, h3, footer, [role="banner"], main p, main span'))
                .filter(isVis)
                .map((el) => (el.innerText || el.textContent || '').trim())
                .filter(Boolean)
                .slice(0, 40)
                .join('\n')
                .slice(0, 1200);
            const href = location.href || '';
            if (hasExitBtn || hasIncogComposer) {{
                return {{ incognitoActive: true, foundTurnOn: false, bannerText, href }};
            }}

            let target = allBtns.find((el) => {{
                const lbl = labelOf(el);
                return lbl.includes('use incognito')
                    || lbl.includes('turn on incognito')
                    || lbl.includes('start incognito')
                    || lbl.includes('enable incognito');
            }}) || null;
            if (!target) {{
                target = allBtns.find((el) => {{
                    const lbl = labelOf(el);
                    const hrefAttr = (el.getAttribute('href') || '').toLowerCase();
                    if (hrefAttr.includes('incognito=true')) return true;
                    return lbl.includes('incognito')
                        && !lbl.includes('exit')
                        && !lbl.includes('close')
                        && !lbl.includes('leave')
                        && !lbl.includes('off');
                }}) || null;
            }}
            if (target && {mark_target}) {{
                target.setAttribute(attrName, '1');
            }}
            return {{ incognitoActive: false, foundTurnOn: Boolean(target), bannerText, href }};
        }})()"#
    );
    let mut probe: ClaudeIncognitoToggleProbe = ctx
        .session
        .eval_json(&js, Duration::from_secs(3))
        .await
        .unwrap_or_default();
    if !probe.incognito_active && is_claude_incognito_dom_text(&probe.banner_text) {
        probe.incognito_active = true;
        probe.found_turn_on = false;
    }
    probe
}

async fn clear_incognito_target_attr(ctx: &ClaudeTurnContext<'_>) {
    let attr_json =
        serde_json::to_string(INCOGNITO_TARGET_ATTR).unwrap_or_else(|_| "\"\"".to_string());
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

/// Đảm bảo tab Claude đang ở đúng chế độ Incognito trên DOM (xác minh `Exit incognito` / banner,
/// tự bấm `Use incognito` hoặc điều hướng lại `/new?incognito=true` nếu SPA bỏ qua query param).
pub(crate) async fn ensure_claude_incognito_active(
    ctx: &ClaudeTurnContext<'_>,
    driver: &HumanInteractionDriver,
) -> Result<bool, HubError> {
    let wait_deadline = Instant::now() + Duration::from_secs(3);
    let mut found_turn_on = false;
    let mut last_href = String::new();
    while Instant::now() < wait_deadline {
        let state = probe_and_mark_incognito_toggle(ctx, true).await;
        last_href = state.href;
        if state.incognito_active {
            clear_incognito_target_attr(ctx).await;
            tracing::info!(
                profile_id = %ctx.surface.profile_id,
                href = %last_href,
                "Đã xác nhận Claude đang ở chế độ Incognito"
            );
            return Ok(true);
        }
        if state.found_turn_on {
            found_turn_on = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    if found_turn_on {
        let target_selector = format!("[{INCOGNITO_TARGET_ATTR}=\"1\"]");
        let clicked_cdp = driver
            .click_selector(ctx.session, &target_selector, Duration::from_secs(2))
            .await
            .is_ok();
        let mut active_after = false;
        if clicked_cdp {
            tokio::time::sleep(Duration::from_millis(350)).await;
            let check = probe_and_mark_incognito_toggle(ctx, true).await;
            last_href = check.href;
            active_after = check.incognito_active;
        }
        if !active_after {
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
        clear_incognito_target_attr(ctx).await;

        let confirm_deadline = Instant::now() + Duration::from_millis(2_500);
        while Instant::now() < confirm_deadline {
            let check = probe_and_mark_incognito_toggle(ctx, false).await;
            last_href = check.href;
            if check.incognito_active {
                verify_cloudflare_and_wait_composer(ctx).await?;
                tracing::info!(
                    profile_id = %ctx.surface.profile_id,
                    href = %last_href,
                    "Đã bật thành công Claude Incognito bằng nút Use incognito"
                );
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_millis(180)).await;
        }
    } else {
        clear_incognito_target_attr(ctx).await;
    }

    // Fallback 1 lần: điều hướng lại `/new?incognito=true` khi URL chưa có hoặc SPA bỏ qua.
    let target_url = build_claude_incognito_url(ctx.adapter.base_url());
    ctx.session
        .navigate(&target_url, Duration::from_secs(20))
        .await?;
    verify_cloudflare_and_wait_composer(ctx).await?;

    let final_deadline = Instant::now() + Duration::from_millis(2_500);
    while Instant::now() < final_deadline {
        let check = probe_and_mark_incognito_toggle(ctx, false).await;
        last_href = check.href;
        if check.incognito_active {
            tracing::info!(
                profile_id = %ctx.surface.profile_id,
                href = %last_href,
                "Đã xác nhận Claude Incognito sau điều hướng fallback"
            );
            return Ok(true);
        }
        tokio::time::sleep(Duration::from_millis(180)).await;
    }

    tracing::warn!(
        profile_id = %ctx.surface.profile_id,
        href = %last_href,
        "Không xác nhận được thanh Incognito trên Claude sau cả click lẫn navigate fallback"
    );
    Ok(false)
}

async fn click_exit_incognito_if_present(
    ctx: &ClaudeTurnContext<'_>,
    driver: &HumanInteractionDriver,
) -> bool {
    let attr_json =
        serde_json::to_string(INCOGNITO_EXIT_ATTR).unwrap_or_else(|_| "\"\"".to_string());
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
            const exitBtn = Array.from(document.querySelectorAll('button, a, [role="button"]'))
                .filter(isVis)
                .find((el) => {{
                    const lbl = [
                        el.getAttribute('aria-label') || '',
                        el.getAttribute('title') || '',
                        el.getAttribute('data-testid') || '',
                    ].join(' ').trim().toLowerCase();
                    return lbl.includes('exit incognito')
                        || lbl.includes('close incognito')
                        || lbl.includes('leave incognito')
                        || lbl.includes('turn off incognito');
                }});
            if (!exitBtn) return false;
            exitBtn.setAttribute(attrName, '1');
            return true;
        }})()"#
    );
    let found = ctx
        .session
        .eval_value(&mark_js, Duration::from_secs(2))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !found {
        return false;
    }

    let sel = format!("[{INCOGNITO_EXIT_ATTR}=\"1\"]");
    let clicked_cdp = driver
        .click_selector(ctx.session, &sel, Duration::from_secs(2))
        .await
        .is_ok();
    if !clicked_cdp {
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
    tokio::time::sleep(Duration::from_millis(350)).await;
    true
}

pub(crate) async fn prepare_temporary_navigation(
    ctx: &ClaudeTurnContext<'_>,
    input: &WebTextTurnInput,
    driver: &HumanInteractionDriver,
) -> Result<String, HubError> {
    ctx.notify_phase(TurnExecutionPhase::Navigating);
    let cur_url = read_current_url_and_verify_not_auth(ctx).await?;
    let probe = probe_temp_dom(ctx).await;

    if let Some(expected_cid) = input
        .existing_conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let parsed = parse_ephemeral_conversation_id(expected_cid, ProviderId::Claude);
        let sid_match = parsed.is_some_and(|(sid, _)| sid == ctx.surface.surface_id);
        let nonce_present = !probe.nonce.is_empty();
        let nonce_match = parsed.is_some_and(|(_, expected_nonce)| expected_nonce == probe.nonce);
        if !can_reuse_claude_ephemeral_dom(
            expected_cid,
            &ctx.surface.surface_id,
            &probe.nonce,
            probe.assistant_count,
            probe.user_count,
            input.force_reload_conversation,
        ) {
            let diag = format!(
                "url={cur_url}, sid_match={sid_match}, nonce_present={nonce_present}, nonce_match={nonce_match}, assistant_count={}, user_count={}, force_reload={}",
                probe.assistant_count, probe.user_count, input.force_reload_conversation
            );
            tracing::info!(
                profile_id = %ctx.surface.profile_id,
                expected_cid,
                %diag,
                "Claude ephemeral DOM không tái sử dụng được; trả ConversationNotFound"
            );
            return Err(HubError::ConversationNotFound {
                provider: ProviderId::Claude,
                conversation_id: expected_cid.to_string(),
                message: format!(
                    "Phiên Incognito trên Claude không còn trên tab hiện tại ({diag}); tự mở phiên tạm mới kèm ngữ cảnh."
                ),
            });
        }
        verify_cloudflare_and_wait_composer(ctx).await?;
        return Ok(expected_cid.to_string());
    }

    let base_url = ctx.adapter.base_url().trim_end_matches('/');
    let incog_url = build_claude_incognito_url(base_url);
    let is_clean_fresh_incognito = !input.force_reload_conversation
        && cur_url.starts_with(base_url)
        && probe.incognito_active
        && parse_claude_conversation_id(&cur_url).is_none()
        && !probe.is_dirty();
    if !is_clean_fresh_incognito {
        if probe.incognito_active && probe.is_dirty() {
            let _ = click_exit_incognito_if_present(ctx, driver).await;
        }
        ctx.session
            .navigate(&incog_url, Duration::from_secs(25))
            .await?;
    }

    verify_cloudflare_and_wait_composer(ctx).await?;
    let _ = ensure_claude_incognito_active(ctx, driver).await?;

    let post_probe = probe_temp_dom(ctx).await;
    if post_probe.is_dirty() {
        tracing::warn!(
            profile_id = %ctx.surface.profile_id,
            assistant_count = post_probe.assistant_count,
            user_count = post_probe.user_count,
            turn_group_count = post_probe.turn_group_count,
            nonce_present = !post_probe.nonce.is_empty(),
            "Phát hiện DOM Claude Incognito cũ còn sót sau navigate; thực hiện hard clean reset"
        );
        let _ = click_exit_incognito_if_present(ctx, driver).await;
        ctx.session
            .navigate(&format!("{base_url}/new"), Duration::from_secs(20))
            .await?;
        verify_cloudflare_and_wait_composer(ctx).await?;
        let _ = ensure_claude_incognito_active(ctx, driver).await?;
        let final_probe = probe_temp_dom(ctx).await;
        if final_probe.has_messages() {
            return Err(HubError::Upstream(
                "Không thể xóa sạch phiên Claude Incognito cũ để mở cuộc trò chuyện mới."
                    .to_string(),
            ));
        }
    }
    let _ = read_current_url_and_verify_not_auth(ctx).await?;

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
            "Không gắn được __codexHubEphemeralNonce trên Claude Incognito"
        );
    }

    Ok(format_ephemeral_conversation_id(
        ProviderId::Claude,
        &ctx.surface.surface_id,
        &new_nonce,
    ))
}

pub(crate) async fn run_temporary_turn(
    adapter: &ClaudeAdapter,
    surface: &AcquiredSurfaceDescriptor,
    input: WebTextTurnInput,
    phase_sink: Option<&dyn TurnPhaseSink>,
) -> Result<WebTextTurnOutput, HubError> {
    let turn_start = Instant::now();
    let (session, cdp_connect_ms) = adapter.get_or_connect_session(surface).await?;
    let ctx = ClaudeTurnContext {
        adapter,
        surface,
        session: &session,
        phase_sink,
        turn_start,
        cdp_connect_ms,
    };
    let driver = HumanInteractionDriver::new(adapter.config.interaction_profile);

    let ephemeral_cid = prepare_temporary_navigation(&ctx, &input, &driver).await?;
    install_salvage_step(&ctx).await;
    let model_select_ms = select_capability_step(&ctx, &input).await;
    let prompt_to_send = attach_documents_step(&ctx, &input).await;
    let baselines = read_dom_baselines(&ctx).await;
    let time_to_submit_ms = compose_and_submit_step(&ctx, &prompt_to_send, &baselines).await?;
    let extracted = poll_and_extract_step(&ctx, &baselines).await?;

    Ok(build_turn_output(
        &ctx,
        extracted,
        Some(ephemeral_cid),
        model_select_ms,
        time_to_submit_ms,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_claude_incognito_url_cleanly() {
        assert_eq!(
            build_claude_incognito_url("https://claude.ai/"),
            "https://claude.ai/new?incognito=true"
        );
        assert_eq!(
            build_claude_incognito_url("https://claude.ai"),
            "https://claude.ai/new?incognito=true"
        );
    }

    #[test]
    fn detects_claude_incognito_dom_markers() {
        assert!(is_claude_incognito_dom_text("You’re incognito"));
        assert!(is_claude_incognito_dom_text("You're incognito"));
        assert!(is_claude_incognito_dom_text("Incognito chat"));
        assert!(is_claude_incognito_dom_text(
            "Incognito sessions stay out of your history and search, and aren’t used to train Claude."
        ));
        assert!(is_claude_incognito_dom_text(
            "No history or Claude training."
        ));
        assert!(is_claude_incognito_dom_text("Exit incognito"));
        assert!(!is_claude_incognito_dom_text("Happy holidays, Hiếu đại ca"));
    }

    #[test]
    fn validates_claude_ephemeral_dom_reuse_strictly() {
        let cid = format_ephemeral_conversation_id(ProviderId::Claude, "wv-c1", "n999");
        assert!(can_reuse_claude_ephemeral_dom(
            &cid, "wv-c1", "n999", 2, 2, false
        ));
        assert!(!can_reuse_claude_ephemeral_dom(
            &cid, "wv-c1", "n999", 2, 2, true
        ));
        assert!(!can_reuse_claude_ephemeral_dom(
            &cid, "wv-c2", "n999", 2, 2, false
        ));
        assert!(!can_reuse_claude_ephemeral_dom(
            &cid, "wv-c1", "n000", 2, 2, false
        ));
        assert!(!can_reuse_claude_ephemeral_dom(
            &cid, "wv-c1", "n999", 0, 0, false
        ));
    }

    #[test]
    fn detects_dirty_claude_temp_dom_probe() {
        assert!(!ClaudeTempDomProbe::default().is_dirty());
        assert!(ClaudeTempDomProbe {
            nonce: "abc".into(),
            ..Default::default()
        }
        .is_dirty());
        assert!(ClaudeTempDomProbe {
            assistant_count: 1,
            ..Default::default()
        }
        .is_dirty());
        assert!(ClaudeTempDomProbe {
            user_count: 1,
            ..Default::default()
        }
        .is_dirty());
        assert!(ClaudeTempDomProbe {
            turn_group_count: 2,
            ..Default::default()
        }
        .is_dirty());
    }
}
