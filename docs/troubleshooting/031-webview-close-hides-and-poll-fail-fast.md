# `031` — Bấm nút đỏ `(X)` trên Native WebView làm hủy phiên & vòng poll nuốt lỗi suốt 180s

## ⚡ TL;DR
- **Triệu chứng:** Khi người dùng đóng cửa sổ WebView phụ (`wv-*`) lúc ChatGPT đang trả lời, lượt đó treo suốt 180s ở chữ `Thinking` (`ChatGPT ngừng cập nhật quá thời gian chờ`) và Dashboard báo `0 tab`, dù trên thực tế câu trả lời vẫn sinh xong ở phiên mới sau đó.
- **Nguyên nhân gốc rễ:** `TauriWebviewHost::create_window` chưa chặn `WindowEvent::CloseRequested` nên nút `(X)` hủy luôn `WebviewWindow` (`Destroyed`) và turn tự mở WebView còn cướp focus; đồng thời vòng poll của 5 adapter (`chatgpt`, `claude`, `ai-studio`, `duck-ai`, `m365`) gọi `.eval_value(...).await.unwrap_or(Value::Null)` làm nuốt sạch lỗi khi cửa sổ bị đóng.
- **Cách sửa:** Chặn `CloseRequested` trên cửa sổ turn (`hide_on_close = true`) để `prevent_close()` + `hide()` xuống nền và đồng bộ `window_modes = HeadlessNew` + `prefer_headed = false` (dùng `win.destroy()` khi thu hồi thật); đặt `focused = false` khi `acquire_surface` mở WebView; và bổ sung kiểm tra `session.is_closed()` + `consecutive_eval_errors >= 3` fail-fast trong vòng poll của cả 5 adapter.

- **Trạng thái:** ✅ Đã Confirm
- **Phạm vi ảnh hưởng:** `apps/hub-desktop/src-tauri`, `adapter-chatgpt`, `adapter-claude`, `adapter-ai-studio`, `adapter-duck-ai`, `adapter-m365`
