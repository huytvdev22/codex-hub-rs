# 117 — Popover chọn Model bị nằm sau danh sách mention `$` và chưa tự đóng palette gợi ý

> **⚡ TL;DR**
> - **Triệu chứng:** Khi đang mở danh sách mention skill (`$`), tệp/chat (`@`) hoặc lệnh (`/`) rồi bấm mở nút chọn Model (hoặc popover khác trên composer), popover bị nằm sau palette gợi ý và palette không tự đóng (Trello `#41`).
> - **Nguyên nhân gốc rễ:** `.chat-composer-card` tạo stacking context `z-index: 2` bọc `.picker-popover` (`z-index: 60`), thấp hơn `.skill-mention-palette`/`.cmd-palette` (`z-index: 70`) nằm ngoài `.chat-composer-stack`; đồng thời `AssistantChatTab.tsx` không đóng/ẩn 3 palette gợi ý khi `activePopover !== null`.
> - **Cách sửa:** Thêm `useEffect` tự đóng `slash`/`skillMention`/`contextMention` khi mở bất kỳ `activePopover` nào, chặn render 3 palette khi `activePopover !== null`, tự đóng `activePopover` khi user gõ lại trong `textarea`, và nâng `.picker-popover` lên `z-index: 80` (`.picker-thinking-submenu` lên `85`).

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Thành phần:** `apps/hub-desktop/src/components/AssistantChatTab.tsx`, `apps/hub-desktop/src/styles/components.css`
- **Tham chiếu:** Trello `#41` (https://trello.com/c/OqkPxSwp)

## Bổ sung kỹ thuật
- Giữ nguyên `z-index: 2` trên `.chat-composer-card` trong `chat.css` để không ảnh hưởng hiệu ứng xếp lớp với `.chat-project-context-bar` (`margin: 0 18px -14px`).
- Tương thích với `insertTriggerIntoComposer` từ menu `+` vì hàm này gọi `setActivePopover(null)` trước khi mở lại cờ `*Dismissed` của trigger tương ứng.

## Kiểm thử thực tế (`cua-driver`, bản release `v1.8.14`)
- **Light Mode:** Gõ `$` mở `SkillMentionPalette` → bấm `Gemini Web - Auto` → palette tự đóng ngay, `ModelThinkingPicker` hiển thị rõ phía trước; đóng Model picker thì palette không tự bật lại.
- **Dark Mode:** Lặp lại `$` → `Gemini Web - Auto` (PASS) và `@` → nút `+` `Thêm ngữ cảnh` (PASS); xóa ký tự trong ô nhập khi menu `+` đang mở thì menu tự đóng và giao diện sạch sẽ.
- Đã khôi phục giao diện về Light Mode sau khi kiểm thử.
