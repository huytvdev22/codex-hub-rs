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

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeTempDomProbe {
    #[serde(default)]
    nonce: String,
    #[serde(default)]
    assistant_count: usize,
    #[serde(default)]
    user_count: usize,
    #[serde(default)]
    incognito_active: bool,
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

async fn probe_temp_dom(ctx: &ClaudeTurnContext<'_>) -> ClaudeTempDomProbe {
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
            const exitBtns = Array.from(document.querySelectorAll(
                'button[aria-label*="Exit incognito" i], button[aria-label*="Close incognito" i], button[aria-label*="Leave incognito" i], button[aria-label*="Turn off incognito" i]'
            ));
            const incogComposer = document.querySelector('[aria-label*="Incognito chat" i]');
            const incognitoActive = exitBtns.some(isVis) || (incogComposer && isVis(incogComposer));
            return {{
                nonce: typeof {EPHEMERAL_NONCE_JS_VAR} === 'string' ? {EPHEMERAL_NONCE_JS_VAR} : '',
                assistantCount: document.querySelectorAll({msg_sel_json}).length,
                userCount: document.querySelectorAll({user_sel_json}).length,
                incognitoActive: Boolean(incognitoActive)
            }};
        }})()"#
    );
    ctx.session
        .eval_json(&js, Duration::from_secs(3))
        .await
        .unwrap_or_default()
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
        if !can_reuse_claude_ephemeral_dom(
            expected_cid,
            &ctx.surface.surface_id,
            &probe.nonce,
            probe.assistant_count,
            probe.user_count,
            input.force_reload_conversation,
        ) {
            return Err(HubError::ConversationNotFound {
                provider: ProviderId::Claude,
                conversation_id: expected_cid.to_string(),
                message: "Phiên Incognito trên Claude không còn trên tab hiện tại; tự mở phiên tạm mới kèm ngữ cảnh.".to_string(),
            });
        }
        verify_cloudflare_and_wait_composer(ctx).await?;
        return Ok(expected_cid.to_string());
    }

    let is_clean_fresh_incognito = !input.force_reload_conversation
        && cur_url.starts_with(ctx.adapter.base_url())
        && probe.incognito_active
        && parse_claude_conversation_id(&cur_url).is_none()
        && probe.nonce.is_empty()
        && probe.assistant_count == 0
        && probe.user_count == 0;
    if !is_clean_fresh_incognito {
        let target_url = build_claude_incognito_url(ctx.adapter.base_url());
        ctx.session
            .navigate(&target_url, Duration::from_secs(25))
            .await?;
    }

    verify_cloudflare_and_wait_composer(ctx).await?;
    let _ = ensure_claude_incognito_active(ctx, driver).await?;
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
}
