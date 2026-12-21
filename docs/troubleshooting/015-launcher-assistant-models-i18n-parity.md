# `015` — Parity `AssistantPage`, sửa bug `providerEnabled` ở `ModelsPage` và hoàn thiện i18n EN/VI

## ⚡ TL;DR
- **Triệu chứng:** `AssistantPage` dùng input text tự do cho `Default Model`, thiếu `Reasoning Effort`, không có trình sửa `profile.md`/`preferences.md`/`notes.md` và không xóa được thread; `ModelsPage` luôn khởi tạo cứng `providerEnabled = true` khi mở lại trang dù provider đang tắt; 4 trang (`ModelsPage`, `AssistantPage`, `SettingsPage`, `EcosystemPage`) còn hardcode chuỗi tiếng Việt.
- **Nguyên nhân gốc rễ:** `ModelsListResponse` của `/admin/models` chưa trả map `providerEnabled`, `AssistantConfig` thiếu `defaultReasoningEffort`, thiếu API đọc/ghi memory markdown & xóa thread, và các khóa dịch i18n chưa được bổ sung đầy đủ.
- **Cách sửa:** Thêm `list_provider_enabled()` + trả `providerEnabled` ở `/admin/models*` (giữ `None` ở `/v1/models`), bổ sung `defaultReasoningEffort` và 3 route `BearerAuth` (`/admin/assistant/memory` GET/PUT, `/admin/assistant/threads/{thread_id}` DELETE) khớp OpenAPI `3.0.3`, nâng cấp UI `AssistantPage`/`ModelsPage`, và hoàn thiện từ điển EN/VI cho cả 4 trang.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-turn-engine`, `hub-assistant`, `hub-api`, `apps/hub-desktop`

## API mới thêm / mở rộng (đều dưới `BearerAuth` + OpenAPI `3.0.3`)
- `GET /admin/models` & `POST /admin/models/reset`: bổ sung `providerEnabled: Record<string, bool>`
- `GET /admin/assistant` & `PUT /admin/assistant`: bổ sung `defaultReasoningEffort` (`low` | `medium` | `high` | `xhigh`)
- `GET /admin/assistant/memory` & `PUT /admin/assistant/memory`
- `DELETE /admin/assistant/threads/{thread_id}`
