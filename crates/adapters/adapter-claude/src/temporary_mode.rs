//! Điều phối lượt chạy chế độ Ẩn danh (`/new?incognito=true`) của Claude Web.
//! Tách biệt hoàn toàn khỏi `saved_mode.rs`: dùng `window.__codexHubEphemeralNonce` và tiền tố
//! `ephemeral:claude:<surface_id>:<nonce>` để giữ mạch multi-turn & vòng lặp Tool trên cùng tab.

use crate::selectors::{CLAUDE_ASSISTANT_MESSAGE, CLAUDE_USER_MESSAGE};
use crate::turn_steps::{
    attach_documents_step, build_turn_output, compose_and_submit_step, install_salvage_step,
    poll_and_extract_step, read_current_url_and_verify_not_auth, read_dom_baselines,
    select_capability_step, verify_cloudflare_and_wait_composer, ClaudeTurnContext,
};
use crate::{parse_claude_conversation_id, ClaudeAdapter};
use hub_core::{
    format_ephemeral_conversation_id, generate_ephemeral_dom_nonce,
    parse_ephemeral_conversation_id, AcquiredSurfaceDescriptor, HubError, ProviderId,
    TurnExecutionPhase, TurnPhaseSink, WebTextTurnInput, WebTextTurnOutput,
};
use serde::Deserialize;
use std::time::{Duration, Instant};

const EPHEMERAL_NONCE_JS_VAR: &str = "window.__codexHubEphemeralNonce";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeTempDomProbe {
    #[serde(default)]
    nonce: String,
    #[serde(default)]
    assistant_count: usize,
    #[serde(default)]
    user_count: usize,
}

pub fn build_claude_incognito_url(base_url: &str) -> String {
    format!("{}/new?incognito=true", base_url.trim_end_matches('/'))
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
        r#"(() => ({{
            nonce: typeof {EPHEMERAL_NONCE_JS_VAR} === 'string' ? {EPHEMERAL_NONCE_JS_VAR} : '',
            assistantCount: document.querySelectorAll({msg_sel_json}).length,
            userCount: document.querySelectorAll({user_sel_json}).length
        }}))()"#
    );
    ctx.session
        .eval_json(&js, Duration::from_secs(3))
        .await
        .unwrap_or_default()
}

pub(crate) async fn prepare_temporary_navigation(
    ctx: &ClaudeTurnContext<'_>,
    input: &WebTextTurnInput,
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
        && cur_url.contains("incognito=true")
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

    let ephemeral_cid = prepare_temporary_navigation(&ctx, &input).await?;
    install_salvage_step(&ctx).await;
    let model_select_ms = select_capability_step(&ctx, &input).await;
    let prompt_to_send = attach_documents_step(&ctx, &input).await;
    let baselines = read_dom_baselines(&ctx).await;
    let time_to_submit_ms = compose_and_submit_step(&ctx, &prompt_to_send, baselines).await?;
    let extracted = poll_and_extract_step(&ctx, baselines).await?;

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
