# 060 — Phân biệt thay đổi bởi phiên chat vừa xong với thay đổi Git của repo

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Card Trello:** `#14` (`4tdLtkpI`)  
> **Crate / Module:** `hub-assistant` / `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Thanh `View changes` dưới tin nhắn Assistant và tab `Changes` ở Right Pane gộp chung toàn bộ file dirty sẵn trong Git, không phân biệt được file nào thực sự do AI vừa sửa trong phiên chat.
- **Nguyên nhân gốc rễ:** Backend không lưu snapshot danh sách file bị thay đổi theo từng lượt chạy trong `tool_summary`; UI chỉ đọc tổng `git status` của cả repo.
- **Cách sửa:** Chụp Git status + fingerprint nội dung (FNV-1a 64-bit, `len`, `mtime_nanos`) trước/sau mỗi lượt Assistant trên project workspace và ghi `changedFiles` vào `tool_summary` JSON v2; UI hiển thị thanh **`Phiên này đã sửa N tệp`** với `+A -D` riêng, thêm 2 tab lọc **`Phiên chat (N)`** / **`Tất cả Git (M)`** trong tab `Changes`, cho phép **Commit riêng các tệp của phiên**, và gắn badge **`Phiên này`** trên các file tương ứng ở tab `Tất cả Git`.

## Chi tiết thay đổi
- `crates/hub-assistant/src/lib.rs`: Thêm `capture_workspace_git_snapshot`, `diff_workspace_git_snapshots`, `build_tool_summary_json`; chụp trước vòng tool loop và sau khi kết thúc lượt (cả nhánh dừng/lỗi giữa chừng); bổ sung unit test `workspace_git_snapshot_distinguishes_session_changes_from_preexisting_dirty`.
- `apps/hub-desktop/src/components/AssistantChatTab.tsx`, `WorkspaceSidePane.tsx`, `src/styles/workspace.css`, `src/lib/i18n.ts`: `parseToolSummary` trả `changedFiles: string[] | null`; tách hiển thị & `+A -D` giữa phiên chat và toàn bộ Git; hỗ trợ commit theo `paths` riêng của phiên chat; gắn badge `Phiên này` ở tab `Tất cả Git`.
