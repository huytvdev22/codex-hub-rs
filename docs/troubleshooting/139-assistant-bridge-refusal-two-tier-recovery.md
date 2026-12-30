# 139 — Từ chối thẻ cầu nối `[[CALL]]`/`[[RESP]]` lặp lại do kẹt phiên web nhiễm độc (`MISSING_RESPONSE_ENVELOPE`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate:** `hub-protocol`, `hub-browser-host`, `hub-turn-engine`

## ⚡ TL;DR
- **Triệu chứng:** Trên phiên Assistant mới (`assistant:desk_0e59dd837e21`), Gemini đột nhiên từ chối xuất thẻ `[[CALL]]`/`[[PATCH]]`/`[[RESP]]` dù chính profile `huytv8895` vừa chạy thành công cùng yêu cầu 3 phút trước; câu nhắc in-place khiến model cố thủ hơn và các lượt sau vẫn đâm vào đúng phiên web hỏng.
- **Nguyên nhân gốc rễ:** (1) `is_bridge_capability_refusal` chưa nhận diện các cụm từ chối xuất thẻ giao thức (`"không thể giả lập"`, `"không thể phát hành"`, `"không xuất"` + `[[CALL]]`/`[[RESP]]`/`"thẻ cầu nối"`); (2) nhánh xử lý trong `engine.rs` chỉ nudge 1 lần ngay trên cùng phiên web nhiễm độc mà không mở phiên sạch, cũng không có fallback sang profile khác không phạt; (3) nhánh thoát lỗi/trả `FinalAnswer` vẫn giữ nguyên `remote_conversation_id` bị nhiễm độc.
- **Cách sửa:** Mở rộng `is_bridge_capability_refusal` (EN/VI) cho các mẫu từ chối thẻ cầu nối, thêm `ProfileFailoverCoordinator::pick_alternate_profile_without_penalty` (không ghi cooldown/`SignedOut`), triển khai phục hồi 2 tầng trong `engine.rs` (Nấc 0 nudge in-place → Tầng 1 mở phiên web sạch trên cùng profile + dựng lại Turn 1 → Tầng 2 failover 1 lần sang profile dự phòng không phạt), và xóa sạch `remote_conversation_id` bị nhiễm độc nếu vẫn từ chối.

## Chi tiết thay đổi
1. **`crates/hub-protocol/src/canned_refusal.rs`:** Bổ sung tiền tố phủ nhận xuất thẻ giao thức (VI/EN) và `BRIDGE_TAG_TARGETS` (`[[call]]`, `[[patch]]`, `[[resp]]`, `thẻ cầu nối`, `thẻ điều khiển`, `thẻ giao thức`, ...), kèm unit test `detects_bridge_protocol_tag_refusals_in_vi_and_en`.
2. **`crates/hub-browser-host/src/failover.rs`:** Thêm `pick_alternate_profile_without_penalty` (+ unit test `picks_alternate_profile_without_penalizing_current`).
3. **`crates/hub-turn-engine/src/engine.rs`:**
   - Triển khai thang leo thống nhất cho cả nhánh `FinalAnswer` lẫn `ProtocolError` (Nấc 0 nudge → Tầng 1 reload phiên sạch + `resend_docs_next` + backoff Gemini → Tầng 2 failover tối đa 1 lần không phạt khi không ghim `explicit_profile_id`).
   - Không lưu (và chủ động `clear_remote_conversation_id`) khi thoát turn với phản hồi từ chối cầu nối hoặc `CannedRefusal`.
   - Thêm 2 unit tests: `assistant_bridge_refusal_tier1_reloads_fresh_session_after_nudge_fails` và `assistant_bridge_refusal_tier2_failovers_without_penalty_and_clears_poisoned_conv`.
