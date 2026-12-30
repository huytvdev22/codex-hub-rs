# 140 — Kẹt menu Tools React Base UI (`inert`) trên WebView ẩn khi tạo ảnh Gemini và thiếu failover tạo ảnh

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Ngày ghi nhận:** 2026-12-30  
> **Phạm vi:** `apps/hub-desktop/src-tauri`, `crates/adapters/adapter-gemini`, `crates/hub-turn-engine`

## ⚡ TL;DR
- **Triệu chứng:** Khi tạo ảnh qua Gemini trên `profile=huytvdev26` ở chế độ ẩn (`headless-new`, `assistant:desk_a27044b49755`, trace `desk_bfd09c2c7a59438781cfd47e63209b29`), adapter bật được chip `Create images` nhưng báo `clickAttempted=false, sendSource=none` (`nearbyButtons` chỉ có `Dictate/mic`, không thấy nút Send); trong khi mở `headed` lại chạy thành công 2K `8.89 MB`.
- **Nguyên nhân gốc rễ:** Trên macOS `WKWebView` ẩn (`headless-new`), CoreAnimation đóng băng các CSS transition/animation khiến `element.getAnimations().map(a => a.finished)` của React Base UI không bao giờ resolve — `<div role="menu" 240x249>` kẹt không unmount portal và giữ nguyên `[inert]` trên app root; đồng thời `Document.prototype.hasFocus()` trả `false` trên cửa sổ ẩn, `TauriWebviewPage::click_at` thiếu `[role="menuitemcheckbox"]`, còn `WebTurnEngine::generate_image` không failover khi `Upstream` và trả tab kẹt về pool với `dirty = false`.
- **Cách sửa:** Bổ sung `flush_menu_exit_animations` (ép `anim.finish()`/`cancel()` + bắn `transitionend`/`animationend` trước và sau mỗi tầng đóng menu) cùng thu hẹp tầng 3 chỉ bấm trigger `GEMINI_UPLOAD_AND_TOOLS_BUTTON[aria-expanded="true"]` trong `image.rs`; patch `Document.prototype.hasFocus()` khi `isNativelyHidden()` + thêm `[role="menuitemcheckbox"]`, `pointerType: 'mouse'`, `composed: true` vào `click_at` trong `webview_host.rs`; giải phóng surface với `dirty = true` và failover sang profile khả dụng khác (không phạt oan profile) trong `engine.rs`.

## Chi tiết kỹ thuật
- [webview_host.rs](../../apps/hub-desktop/src-tauri/src/webview_host.rs):
  - `WEBVIEW_BG_KEEPALIVE_INIT_SCRIPT`: patch `Document.prototype.hasFocus()` trả `true` khi `isNativelyHidden()`.
  - `TauriWebviewPage::click_at` & `build_webview_insert_text_js`: thêm `[role="menuitemcheckbox"]`, `composed: true`, `pointerType: 'mouse'` và chủ động bắn `FocusEvent('focus')` + `FocusEvent('focusin')` để React Lexical nhận diện focus trên `WKWebView` ẩn.
- [image.rs](../../crates/adapters/adapter-gemini/src/image.rs):
  - `flush_menu_exit_animations`: hoàn tất/hủy animation đóng menu (`[role="menu"]`, `[data-base-ui-portal]`, `[data-ending-style]`, `[data-closed]`) và bắn `TransitionEvent('transitionend')` / `AnimationEvent('animationend')` để ép Base UI unmount portal trên cửa sổ ẩn.
  - `clear_stale_inert_if_no_menu`: gỡ thuộc tính `[inert]` sót trên chuỗi tổ tiên của composer khi không còn `[role="menu"]` / `[role="dialog"]`.
  - `dismiss_open_menu_overlay_if_any`: gọi `flush_menu_exit_animations` ngay đầu hàm, sau `Escape`, sau outside `pointerdown` ngoài bounding rect menu, và sau khi toggle lại đúng trigger `GEMINI_UPLOAD_AND_TOOLS_BUTTON[aria-expanded="true"]`; bổ sung log `dataOpen`, `dataClosed`, `dataEnding`, `animCount` vào `menu_still_open_diag`.
  - `reinsert_prompt_via_paste_event` & `submit_image_prompt`: bắn `FocusEvent('focus'/'focusin')`, ưu tiên `pasteHandled`, log diagnostic `inertOnComp`/`activeIsComp`/`compTag`/`hasLexical`, và bổ sung `Enter` fallback an toàn (`enter-no-send-btn`) sau khi `reinsert` + `wake` khi `!menu_open`.
  - `classify_image_text_error`: nhận diện thêm lỗi tạm EN/VI của Gemini (`"encountering an error"`, `"something went wrong"`, `"can i try something else"`, `"đã xảy ra lỗi"`, `"gặp sự cố"`...) trả `HubError::Upstream` để fail-fast và failover thay vì treo `180s`.
- [engine.rs](../../crates/hub-turn-engine/src/engine.rs):
  - Thêm `is_retryable_image_failover_error` (`Upstream` / `BrowserIdleTimeout`).
  - `generate_image`: giải phóng surface với `dirty = true` khi lỗi submit/UI/timeout và failover qua `resolve_initial_profile_excluding` mà không phạt `quota`/`auth`.
  - Bổ sung unit test `generate_image_fails_over_on_upstream_submit_error_and_respects_disabled_flag`.
