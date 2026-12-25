//! Điều phối lượt chạy chế độ Lưu lịch sử (Saved Chat `/app/<id>`) của Gemini Web.

use crate::capability::GeminiCapabilityPicker;
use crate::turn_steps::{
    attach_and_prepare_prompt_step, build_turn_output, compose_and_submit_step,
    install_salvage_and_verify_ready, observe_response_step, select_capability_step,
    GeminiTurnContext,
};
use crate::url::{
    build_gemini_conversation_url, parse_gemini_conversation_id, read_current_url,
    should_navigate_to_gemini_target, wait_for_gemini_conversation_id,
};
use crate::{wait_for_existing_conversation_hydrated, GeminiAdapter};
use hub_cdp::{CdpPageSession, HumanInteractionDriver};
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ProviderId, TurnExecutionPhase, TurnPhaseSink,
    WebTextTurnInput, WebTextTurnOutput,
};
use std::time::{Duration, Instant};

pub(crate) async fn prepare_saved_navigation(
    ctx: &GeminiTurnContext<'_>,
    input: &WebTextTurnInput,
) -> Result<bool, HubError> {
    ctx.notify_phase(TurnExecutionPhase::Navigating);
    let target_url = match input.existing_conversation_id.as_deref() {
        Some(cid) => build_gemini_conversation_url(&ctx.adapter.base_origin(), cid)
            .unwrap_or_else(|| ctx.adapter.home_url()),
        None => ctx.adapter.home_url(),
    };

    let cur_url = read_current_url(ctx.session).await.unwrap_or_default();
    let should_nav = input.force_reload_conversation
        || should_navigate_to_gemini_target(
            &cur_url,
            &ctx.adapter.base_origin(),
            input.existing_conversation_id.as_deref(),
        );
    if should_nav {
        if input.force_reload_conversation
            && !should_navigate_to_gemini_target(
                &cur_url,
                &ctx.adapter.base_origin(),
                input.existing_conversation_id.as_deref(),
            )
        {
            let _ = ctx
                .session
                .eval_value("location.reload(); true", Duration::from_secs(3))
                .await;
            tokio::time::sleep(Duration::from_millis(600)).await;
        } else {
            ctx.session
                .navigate(&target_url, Duration::from_secs(20))
                .await?;
        }
    }

    install_salvage_and_verify_ready(ctx).await?;
    if should_nav && input.existing_conversation_id.is_some() {
        wait_for_existing_conversation_hydrated(ctx.session, Duration::from_secs(4)).await;
        if let Some(expected) = input
            .existing_conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let post_hydrate_url = read_current_url(ctx.session).await.unwrap_or_default();
            if parse_gemini_conversation_id(&post_hydrate_url).is_none() {
                return Err(HubError::ConversationNotFound {
                    provider: ProviderId::Gemini,
                    conversation_id: expected.to_string(),
                    message: format!(
                        "Gemini đã chuyển hướng khỏi đoạn chat cũ về {post_hydrate_url}"
                    ),
                });
            }
        }
    }

    Ok(should_nav)
}

pub(crate) async fn resolve_saved_conversation_id(
    ctx: &GeminiTurnContext<'_>,
    existing_conversation_id: Option<String>,
) -> Option<String> {
    existing_conversation_id.or(wait_for_gemini_conversation_id(
        ctx.session,
        Duration::from_secs(2),
    )
    .await)
}

pub(crate) async fn run_saved_turn_on_session(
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

    let should_nav = prepare_saved_navigation(&ctx, &input).await?;
    let driver = HumanInteractionDriver::new(adapter.config.interaction_profile);
    if adapter.config.use_temporary_chat_when_ephemeral && input.existing_conversation_id.is_none()
    {
        let _ = GeminiCapabilityPicker::ensure_temporary_chat(session, &driver).await;
    }

    let retained_existing_dom = !should_nav && input.existing_conversation_id.is_some();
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
    let conversation_id = resolve_saved_conversation_id(&ctx, input.existing_conversation_id).await;

    Ok(build_turn_output(
        &ctx,
        observed,
        conversation_id,
        model_select_ms,
        time_to_submit_ms,
    ))
}
