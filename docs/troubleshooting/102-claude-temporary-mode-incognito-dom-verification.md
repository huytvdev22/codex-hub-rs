# 102 — Claude `temporary_mode` rớt khỏi Incognito và lưu vào `Recents`

> ⚡ **TL;DR**
> - **Triệu chứng:** Khi tắt `useSavedChats` (`false`), một số lượt Claude vẫn không có thanh đen `Incognito` và bị lưu vào sidebar `Recents` (vd `Mã kiểm thử TEMP_CLD_519`).
> - **Nguyên nhân gốc rễ:** `temporary_mode.rs` của Claude trước đó chỉ điều hướng `/new?incognito=true` mà **không kiểm chứng DOM** đã thực sự vào chế độ Incognito hay chưa (cũng không có fallback bấm nút `Use incognito` như Gemini).
> - **Cách sửa:** Khảo sát DOM thật trên `claude.ai/new` (`button[aria-label="Use incognito"]`, `button[aria-label="Exit incognito"]`, `aria-label="Incognito chat..."`, chuỗi `You’re incognito` dùng dấu nháy cong U+2019), thêm `ensure_claude_incognito_active` tự xác minh → click fallback → navigate fallback trước khi gắn nonce.

**Trạng thái:** ⏳ Chờ User Test & Confirm

## Chi tiết thay đổi
- `crates/adapters/adapter-claude/src/temporary_mode.rs`:
  - Thêm `is_claude_incognito_dom_text` (chuẩn hóa `\u{2019}` → `'`) và unit test `detects_claude_incognito_dom_markers`.
  - Thêm `ensure_claude_incognito_active`: poll xác minh `Exit incognito` / composer `Incognito chat` / banner text; nếu chưa bật thì tự bấm `Use incognito` (fallback `.click()` JS), nếu vẫn chưa bật thì navigate lại `/new?incognito=true` 1 lần và log `tracing::info!`/`warn!`.
  - Yêu cầu `probe.incognito_active` trong `is_clean_fresh_incognito`.
