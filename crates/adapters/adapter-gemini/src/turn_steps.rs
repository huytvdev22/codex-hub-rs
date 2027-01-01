//! Các bước nguyên tử (atomic turn steps) dùng chung giữa các chế độ chat của Gemini Web.

use crate::attachments::{attach_required_document, attach_turn_documents};
use crate::capability::{GeminiCapabilityPicker, GeminiCapabilityTarget, GeminiThinkingEffort};
use crate::observer::{
    capture_response_baseline, observe_gemini_response, GeminiObservedOutput,
    GeminiResponseBaseline,
};
use crate::selectors::GEMINI_COMPOSER;
use crate::url::{
    detect_gemini_signed_out_dom, dismiss_discovery_dialog_if_visible, is_gemini_auth_url,
    read_current_url,
};
use crate::{
    submit_text_prompt, wait_for_composer, wait_for_composer_idle, GeminiAdapter,
    GEMINI_COMPOSER_HARD_LIMIT_CHARS, GEMINI_LONG_PROMPT_ATTACH_THRESHOLD_CHARS,
    GEMINI_MAX_DOCUMENT_ATTACHMENTS, GEMINI_REACTIVE_ATTACH_MIN_CHARS,
};
use hub_cdp::{
    install_clipboard_salvage, CdpPageSession, GenerationNetworkTracker, HumanInteractionDriver,
    InsertTextOptions,
};
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ProviderId, TurnExecutionPhase, TurnPhaseSink,
    TurnTimingBreakdown, WebTextTurnInput, WebTextTurnOutput,
};
use hub_protocol::{build_long_prompt_attachment, count_non_image_documents};
use std::time::{Duration, Instant};

pub(crate) struct GeminiTurnContext<'a> {
    pub adapter: &'a GeminiAdapter,
    pub surface: &'a AcquiredSurfaceDescriptor,
    pub session: &'a CdpPageSession,
    pub phase_sink: Option<&'a dyn TurnPhaseSink>,
    pub turn_start: Instant,
    pub cdp_connect_ms: u64,
}

impl GeminiTurnContext<'_> {
    pub(crate) fn notify_phase(&self, phase: TurnExecutionPhase) {
        if let Some(sink) = self.phase_sink {
            sink.on_phase(phase);
        }
    }
}

pub(crate) async fn install_salvage_and_verify_ready(
    ctx: &GeminiTurnContext<'_>,
) -> Result<(), HubError> {
    let _ = install_clipboard_salvage(
        ctx.session,
        Some(&ctx.adapter.base_origin()),
        true,
        Duration::from_secs(2),
    )
    .await;

    wait_for_composer(ctx.session, Duration::from_secs(25)).await?;
    let after_url = read_current_url(ctx.session).await.unwrap_or_default();
    if is_gemini_auth_url(&after_url)
        || detect_gemini_signed_out_dom(ctx.session)
            .await
            .unwrap_or(false)
    {
        return Err(HubError::AuthRequired {
            provider: ProviderId::Gemini,
            profile_id: ctx.surface.profile_id.clone(),
            message: format!(
                "Chưa đăng nhập Gemini. Hãy chạy `codex-hub profiles login gemini {}`.",
                ctx.surface.profile_id
            ),
        });
    }

    let _ = dismiss_discovery_dialog_if_visible(ctx.session).await;
    wait_for_composer_idle(ctx.session, Duration::from_secs(18)).await
}

