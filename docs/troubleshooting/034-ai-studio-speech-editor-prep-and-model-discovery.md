# 034 — AI Studio TTS lỗi `504` thiếu editor, chat sai `?model=` & model discovery tĩnh

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/adapters/adapter-ai-studio/src/{lib.rs,speech.rs}`

## ⚡ TL;DR
- **Triệu chứng:** Gọi `POST /v1beta/models/gemini-2.5-pro-preview-tts:generateContent` trên Native WebView trả `504` (`Không tìm thấy khung nhập TTS AI Studio`); text turn không tự rời `/generate-speech` về `/prompts/new_chat`, bỏ qua `?model=<slug>` và chỉ có danh sách model tĩnh.
- **Nguyên nhân gốc rễ:** `speech.rs` vào thẳng `/generate-speech` thiếu `?model=...`, chưa qua bước mở preset / chuyển `TEXT` mode (`prepareEditor`), chưa chụp `baseline_audio_src`, chưa chọn giọng nói, chưa dừng phát audio sau khi trích xuất; `adapter-ai-studio/src/lib.rs` chỉ check `starts_with(base_url)` và stub `discover_models`.
- **Cách sửa:** Bổ sung `build_ai_studio_speech_url`, `prepare_speech_editor`, `baseline_audio_src`, cấu hình giọng nói + tìm kiếm voice drawer, `fetch` chunked base64 + `pause_generated_audio_playback` và fail-fast khi đóng cửa sổ; nâng cấp `build_ai_studio_chat_url`, `is_chat_url_matching_target`, `discover_models` quét DOM động và gắn `phase_sink` cho toàn bộ 6 adapters.

## Ghi chú kiểm chứng trên Native WebView (chạy ẩn)
- Đã làm sạch `noiseSel` của `adapter-ai-studio` (bỏ xóa nhầm `mat-accordion`, loại bỏ nút/icon `content_copy`, `thumb_up`, `thumb_down`, `ms-chat-turn-options` và timestamp) để hết `MISSING_TRANSPORT_FENCE`.
- Đã bổ sung `has_unclosed_envelope` (giống `adapter-gemini`) và nâng ngưỡng ổn định `3/6` chu kỳ để chống chốt cắt ngang khi mới stream `<webResponse>` chưa đóng `</webResponse>`.
- Kết quả live test:
  - Gemini Image (`POST /v1/images/generations`): `HTTP 200`, `image/png`, `1024x1024`, `425 KB`, `21.8s`.
  - AI Studio TTS (`POST /v1beta/models/gemini-2.5-pro-preview-tts:generateContent`): `HTTP 200`, `audio/wav`, `96.6–173.4 KB`, `9.4–10.5s`.
  - AI Studio Model Discovery (`POST /admin/models/refresh`): `HTTP 200`, `4.3–7.7s`, quét được `ai-studio/gemini-helium`.
  - AI Studio Text Turn sau TTS (`POST /v1/responses`, `ai-studio/auto`): `HTTP 200`, trả đúng `"OK"`, `58.98s` (hiển thị đúng pha `generating` nhờ `phase_sink`).
