# `032` — AI Studio chốt sớm `Thinking…` (`MISSING_TRANSPORT_FENCE`) & lỗi paste prompt dài trên Claude WebView

## ⚡ TL;DR
- **Triệu chứng:** Google AI Studio bị chốt sớm chỉ sau ~4s với nội dung `"Thinking…\n\nmore_vert\n\n10:31 PM·1.1s"` báo lỗi `MISSING_TRANSPORT_FENCE` (và tự bơm prompt format-retry ngay khi AI Studio chưa trả lời xong); ngoài ra `Claude` trên `WKWebView` có 1 lượt lỗi độ dài sau khi nhập prompt dài (`innerTextLen=1 / expected=6294`).
- **Nguyên nhân gốc rễ:** (1) `adapter-ai-studio` thiếu kiểm tra `ms-chat-loading-indicator`, `AI_STUDIO_LIVE_STATUS` (`running`), text `"Thinking…"` và lọc sai `baseline_count` lẫn `noise` (`.author-label`, menu `more_vert`), lại chỉ kiểm tra `button[aria-label*="Stop" i]` vốn không khớp nút Run/Stop thật (`ctrl-enter-submits`), đồng thời chưa tách `<ms-code-block>` đơn nên có thể mất fence 4-backtick; (2) `TauriWebviewPage::insert_text` cho `contenteditable` chưa fallback sang `ClipboardEvent('paste')` khi `execCommand('insertText')` bị ProseMirror bỏ qua.
- **Cách sửa:** Nâng cấp `poll_js` trong `adapter-ai-studio` theo chuẩn `AiStudioDomObserver` (lọc `baseline_count` trừ `thought-panel`, check `isStopVisible` + `isLiveRunning` + `hasLoading` + `isThinkingOnly`, lọc noise trước khi đo độ dài, giữ sống `last_activity` theo `thoughtLen`, bắt `detectedWebError` và bọc lại 4-backtick khi trích `<ms-code-block>` đơn chứa `<webResponse>`); đồng thời bổ sung fallback `ClipboardEvent('paste')` kèm kiểm tra độ dài trong `TauriWebviewPage::insert_text`.

- **Trạng thái:** ✅ Đã Confirm
- **Phạm vi ảnh hưởng:** `adapter-ai-studio`, `apps/hub-desktop/src-tauri`
