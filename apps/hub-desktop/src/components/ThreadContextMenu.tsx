import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  Check,
  ChevronRight,
  Copy,
  Folder,
  FolderInput,
  FolderX,
  GitFork,
  Pencil,
  Pin,
  PinOff,
  Trash2,
} from "lucide-react";
import type { AssistantProjectItem, AssistantThread } from "../lib/api";

interface ThreadContextMenuProps {
  thread: AssistantThread;
  x: number;
  y: number;
  isVi: boolean;
  projects: AssistantProjectItem[];
  onClose: () => void;
  onTogglePin: (thread: AssistantThread) => void;
  onRename: (thread: AssistantThread) => void;
  onFork: (thread: AssistantThread) => void;
  onCopy: (text: string, label: string) => void;
  onMoveToProject: (thread: AssistantThread, projectId: string | null) => void;
  onDelete: (thread: AssistantThread) => void;
}

type SubmenuKey = "copy" | "move" | null;

export function ThreadContextMenu({
  thread,
  x,
  y,
  isVi,
  projects,
  onClose,
  onTogglePin,
  onRename,
  onFork,
  onCopy,
  onMoveToProject,
  onDelete,
}: ThreadContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: x, top: y });
  const [openSub, setOpenSub] = useState<SubmenuKey>(null);
  const [flipSubLeft, setFlipSubLeft] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);

  // Giữ menu không tràn ra ngoài viewport và tự lật submenu sang trái nếu gần mép phải.
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const left = Math.max(pad, Math.min(x, vw - rect.width - pad));
    const top = Math.max(pad, Math.min(y, vh - rect.height - pad));
    setPos({ left, top });
    setFlipSubLeft(left + rect.width + 210 > vw - pad);
  }, [x, y]);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
        return;
      }
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const key = e.key.toLowerCase();
      if (key === "p") {
        e.preventDefault();
        onTogglePin(thread);
        onClose();
      } else if (key === "r") {
        e.preventDefault();
        onRename(thread);
        onClose();
      } else if (key === "f") {
        e.preventDefault();
        onFork(thread);
        onClose();
      }
    };
    const onScrollOrResize = () => onClose();

    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", onScrollOrResize);
    window.addEventListener("scroll", onScrollOrResize, true);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", onScrollOrResize);
      window.removeEventListener("scroll", onScrollOrResize, true);
    };
  }, [onClose, onFork, onRename, onTogglePin, thread]);

  return (
    <div
      ref={menuRef}
      className="thread-ctx-menu"
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onContextMenu={(e) => e.preventDefault()}
      onMouseDown={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenSub(null)}
        onClick={() => {
          onTogglePin(thread);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          {thread.pinned ? <PinOff size={15} /> : <Pin size={15} />}
          <span>
            {thread.pinned ? (isVi ? "Bỏ ghim" : "Unpin") : isVi ? "Ghim" : "Pin"}
          </span>
        </span>
        <span className="thread-ctx-kbd">P</span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenSub(null)}
        onClick={() => {
          onRename(thread);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Pencil size={15} />
          <span>{isVi ? "Đổi tên" : "Rename"}</span>
        </span>
        <span className="thread-ctx-kbd">R</span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenSub(null)}
        onClick={() => {
          onFork(thread);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <GitFork size={15} />
          <span>{isVi ? "Fork ra chat mới" : "Fork to new chat"}</span>
        </span>
        <span className="thread-ctx-kbd">F</span>
      </button>

      <div
        className="thread-ctx-sub-wrap"
        onMouseEnter={() => setOpenSub("copy")}
        onMouseLeave={() => setOpenSub((prev) => (prev === "copy" ? null : prev))}
      >
        <button
          type="button"
          role="menuitem"
          aria-haspopup="menu"
          aria-expanded={openSub === "copy"}
          className={`thread-ctx-item ${openSub === "copy" ? "is-open" : ""}`}
          onClick={() => setOpenSub((prev) => (prev === "copy" ? null : "copy"))}
        >
          <span className="thread-ctx-item-left">
            <Copy size={15} />
            <span>{isVi ? "Sao chép" : "Copy"}</span>
          </span>
          <ChevronRight size={14} className="thread-ctx-arrow" />
        </button>

        {openSub === "copy" && (
          <div
            className={`thread-ctx-submenu ${flipSubLeft ? "flip-left" : ""}`}
            role="menu"
          >
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                onCopy(thread.title, isVi ? "tiêu đề hội thoại" : "thread title");
                onClose();
              }}
            >
              <span className="thread-ctx-item-left">
                <span>{isVi ? "Sao chép tiêu đề" : "Copy title"}</span>
              </span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                onCopy(thread.threadId, isVi ? "ID hội thoại" : "thread ID");
                onClose();
              }}
            >
              <span className="thread-ctx-item-left">
                <span>{isVi ? "Sao chép ID hội thoại" : "Copy thread ID"}</span>
              </span>
            </button>
          </div>
        )}
      </div>

      <div className="thread-ctx-sep" role="separator" />

      <div
        className="thread-ctx-sub-wrap"
        onMouseEnter={() => setOpenSub("move")}
        onMouseLeave={() => setOpenSub((prev) => (prev === "move" ? null : prev))}
      >
        <button
          type="button"
          role="menuitem"
          aria-haspopup="menu"
          aria-expanded={openSub === "move"}
          className={`thread-ctx-item ${openSub === "move" ? "is-open" : ""}`}
          onClick={() => setOpenSub((prev) => (prev === "move" ? null : "move"))}
        >
          <span className="thread-ctx-item-left">
            <FolderInput size={15} />
            <span>{isVi ? "Chuyển vào dự án" : "Move to project"}</span>
          </span>
          <ChevronRight size={14} className="thread-ctx-arrow" />
        </button>

        {openSub === "move" && (
          <div
            className={`thread-ctx-submenu ${flipSubLeft ? "flip-left" : ""}`}
            role="menu"
          >
            {projects.length === 0 ? (
              <div className="thread-ctx-empty">
                {isVi ? "Chưa có dự án nào" : "No projects yet"}
              </div>
            ) : (
              projects.map((proj) => {
                const isCurrent = thread.projectId === proj.id;
                return (
                  <button
                    key={proj.id}
                    type="button"
                    role="menuitem"
                    className="thread-ctx-item"
                    onClick={() => {
                      if (!isCurrent) onMoveToProject(thread, proj.id);
                      onClose();
                    }}
                  >
                    <span className="thread-ctx-item-left">
                      <Folder size={14} />
                      <span className="thread-ctx-truncate">{proj.name}</span>
                    </span>
                    {isCurrent && <Check size={13} className="thread-ctx-check" />}
                  </button>
                );
              })
            )}
            {thread.projectId && (
              <>
                <div className="thread-ctx-sep" role="separator" />
                <button
                  type="button"
                  role="menuitem"
                  className="thread-ctx-item"
                  onClick={() => {
                    onMoveToProject(thread, null);
                    onClose();
                  }}
                >
                  <span className="thread-ctx-item-left">
                    <FolderX size={14} />
                    <span>{isVi ? "Bỏ khỏi dự án" : "Remove from project"}</span>
                  </span>
                </button>
              </>
            )}
          </div>
        )}
      </div>

      <div className="thread-ctx-sep" role="separator" />

      <button
        type="button"
        role="menuitem"
        className={`thread-ctx-item is-danger ${confirmDelete ? "is-confirm" : ""}`}
        onMouseEnter={() => setOpenSub(null)}
        onClick={() => {
          if (!confirmDelete) {
            setConfirmDelete(true);
            return;
          }
          onDelete(thread);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          {confirmDelete ? <Check size={15} /> : <Trash2 size={15} />}
          <span>
            {confirmDelete
              ? isVi
                ? "Bấm lần nữa để xóa"
                : "Click again to delete"
              : isVi
                ? "Xóa"
                : "Delete"}
          </span>
        </span>
      </button>
    </div>
  );
}
