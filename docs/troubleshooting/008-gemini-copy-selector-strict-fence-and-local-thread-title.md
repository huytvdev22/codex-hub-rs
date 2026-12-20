# 008 — Lỗi trích xuất mảnh SVG trên Gemini, lọt phản hồi thiếu transport fence, miss `thread_title` và `google.com/sorry` retry 5/5

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate / Adapter:** `adapter-gemini`, `hub-protocol`, `hub-core`, `hub-turn-engine`
- **Log đối chiếu:** `rp_26529da7`, `rp_b901a94f`, `rp_c4422aec`, `turn_37850d58`

## ⚡ TL;DR
- **Triệu chứng:** Phản hồi Gemini có nhiều codeblock SVG bị trích xuất thành mảnh ```` ```svg ```` cụt; câu ảo giác không bọc 4-backtick vẫn lọt `status: ok`; request nền sinh tiêu đề `codex_output_schema` của Codex Desktop bị bắn lên web lỗi `INVALID_JSON_SCHEMA_OUTPUT`; và `google.com/sorry` bị map `502` retryable khiến `codex-cli` retry `1/5 -> 5/5`.
- **Nguyên nhân gốc rễ:** `observer.rs` gộp chung nút Copy code & Copy footer rồi lấy phần tử cuối + `sleep(80ms)` cứng và không đối chiếu `dom-markdown`; `parser.rs` cho qua final answer khi `!has_transport_fence`; `thread_title.rs` thiếu pattern `codex_output_schema` / `provide a short title for a task`; `wait_for_composer` trả `HubError::Upstream` thay vì `SafeguardBlocked`.
- **Cách sửa:** Tách `GEMINI_CODE_COPY_BUTTON` / `GEMINI_FOOTER_COPY_BUTTON`, kiểm tra `singleCodeBlock && !hasSvgPreview`, poll clipboard `40ms/2.2s` và port `select_preferred_gemini_response`; siết `MISSING_TRANSPORT_FENCE` + `detect_reserved_control_markers` + salvage `ROOT_OPEN` trong `parser.rs`; thêm ví dụ 4-backtick `apply_patch` + `<step_note>` ở Turn 1 và `build_format_retry_prompt`; mở rộng `synthesize_local_thread_title` trả `{title, description}` cục bộ `0ms`; map `google.com/sorry` sang `SafeguardBlocked` (`retryable: false`); làm giàu Diagnostics & Turn Trace kèm script `inspect-diagnostics.mjs`.

## Chi tiết kỹ thuật
1. **Trích xuất Gemini (`crates/adapters/adapter-gemini/src/{selectors,observer}.rs`):**
   - Lọc nghiêm ngặt `isVisible` (`width > 0`, `height > 0`, `display !== 'none'`, `visibility !== 'hidden'`, `opacity !== '0'`).
   - Ưu tiên `footerCopyBtn` khi response có nhiều codeblock ngoài cùng hoặc có SVG preview widget.
   - Đọc đồng thời `dom-markdown` và `clipboard-copy`, ưu tiên `dom-markdown` nếu chỉ nó có đủ `<webResponse>...</webResponse>`.
2. **Parser nghiêm ngặt (`crates/hub-protocol/src/parser.rs`):**
   - Bắt buộc transport wrapper 4-backtick ```` ````markdown ... ```` ```` cho mọi final answer (thiếu -> `MISSING_TRANSPORT_FENCE` để engine retry).
   - Chặn toàn bộ reserved control marker trần (`<tool_call`, `<custom_tool_call`, `*** Begin Patch`, `*** Add File:`, `*** Update File:`, `*** Delete File:`, `<thought>`, `<webResponse>`).
   - Port salvage an toàn cho final answer có nested codeblock bị nuốt `</webResponse>`.
3. **Templates & Retry (`crates/hub-protocol/src/templates.rs`):**
   - Bổ sung `<step_note>` ngắn và mẫu 4-backtick `apply_patch` vào `build_unified_tool_protocol_with_catalog`.
   - Thêm `build_format_retry_prompt` hướng dẫn rõ theo từng `WebProtocolErrorCode`.
4. **`thread_title` & `SafeguardBlocked`:**
   - `CodexPayloadNormalizer` trích `structured_json_schema_name` & `structured_json_schema_properties`; `synthesize_local_thread_title` xử lý cục bộ `0ms` trả `{"title","description"}`.
   - `wait_for_composer` trả `HubError::SafeguardBlocked` (HTTP `400`, `retryable: false`) khi gặp `google.com/sorry` / CAPTCHA (tuyệt đối không tự bypass CAPTCHA).
5. **Diagnostics & Turn Trace (`telemetry.rs`, `engine.rs`, `inspect-diagnostics.mjs`):**
   - Ghi đầy đủ `extractionSource`, `hasEnvelope`, `totalMs`, `extractedResponse`, `conversationId` vào `response-parse.jsonl`.
   - Lưu `promptPreview`, `attempts`, `rawWebResponse`, `extractedResponse`, `status` vào `turn-traces/*.json` (có giới hạn dung lượng, không nhúng vào `performance.jsonl`).
   - Thêm `.agents/skills/codex-hub-e2e-qa/scripts/inspect-diagnostics.mjs` tra cứu nhanh log bằng Node.js.

## Kiểm định
- Golden cases mới trong `fixtures/protocol-golden.json`, unit test `select_preferred_gemini_response`, mock Chrome test 2 codeblock SVG + SVG preview + footer copy button, unit test `codex_output_schema`, unit test trace/diagnostics đầy đủ.
