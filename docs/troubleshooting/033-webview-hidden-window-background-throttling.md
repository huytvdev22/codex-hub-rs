# 033 — Cửa sổ Native WebView ẩn bị macOS WebKit đóng băng (`Đang sinh` treo đến khi mở Show Browser)

> **Trạng thái:** ✅ Đã Confirm  
> **Phạm vi:** `apps/hub-desktop/src-tauri/src/webview_host.rs`

## ⚡ TL;DR
- **Triệu chứng:** Khi `showBrowserDuringTurns = false` trên engine Native WebView, lượt chat Gemini kẹt ở pha `Đang sinh` (`77s–224s`) và ngay khi bấm **Show Browser** mở cửa sổ WebView thì lập tức hiện đủ câu trả lời và trích xuất thành công.
- **Nguyên nhân gốc rễ:** Khi cửa sổ `WKWebView` chạy ẩn (`visible(false)` / `hide()`), macOS WebKit mặc định áp dụng `WKInactiveSchedulingPolicy` (`Throttle`/`Suspend`), đặt `document.visibilityState = 'hidden'` và đóng băng `requestAnimationFrame` khiến UI streaming của Gemini Web không xả chunk ra DOM.
- **Cách sửa:** Bật `.background_throttling(BackgroundThrottlingPolicy::Disabled)` trên `WebviewWindowBuilder` và gắn `WEBVIEW_BG_KEEPALIVE_INIT_SCRIPT` cho các cửa sổ worker (`hide_on_close = true`) để giữ `hidden = false` / `visibilityState = 'visible'`, chặn `visibilitychange` khi ẩn thật, giả lập `requestAnimationFrame` bằng `setTimeout(..., 16)` và giữ pending WebLock.

## Chi tiết kiểm chứng
- Đã kiểm tra trên `wry 0.58.2` rằng `BackgroundThrottlingPolicy::Disabled` ánh xạ trực tiếp sang `WKPreferences.inactiveSchedulingPolicy = WKInactiveSchedulingPolicy::None` trên macOS 14+.
- Khi cửa sổ hiển thị thật (`!isNativelyHidden()`), wrapper gọi thẳng `origRaf` / `origCaf` gốc; khi ẩn, dùng `fakeId` âm tách biệt để `cancelAnimationFrame` dọn đúng `clearTimeout`.
