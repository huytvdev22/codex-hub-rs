# 141 — Thiếu nút Thu gọn & cắt bớt hội thoại Project do giới hạn `limit: 100`/`200`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-assistant` / `hub-api` / `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Dự án đã bấm `Xem thêm` (vd `X-collections` 14/14 dòng) không có nút `Thu gọn`, còn các dự án cũ hơn (`dailypodcast`, `codex-hub-rs`, `codex-hub-demo`, `6.sync-photo`) bị rớt mất hội thoại cũ và mất luôn nút `Xem thêm`.
- **Nguyên nhân gốc rễ:** Frontend chỉ render nút khi `!showAll` và không reset `showAllProjThreads` khi thu gọn thư mục; đồng thời API/store chặn cứng danh sách hội thoại toàn cục ở `limit: 100` (FE/lib) và `200` (store/workspace_routes/ecosystem_routes).
- **Cách sửa:** Thêm nút `Thu gọn` (`ws.showLess`) kèm `key` riêng và reset `showAllProjThreads` khi thu gọn project/tất cả; nâng trần `list_threads` lên `2000` (FTS `LIMIT 500`), mặc định API `500` và FE `limit: 1000`.

## Chi tiết thay đổi
- `crates/hub-assistant/src/store.rs`: `limit.clamp(1, 2000)`, FTS `LIMIT 500`, thêm unit test `list_threads_supports_more_than_200_threads`.
- `crates/hub-assistant/src/lib.rs`: `AssistantService::list_threads` dùng `limit = 2000`.
- `crates/hub-api/src/ecosystem_routes.rs`: `admin_assistant_threads` mặc định `500`, trần `2000`.
- `crates/hub-api/src/workspace_routes.rs`: đếm `threadCount` project với `limit = 2000`.
- `apps/hub-desktop/src/lib/i18n.ts`: thêm `ws.showLess` (`Thu gọn` / `Show less`).
- `apps/hub-desktop/src/components/AssistantChatTab.tsx`: gọi `limit: 1000`, thêm nút `Thu gọn` (`key="show-less"`), reset `showAllProjThreads` khi thu gọn project hoặc bấm `Thu gọn tất cả project`.