pub(crate) async fn select_capability_step(
    ctx: &GeminiTurnContext<'_>,
    driver: &HumanInteractionDriver,
    input: &WebTextTurnInput,
    retained_existing_dom: bool,
) -> Result<u64, HubError> {
    ctx.notify_phase(TurnExecutionPhase::SelectingModel);
    let target_cap = GeminiCapabilityTarget {
        model_slug: input.model_slug.clone(),
        reasoning_effort: GeminiThinkingEffort::parse(input.reasoning_effort.as_deref()),
    };
    let is_auto_model = input.model_slug.is_empty()
        || input.model_slug.eq_ignore_ascii_case("auto")
        || input.model_slug.eq_ignore_ascii_case("gemini/auto");
    let skip_picker_on_retained_auto = retained_existing_dom && is_auto_model;
    let model_select_start = Instant::now();
    if !skip_picker_on_retained_auto {
        let cap_res = GeminiCapabilityPicker::ensure_capability(
            ctx.session,
            driver,
            &target_cap,
            &ctx.surface.profile_id,
        )
        .await?;
        if target_cap.reasoning_effort.is_some() && !cap_res.thinking_selected {
            tracing::warn!(
                profile_id = %ctx.surface.profile_id,
                model = %input.model_slug,
                requested_effort = ?target_cap.reasoning_effort,
                "Không áp được mức độ Thinking yêu cầu trên Gemini Web — giữ mức mặc định hiện tại"
            );
        }
    }
    let model_select_ms = if skip_picker_on_retained_auto {
        0
    } else {
        model_select_start.elapsed().as_millis() as u64
    };
    if let Some(sink) = ctx.phase_sink {
        sink.on_model_selected(model_select_ms);
        sink.on_phase(TurnExecutionPhase::Submitting);
    }
    Ok(model_select_ms)
}

pub(crate) async fn attach_and_prepare_prompt_step(
    ctx: &GeminiTurnContext<'_>,
    driver: &HumanInteractionDriver,
    input: &WebTextTurnInput,
) -> Result<(String, usize, bool), HubError> {
    // Đính kèm đúng input cho ảnh (`input_image`) và tài liệu (`conversation-history.txt`...) kèm chờ upload hoàn tất.
    let mut prompt_to_send = input.prompt.clone();
    let mut non_image_docs_attached = 0usize;
    let mut attached_long_prompt_file = false;
    if !input.documents.is_empty() {
        let has_non_image_docs = count_non_image_documents(&input.documents) > 0;
        let attach_out = attach_turn_documents(ctx.session, driver, &input.documents).await?;
        non_image_docs_attached = attach_out.documents_attached;
        if has_non_image_docs && attach_out.documents_attached == 0 {
            if let Some(fallback) = input.fallback_prompt_without_documents.clone() {
                prompt_to_send = fallback;
            }
        }
    }

    // Chỉ chủ động đóng gói thành tệp đính kèm dùng chung khi prompt vượt ngưỡng an toàn (> 28k ký tự),
    // tránh đính kèm file tràn lan cho mọi lượt Turn 1 bình thường (vốn dài 14k–22k ký tự).
    if prompt_to_send.chars().count() > GEMINI_LONG_PROMPT_ATTACH_THRESHOLD_CHARS
        && non_image_docs_attached < GEMINI_MAX_DOCUMENT_ATTACHMENTS
    {
        let prompt_chars = prompt_to_send.chars().count();
        let pkg = build_long_prompt_attachment(&prompt_to_send);
        let file_name = pkg.document.name.clone();
        match attach_required_document(ctx.session, driver, &pkg.document).await {
            Ok(n) if n > 0 => {
                tracing::info!(
                    prompt_chars,
                    attached_files = n,
                    file_name = %file_name,
                    kind = ?pkg.kind,
                    "Đã đóng gói prompt dài Gemini thành tệp đính kèm"
                );
                prompt_to_send = pkg.short_prompt;
                attached_long_prompt_file = true;
                non_image_docs_attached += n;
            }
            Ok(_) if prompt_chars > GEMINI_COMPOSER_HARD_LIMIT_CHARS => {
                return Err(HubError::Upstream(format!(
                    "Prompt quá dài ({prompt_chars} ký tự, vượt giới hạn ~32.000 ký tự của ô nhập Gemini) và không thể đính kèm tệp {file_name} (0 tệp được nhận)."
                )));
            }
            Err(upload_err) if prompt_chars > GEMINI_COMPOSER_HARD_LIMIT_CHARS => {
                return Err(HubError::Upstream(format!(
                    "Prompt quá dài ({prompt_chars} ký tự, vượt giới hạn ~32.000 ký tự của ô nhập Gemini) và không thể đính kèm tệp {file_name}: {upload_err}"
                )));
            }
            Err(upload_err) => {
                tracing::warn!(
                    error = %upload_err,
                    prompt_chars,
                    file_name = %file_name,
                    "Không đính kèm được tệp prompt dài; tiếp tục thử chèn trực tiếp vào ô nhập Gemini"
                );
            }
            Ok(_) => {
                tracing::warn!(
                    prompt_chars,
                    file_name = %file_name,
                    "Gemini nhận 0 tệp prompt dài; tiếp tục thử chèn trực tiếp vào ô nhập Gemini"
                );
            }
        }
    }

    Ok((
        prompt_to_send,
        non_image_docs_attached,
        attached_long_prompt_file,
    ))
}

