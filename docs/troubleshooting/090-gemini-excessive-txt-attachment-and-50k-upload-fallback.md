# 090 — Gemini tự đính kèm `prompt-content.txt` tràn lan & lỗi `0 tệp được nhận` / `32,001` (`rp_f1f30fd6`, `rp_35a73fdb`)

> ⚡ **TL;DR**
> - **Triệu chứng**: Hầu hết các request Turn 1 đều bị đính kèm `prompt-content.txt`; riêng lượt tool-result lớn (`50,768` ký tự ở `rp_f1f30fd6`, `63,870` ký tự ở `rp_35a73fdb`) lỗi `độ dài thực 32001` hoặc `0 tệp được nhận` trong `48ms`.
> - **Nguyên nhân gốc rễ**: (1) Ngưỡng `089` quá thấp (`10_000` ký tự) khiến mọi Turn 1 (`14k–22k`) bị ép đính kèm file; (2) `attach_via_data_transfer` đọc `input.files.length` **sau** `dispatchEvent('change')` trong khi Gemini SPA đọc xong và reset `input.value = ''` đồng bộ ngay trong handler nên trả giả `0`; (3) `wait_for_upload_settlement` không so sánh `previewCount > previewsBefore` khi gắn lặp trên cùng cuộc hội thoại.
> - **Cách sửa**: Nâng ngưỡng tự đính kèm lên `28_000` (`30_000` chunk đơn WebView), chụp `assignedCount` **trước** `dispatchEvent('change')` và chọn input connected cuối cùng, thêm `attach_required_document` (không nuốt lỗi) + fallback `GEMINI_ANY_FILE_INPUT`, và so sánh `previewCount > previewsBefore` kèm retry mở `Upload & tools` 1 lần nếu input cũ stale.

- **Trạng thái**: ⏳ Chờ User Test & Confirm
- **Phạm vi**: `crates/adapters/adapter-gemini/src/lib.rs`, `crates/adapters/adapter-gemini/src/attachments.rs`, `crates/adapters/adapter-gemini/src/selectors.rs`, `crates/hub-cdp/src/files.rs`, `crates/hub-cdp/src/human.rs`

## Chi tiết kỹ thuật
1. **Ngưỡng hợp lý (`adapter-gemini/src/lib.rs`, `hub-cdp/src/human.rs`)**:
   - Nâng `GEMINI_LONG_PROMPT_ATTACH_THRESHOLD_CHARS` từ `10_000` → **`28_000`** để mọi lượt Turn 1 và tool-result thông thường đi thẳng bằng text (`timeToSubmitMs ~400–600ms`).
   - Nâng ngưỡng gửi nguyên khối 1 chunk trên Native WebView từ `24_000` → **`30_000`**.
2. **Sửa lỗi `0 tệp được nhận` (`hub-cdp/src/files.rs`)**:
   - Chọn phần tử cuối cùng đang connected trong `document.querySelectorAll(sel)`.
   - Reset `try { input.value = ''; } catch {}`, gán `input.files = dt.files`, **chụp `const assignedCount = input.files ? input.files.length : 0;`** **trước** khi bắn `input`/`change`, rồi trả về `assignedCount`.
3. **Đếm preview mới & retry mount input tươi (`adapter-gemini/src/attachments.rs`, `selectors.rs`)**:
   - Thêm fallback `GEMINI_ANY_FILE_INPUT = "input[type=\"file\"]:not([disabled])"`.
   - Thêm `attach_required_document` không nuốt lỗi; khi `prompt_chars > GEMINI_COMPOSER_HARD_LIMIT_CHARS (31_000)` mà upload thất bại, trả lỗi tường minh.
   - Đếm `previewCount` trước khi gắn (`previews_before`); nếu gắn vào input có sẵn (`!opened_menu`) mà sau 2.5s không thấy `previewCount > previews_before`, chủ động bấm `GEMINI_UPLOAD_AND_TOOLS_BUTTON` mount lại input tươi rồi gắn lại đúng 1 lần.

## Kiểm chứng
- Unit test `data_transfer_js_captures_assigned_count_before_change_event` (`hub-cdp`).
- Unit test `long_prompt_attach_threshold_avoids_attaching_normal_turns` (`adapter-gemini`).
- Kiểm tra toàn bộ `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release`.
- Kiểm thử thực chiến E2E trên project `6.sync-photo` (`gemini/helium`, `reasoningEffort: high`) với đúng prompt `# PLAN TRIỂN KHAI` (`17,612` ký tự) + đọc 8 file mã nguồn (`> 50k` ký tự) và 1 lượt ngắn tiếp nối (`< 28k`).
