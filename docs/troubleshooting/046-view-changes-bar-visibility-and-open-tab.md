# 046 — Thanh `Project tools ran` / `View changes` hiện sai khi không có thay đổi và không mở được tab `Changes`

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `crates/hub-api` (`workspace_routes.rs`) & `apps/hub-desktop` (`AssistantChatTab.tsx`, `WorkspaceSidePane.tsx`, `workspace.css`)

## ⚡ TL;DR
- **Triệu chứng:** Thanh `Project tools ran` / `View changes` luôn hiện dưới mọi tin nhắn có chạy `exec_command` (kể cả lệnh chỉ đọc hoặc khi repo sạch 0 thay đổi), và khi bấm vào nút `View changes` không mở được tab xem diff bên phải.
- **Nguyên nhân gốc rễ:** `MessageRow` đoán mù theo tên tool (`exec_command`/`apply_patch`/`write_file`) thay vì kiểm tra git diff thật; `WorkspaceSidePane` nuốt sự kiện `pendingTabSwitch` khi mới mount cùng React StrictMode double-effect và `git status` thiếu `-c core.quotepath=false` làm lỗi escape tên file Unicode.
- **Cách sửa:** Nạp `gitStats` trực tiếp trong `AssistantChatTab` (sync 2 chiều với `WorkspaceSidePane`), chỉ hiện thanh ở tin nhắn Assistant cuối khi `isGitRepo && dirtyCount > 0` kèm `+added -deleted`; khởi tạo thẳng tab đích từ `pendingTabSwitch` trong `WorkspaceSidePane`, chặn reset ở lần mount đầu, tiêu thụ `onConsumePendingTab` sau khi mở và thêm `-c core.quotepath=false` cho `git status`.

## Chi tiết thay đổi
1. `crates/hub-api/src/workspace_routes.rs`: Thêm `-c core.quotepath=false` vào lệnh `git status --porcelain=v1 -uall`.
2. `apps/hub-desktop/src/components/AssistantChatTab.tsx`:
   - Mở rộng `gitStats` có `isGitRepo: boolean`.
   - Thêm `refreshActiveProjectGitStats` chạy khi đổi `activeProject?.id`, khi turn hoàn tất (`onFinal` / `onTurnFinished`) và đồng bộ ngược từ `WorkspaceSidePane`.
   - `MessageRow`: bỏ `maybeChangedFiles` đoán theo tên tool; chỉ render `.chat-view-changes-bar` ở `isLastAssistant && projectGitStats?.isGitRepo && projectGitStats.dirtyCount > 0`, hiển thị `{dirtyCount} tệp thay đổi` + `+{added} -{deleted}` và cho phép click cả thanh.
   - Truyền `onConsumePendingTab={() => setPendingTabSwitch(null)}` xuống `WorkspaceSidePane`.
3. `apps/hub-desktop/src/components/WorkspaceSidePane.tsx`:
   - Khởi tạo sẵn `tabs` và `activeTabId` theo `pendingTabSwitch?.kind` nếu Side Pane vừa mount từ `View changes`.
   - Dùng `prevProjectIdRef` để chỉ reset state khi đổi project thật, không reset đè ở lần mount đầu.
   - Gọi `loadGitDiff(project.id)` / `loadTree(project.id)` khi bấm trực tiếp vào tab `Changes` / `Files`.
4. `apps/hub-desktop/src/styles/workspace.css`: Thêm `cursor: pointer` và hover state cho `.chat-view-changes-bar`.