pub(crate) async fn compose_and_submit_step(
    ctx: &GeminiTurnContext<'_>,
    driver: &HumanInteractionDriver,
    prompt_to_send: &str,
    non_image_docs_attached: usize,
    attached_long_prompt_file: bool,
) -> Result<(GeminiResponseBaseline, GenerationNetworkTracker, u64), HubError> {
    if let Err(err) = driver
        .insert_text(
            ctx.session,
            GEMINI_COMPOSER,
            prompt_to_send,
            InsertTextOptions::default(),
            Duration::from_secs(20),
        )
        .await
    {
        let should_reactive_attach = !attached_long_prompt_file
            && prompt_to_send.chars().count() > GEMINI_REACTIVE_ATTACH_MIN_CHARS
            && non_image_docs_attached < GEMINI_MAX_DOCUMENT_ATTACHMENTS
            && err.to_string().contains("không khớp");
        if !should_reactive_attach {
            return Err(err);
        }
        let pkg = build_long_prompt_attachment(prompt_to_send);
        tracing::warn!(
            error = %err,
            prompt_chars = prompt_to_send.chars().count(),
            file_name = %pkg.document.name,
            kind = ?pkg.kind,
            "Composer Gemini cắt cụt prompt dài; chuyển sang đính kèm tệp"
        );
        match attach_required_document(ctx.session, driver, &pkg.document).await {
            Ok(n) if n > 0 => {
                driver
                    .insert_text(
                        ctx.session,
                        GEMINI_COMPOSER,
                        &pkg.short_prompt,
                        InsertTextOptions::default(),
                        Duration::from_secs(20),
                    )
                    .await?;
            }
            _ => return Err(err),
        }
    }

    // Chụp baseline & gắn tracker NGAY TRƯỚC khi gửi để tránh lệch baseline do hydrate/reflow khi chèn prompt.
    let baseline = capture_response_baseline(ctx.session).await?;
    let tracker = GenerationNetworkTracker::start(
        ctx.session.subscribe_events(),
        ctx.session.session_id().map(ToOwned::to_owned),
        vec!["StreamGenerate".to_string(), "streamgenerate".to_string()],
    );

    submit_text_prompt(ctx.session, driver, &tracker, Duration::from_secs(15)).await?;
    let time_to_submit_ms = ctx.turn_start.elapsed().as_millis() as u64;
    Ok((baseline, tracker, time_to_submit_ms))
}

pub(crate) async fn observe_response_step(
    ctx: &GeminiTurnContext<'_>,
    baseline: &GeminiResponseBaseline,
    tracker: &GenerationNetworkTracker,
) -> Result<GeminiObservedOutput, HubError> {
    ctx.notify_phase(TurnExecutionPhase::Generating);
    let observed = observe_gemini_response(
        ctx.session,
        baseline,
        tracker,
        Duration::from_millis(ctx.adapter.config.idle_timeout_ms.max(1_000)),
        Duration::from_millis(ctx.adapter.config.hard_timeout_ms.max(2_000)),
        &ctx.surface.profile_id,
    )
    .await?;

    ctx.notify_phase(TurnExecutionPhase::Extracting);
    Ok(observed)
}

pub(crate) fn build_turn_output(
    ctx: &GeminiTurnContext<'_>,
    observed: GeminiObservedOutput,
    conversation_id: Option<String>,
    model_select_ms: u64,
    time_to_submit_ms: u64,
) -> WebTextTurnOutput {
    WebTextTurnOutput {
        raw_response: observed.raw_response,
        conversation_id,
        extraction_source: observed.extraction_source,
        elapsed_ms: ctx.turn_start.elapsed().as_millis() as u64,
        timing: TurnTimingBreakdown {
            cdp_connect_ms: ctx.cdp_connect_ms,
            model_select_ms,
            time_to_submit_ms,
        },
    }
}
