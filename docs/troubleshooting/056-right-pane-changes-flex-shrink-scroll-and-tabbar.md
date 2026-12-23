# 056 — Lỗi Right Tab / View Changes không cuộn dọc, bóp bẹp diff card, đứt nền ngang & lệch badge sidebar

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `apps/hub-desktop` (`workspace.css`, `WorkspaceSidePane.tsx`, `AssistantChatTab.tsx`, `i18n.ts`)

## ⚡ TL;DR
- **Triệu chứng:** Khi mở `View changes` với nhiều tệp/nhiều dòng thay đổi (ví dụ `codex-hub-demo` có 4 tệp / `+2511` dòng), các diff card phía trên bị bóp bẹp thành vạch xám ~1px và không cuộn dọc được; diff dài bung hàng nghìn dòng cùng lúc, nền xanh/đỏ bị đứt khi cuộn ngang; thanh tab bar cắt khuất tab `Changes` active; badge số tệp ở Sidebar trái hiển thị lệch (`1` thay vì `4`).
- **Nguyên nhân gốc rễ:** `.ws-changes-list` thiếu `min-height: 0` còn `.ws-diff-card` thiếu `flex-shrink: 0` và đặt `overflow: hidden` (làm flexbox ép co card và phá `position: sticky`); `DiffBlock` render 100% số dòng cùng lúc mà `.ws-diff-line` không giãn theo `width: max-content`; `.ws-tabbar-scroll` không tự `scrollIntoView` tab active và không hỗ trợ wheel cuộn ngang; `setGitStats` không cập nhật ngược `dirtyCount` của project trong state `projects`.
- **Cách sửa:** Bổ sung `flex-shrink: 0` cho `.ws-diff-card`, `min-height: 0` + `overflow-x: hidden` cho `.ws-changes-list`, bỏ `overflow: hidden` trên card và gắn `position: sticky; top: 0` cho `.ws-diff-card-head`; thêm wrapper `.ws-diff-lines` (`min-width: 100%; width: max-content`) để phủ nền khi cuộn ngang; mặc định thu gọn thông minh khi `>2` tệp hoặc `>250` dòng kèm nút **Mở/Thu gọn tất cả** và giới hạn preview `400` dòng mỗi tệp (**Hiện toàn bộ / Mở tệp gốc**); tự `scrollIntoView` tab active + wheel cuộn ngang trên `.ws-tabbar-scroll`; đồng bộ `dirtyCount` project qua `syncActiveProjectGitStats`.

## Kiểm tra lại trên ứng dụng
- Mở `codex-hub-demo` (hoặc repo có ≥ 4 tệp thay đổi / `+2500` dòng), bấm `View changes`:
  - Thanh tab bar tự cuộn tới tab `Changes`, có thể dùng con lăn chuột để cuộn ngang thanh tab.
  - Danh sách hiển thị đủ cả 4 card, mặc định thu gọn gọn gàng, bấm **Mở tất cả** rồi cuộn dọc mượt, không bị bóp bẹp card nào.
  - Tiêu đề tệp dính ở đỉnh khi cuộn qua diff dài, nền xanh/đỏ phủ kín khi cuộn ngang, tệp > 400 dòng hiện thanh **Đang hiện 400/N dòng** kèm nút **Hiện toàn bộ** / **Mở tệp gốc**.
  - Badge số tệp thay đổi bên Sidebar trái khớp 100% với số lượng trong tab `Changes`.
