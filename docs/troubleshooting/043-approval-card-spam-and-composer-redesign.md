# 043 — Spam thẻ `Safety mode (/approval)` & Thiết kế lại ô chat

## ⚡ TL;DR
- **Triệu chứng**: Bấm nút `Full access` / `Safe` trên góc phải header Chat nhiều lần sinh hàng loạt thẻ `Safety mode (/approval)` trùng lặp đẩy trôi hội thoại; ô chat nhiều khung pill nặng nề và dư dòng hint bên dưới.
- **Nguyên nhân gốc rễ**: Nút header gọi `/approval` → `pushLocalCard` luôn append phần tử mới vào `localCards` mà không dedupe theo loại (`kind`), đồng thời không có popover chuyển chế độ trực tiếp tại ô chat.
- **Cách sửa**: Thêm `kind` và replace-in-place trong `pushLocalCard` (+ tự gỡ thẻ `approval` sau khi đổi chế độ), bỏ nút trùng trên header, gộp `ModelThinkingPicker` thành 1 nút ghost + popover 2 tầng, thiết kế lại composer 1 hàng Trái (`+`, Model/Thinking) – Phải (`Safe`/`Full access`, Gửi/Dừng) và bỏ dòng hint thừa.

## Trạng thái
⏳ Chờ User Test & Confirm

## Chi tiết thay đổi
1. **`AssistantChatTab.tsx`**:
   - Mở rộng `LocalSystemCard` thêm `kind?: string`; `pushLocalCard` thay thế thẻ cũ cùng `kind` (`status`, `limits`, `mcp`, `approval`, `menu`, `help`).
   - Tách callback dùng chung `handleChangeSafetyMode(nextFull)` gọi `hubApi.getAssistant()` → `hubApi.saveAssistant(...)` → `onRefreshConfig?.()` và tự gỡ thẻ `kind === "approval"`.
   - Gỡ `chat-safety-pill` trùng khỏi header Chat và gỡ `.chat-composer-hint`.
   - Đổi `textarea` sang tự co giãn chiều cao (`36px–180px`) với `useLayoutEffect`.
   - Gom Đính kèm ảnh + Skills vào popover nút `+` (có badge số lượng skill đang chọn) và chuyển `Safe` / `Full access` thành popover ghost bên phải toolbar.
2. **`ModelThinkingPicker.tsx`**:
   - Gộp 2 pill `Model` + `Thinking` thành 1 nút ghost duy nhất (ẩn nhãn `Mặc định` khi để default để tối giản).
   - Popover 2 tầng hợp nhất: dải 5 nút segmented pill cho Thinking ở tầng trên, ô tìm kiếm và danh sách Model gom nhóm ở tầng dưới.
3. **`chat.css` / `components.css` / `workspace.css` / `i18n.ts`**:
   - Tinh chỉnh composer 16px, bỏ `border-top` thô trong toolbar, giữ 1 hàng `flex-wrap: nowrap` cả khi mở 3 cột Side Pane.
   - Bổ sung key i18n VI/EN cho menu `+` và menu `Safety mode`.
