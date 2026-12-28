//! Điều phối lượt chạy chế độ Lưu lịch sử (Saved Chat `/chat/<id>`) của Claude Web.

use crate::turn_steps::{
    attach_documents_step, build_turn_output, compose_and_submit_step, install_salvage_step,
    poll_and_extract_step, read_current_url_and_verify_not_auth, read_dom_baselines,
    select_capability_step, verify_cloudflare_and_wait_composer, ClaudeTurnContext,
};
use crate::{
    parse_claude_conversation_id, should_navigate_claude_url,
    wait_for_existing_conversation_hydrated, ClaudeAdapter,
};
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ProviderId, TurnExecutionPhase, TurnPhaseSink,
    WebTextTurnInput, WebTextTurnOutput,
};
use std::time::{Duration, Instant};

pub(crate) async fn prepare_saved_navigation(
    ctx: &ClaudeTurnContext<'_>,
    input: &WebTextTurnInput,
) -> Result<(), HubError> {
    ctx.notify_phase(TurnExecutionPhase::Navigating);
    let target_url = input
        .existing_conversation_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|id| format!("{}/chat/{id}", ctx.adapter.base_url()))
        .unwrap_or_else(|| format!("{}/new", ctx.adapter.base_url()));

    let cur_url = read_current_url_and_verify_not_auth(ctx).await?;
    let is_new_saved_chat = input
        .existing_conversation_id
        .as_deref()
        .is_none_or(|s| s.trim().is_empty());
    let pre_probe = if is_new_saved_chat {
        crate::temporary_mode::probe_temp_dom(ctx).await
    } else {
        crate::temporary_mode::ClaudeTempDomProbe::default()
    };
    let did_navigate = should_navigate_claude_url(
        &cur_url,
        ctx.adapter.base_url(),
        input.existing_conversation_id.as_deref(),
        input.force_reload_conversation,
    ) || (is_new_saved_chat
        && (pre_probe.is_dirty() || pre_probe.incognito_active));
    if did_navigate {
        if is_new_saved_chat && cur_url.trim_end_matches('/') == target_url.trim_end_matches('/') {
            let _ = ctx
                .session
                .navigate("about:blank", Duration::from_secs(5))
                .await;
        }
        ctx.session
            .navigate(&target_url, Duration::from_secs(25))
            .await?;
    }
    verify_cloudflare_and_wait_composer(ctx).await?;
    if is_new_saved_chat && did_navigate {
        let post_probe = crate::temporary_mode::probe_temp_dom(ctx).await;
        if post_probe.incognito_active || post_probe.is_dirty() {
            tracing::warn!(
                profile_id = %ctx.surface.profile_id,
                incognito_active = post_probe.incognito_active,
                assistant_count = post_probe.assistant_count,
                user_count = post_probe.user_count,
                "Claude vẫn còn trạng thái Incognito/bẩn sau khi chuyển sang saved mode; thực hiện hard clean reset"
            );
            let _ = ctx
                .session
                .navigate("about:blank", Duration::from_secs(5))
                .await;
            ctx.session
                .navigate(&target_url, Duration::from_secs(25))
                .await?;
            verify_cloudflare_and_wait_composer(ctx).await?;
            let after_reset = crate::temporary_mode::probe_temp_dom(ctx).await;
            if after_reset.incognito_active {
                let _ = ctx
                    .session
                    .eval_value(
                        r#"(() => {
                            const btn = document.querySelector(
                                'button[aria-label*="Exit incognito" i], button[aria-label*="Close incognito" i], button[aria-label*="Leave incognito" i], button[aria-label*="Turn off incognito" i]'
                            );
                            if (btn) { btn.click(); return true; }
                            return false;
                        })()"#,
                        Duration::from_secs(2),
                    )
                    .await;
                tokio::time::sleep(Duration::from_millis(350)).await;
                verify_cloudflare_and_wait_composer(ctx).await?;
            }
        }
    }
    if did_navigate
        && input
            .existing_conversation_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    {
        wait_for_existing_conversation_hydrated(ctx.session, Duration::from_secs(3)).await;
        if let Some(expected) = input
            .existing_conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let post_url: String = ctx
                .session
                .eval_json("location.href", Duration::from_secs(3))
                .await
                .unwrap_or_default();
            if parse_claude_conversation_id(&post_url).is_none() {
                return Err(HubError::ConversationNotFound {
                    provider: ProviderId::Claude,
                    conversation_id: expected.to_string(),
                    message: format!("Claude đã chuyển hướng khỏi đoạn chat cũ về {post_url}"),
                });
            }
        }
    }
    Ok(())
}

pub(crate) async fn resolve_saved_conversation_id(ctx: &ClaudeTurnContext<'_>) -> Option<String> {
    let final_url: String = ctx
        .session
        .eval_json("location.href", Duration::from_secs(2))
        .await
        .unwrap_or_default();
    parse_claude_conversation_id(&final_url)
}

pub(crate) async fn run_saved_turn(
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

    prepare_saved_navigation(&ctx, &input).await?;
    install_salvage_step(&ctx).await;
    let model_select_ms = select_capability_step(&ctx, &input).await;
    let prompt_to_send = attach_documents_step(&ctx, &input).await;
    let baselines = read_dom_baselines(&ctx).await;
    let time_to_submit_ms = compose_and_submit_step(&ctx, &prompt_to_send, &baselines).await?;
    let extracted = poll_and_extract_step(&ctx, &baselines).await?;
    let conversation_id = resolve_saved_conversation_id(&ctx).await;

    Ok(build_turn_output(
        &ctx,
        extracted,
        conversation_id,
        model_select_ms,
        time_to_submit_ms,
    ))
}
