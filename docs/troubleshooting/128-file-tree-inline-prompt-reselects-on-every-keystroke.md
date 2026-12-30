# 128 — Không gõ được tên tệp/thư mục mới trong cây Files (gõ chữ sau xóa chữ trước)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Khi tạo tệp mới, tạo thư mục mới hoặc đổi tên trong cây **Files** ở Right Pane, mỗi lần gõ ký tự mới thì ký tự trước bị xóa mất.
- **Nguyên nhân gốc rễ:** `useEffect` gọi `treePromptInputRef.current?.select()` trong `WorkspaceSidePane.tsx` dùng cả object `[treePrompt]` làm dependency. Mỗi ký tự người dùng gõ làm `setTreePrompt({ ...treePrompt, value })` tạo object mới → chạy lại `select()` bôi đen toàn bộ chuỗi vừa gõ → ký tự tiếp theo ghi đè lên.
- **Cách sửa:** Tách khóa phiên `treePromptSessionKey` (`mode:parentDir:targetPath`, không phụ thuộc `value`) làm dependency duy nhất cho `useEffect`, chỉ focus 1 lần khi mở ô nhập (và ở chế độ `rename` chỉ bôi đen phần tên trước dấu `.` cuối); chuyển `onChange` sang functional updater.

## Chi tiết thay đổi
- `apps/hub-desktop/src/components/WorkspaceSidePane.tsx`: thay `useEffect(..., [treePrompt])` bằng `[treePromptSessionKey]` và đổi `onChange` sang `setTreePrompt((prev) => ...)`.
