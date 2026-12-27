# 109 — Tạo New Chat ở chế độ tạm thời bị gửi tiếp vào phiên tạm trước đó

> ⚡ **TL;DR**
> - **Triệu chứng:** Khi tắt `use_saved_chats` (`false`), vào Project bấm New Chat và gửi tin nhắn đầu tiên (`"rất vui"`) lại gửi tiếp vào cửa sổ tạm thời cũ (Claude Incognito, và tiềm ẩn y hệt trên ChatGPT Temporary / Gemini Temporary).
> - **Nguyên nhân gốc rễ:** Ở chế độ tạm thời URL không đổi sang permalink (`/new?incognito=true`, `/?temporary-chat=true`, `/app`), nên `navigate()` cùng URL trên cả CDP lẫn `WKWebView` đánh giá `document.readyState !== 'loading'` trả `"complete"` ngay trên **DOM cũ** (chưa tải lại xong); 3 `temporary_mode.rs` cũng thiếu hậu kiểm DOM sạch sau điều hướng nên ghi đè `window.__codexHubEphemeralNonce` mới lên phiên cũ.
> - **Cách sửa:** Bổ sung bộ sentinel chuyển trang (`window.__codexHubNavToken` + tắt `onbeforeunload` + `Page.reload` / `win.reload()` khi same-URL + fallback sau `3.5s`) dùng chung cho `CdpPageSession::navigate` và `TauriWebviewPage::navigate`; đồng thời hậu kiểm DOM sạch (`is_dirty()`), chủ động bấm `Exit incognito` trên Claude, hard clean reset 1 lần và fail-closed trên cả 3 `temporary_mode.rs`.

**Trạng thái:** ⏳ Chờ User Test & Confirm

## Chi tiết thay đổi
- **`crates/hub-cdp/src/session.rs` & `lib.rs`:**
  - Thêm `NAV_SENTINEL_JS_VAR`, `generate_nav_sentinel_token`, `is_same_document_hash_navigation`, `urls_match_for_reload`, `build_nav_sentinel_script`, `build_nav_ready_expr` (kèm unit test).
  - Nâng cấp `CdpPageSession::navigate`: gắn sentinel trước khi điều hướng, dùng `Page.reload({ ignoreCache: true })` khi same-URL, chỉ trả `Ok(())` khi sentinel cũ đã biến mất, fallback JS sau `3.5s` nếu kẹt.
- **`apps/hub-desktop/src-tauri/src/webview_host.rs`:**
  - Nâng cấp `TauriWebviewPage::navigate` dùng chung bộ sentinel từ `hub_cdp`, gọi `win.reload()` khi same-URL (fallback `win.navigate`), chặn trả `Ok(())` sớm khi `wait_initial_load` hết hạn trên DOM cũ.
- **`crates/adapters/adapter-claude/src/temporary_mode.rs`:**
  - Mở rộng `probe_temp_dom` đếm thêm `turn_group_count` (`[aria-label^="Message " i]`, `[data-testid^="conversation-turn"]`) và helper `is_dirty()`.
  - Thêm `click_exit_incognito_if_present`; hậu kiểm DOM sau điều hướng, nếu còn bẩn thì exit → `/new` → bật lại Incognito 1 lần → fail-closed nếu vẫn còn tin nhắn cũ.
- **`crates/adapters/adapter-chatgpt/src/temporary_mode.rs`:**
  - Thêm `is_dirty()` và hậu kiểm DOM sau điều hướng; nếu còn bẩn thì qua trang chủ không query param → `/?temporary-chat=true` → fail-closed nếu vẫn còn tin nhắn cũ.
- **`crates/adapters/adapter-gemini/src/temporary_mode.rs`:**
  - Mở rộng `probe_temp_dom` đếm thêm `user_count` (`user-query, .user-query-container, [data-test-id="user-query"]`), thêm `is_dirty()` và hậu kiểm DOM; nếu còn bẩn thì qua `about:blank` → `home_url` → bật lại Temporary Chat → fail-closed nếu vẫn còn tin nhắn cũ.
