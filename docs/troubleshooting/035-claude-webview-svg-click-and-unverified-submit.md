# 035 — Claude trên Native WebView đã dán prompt nhưng không bấm gửi (`<svg>` click miss & unverified submit)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `apps/hub-desktop/src-tauri/src/webview_host.rs`, `crates/adapters/adapter-claude/src/{lib.rs,selectors.rs}`

## ⚡ TL;DR
- **Triệu chứng:** Trên Claude WebView, lượt tiếp theo đã dán đầy đủ prompt vào ô chat và nút Send màu cam đã sáng, nhưng không gửi được và bị kẹt chờ phản hồi.
- **Nguyên nhân gốc rễ:** `TauriWebviewPage::click_at(x, y)` gọi thẳng `document.elementFromPoint(x, y)` nên khi rơi trúng `<svg>`/`<path>` trong nút gửi (không có `.click()`) thì React `onClick` không chạy; đồng thời `adapter-claude` submit fire-and-forget không kiểm chứng composer đã trống hoặc đã bắt đầu stream.
- **Cách sửa:** Trong `webview_host.rs`, leo `closest('button, a, [role="button"], ...')` trước khi click, bỏ qua phần tử disabled, gửi `button: 0` và bổ sung `keyCode`/`which` cho `press_key`; trong `adapter-claude`, bổ sung `submit_claude_prompt_verified` kiểm chứng qua composer/Stop/streaming/message count và fallback `btn.click()` + `Enter` thay vì treo 180s.
