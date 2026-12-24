# 087 — Sửa menu chuột phải Project (#34), lỗi Fetch Models M365 Copilot (#35) và cảnh báo giả cooldown trên Dashboard (#36)

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Trello:** Card `#34`, `#35`, `#36`
> **Phạm vi:** `adapter-m365`, `hub-turn-engine`, `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** (1) Menu chuột phải Project/Files bị bung submenu inline hoặc thiếu menu chuột phải trên danh sách Project ở sidebar; (2) Bấm `Fetch Models` trên profile M365 Copilot báo `Chưa đăng nhập m365-copilot (profile: none)` dù đã đăng nhập; (3) Dashboard cảnh báo vàng `đã chạm giới hạn quota / cooldown` trong khi tab Usage hiển thị `ok` (93–100% left).
- **Nguyên nhân gốc rễ:** (1) `FileContextMenu.tsx` dùng sai tên class CSS (`thread-ctx-sub`/`is-left` thay vì `thread-ctx-submenu`/`flip-left`) và chưa render qua `createPortal(..., document.body)`, sidebar `.chat-project-row` chưa có `onContextMenu`; (2) `api.ts` gửi `profile_id` trong khi `RefreshTargetRequest` gắn `#[serde(rename_all = "camelCase")]` nên bị deserialize thành `None`, đồng thời `M365CopilotAdapter::discover_models` chưa kiểm tra phiên thực tế và `refresh_models` chưa đồng bộ `SignedIn` / `clear_auth_signed_out`; (3) `resolve_effective_profile_status` đánh dấu `is_exhausted = true` chỉ vì `reset_at_ms > now_ms` (dù `LimitStatus::Ok` cũng luôn có mốc reset chu kỳ kế tiếp) và `refresh_limits_with_options(force=true)` chưa xóa `model_cooldowns` cũ khi quota thực tế còn dư.
- **Cách sửa:** Sửa class submenu + thêm `createPortal` ở `FileContextMenu.tsx` và tạo `ProjectContextMenu.tsx` gắn vào `.chat-project-row`; thêm `#[serde(alias = "profile_id")]` + đổi `api.ts` sang `profileId`, cho `M365CopilotAdapter::discover_models` kết nối xác thực thực tế và đồng bộ `SignedIn` ↔ `clear_auth_signed_out` trong `refresh_models`; sửa `resolve_effective_profile_status` chỉ báo `cooldown` khi `Exhausted` còn hạn hoặc có `model_cooldowns` còn hạn, và xóa `prev_cooldowns` khi `force && Ok`.
