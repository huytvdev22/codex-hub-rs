import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  ChevronRight,
  Code2,
  Copy,
  FilePlus2,
  FolderOpen,
  FolderPlus,
  Pencil,
  Sparkles,
  Trash2,
} from "lucide-react";

export interface FileContextTarget {
  path: string;
  name: string;
  isDir: boolean;
  isRoot?: boolean;
  expanded?: boolean;
}

interface FileContextMenuProps {
  target: FileContextTarget;
  x: number;
  y: number;
  isVi: boolean;
  onClose: () => void;
  onOpen: (target: FileContextTarget) => void;
  onNewFile: (parentDir: string) => void;
  onNewFolder: (parentDir: string) => void;
  onOpenIde: (ide: "finder" | "vscode" | "cursor", targetPath: string) => void;
  onCopyPath: (targetPath: string, absolute: boolean) => void;
  onAskAi: (target: FileContextTarget) => void;
  onRename: (target: FileContextTarget) => void;
  onDelete: (target: FileContextTarget) => void;
}

type SubmenuKey = "openWith" | "copy" | null;

function revealLabel(isVi: boolean): string {
  const ua = typeof navigator !== "undefined" ? navigator.userAgent : "";
  if (/Win/i.test(ua)) return isVi ? "Mở trong Explorer" : "Reveal in Explorer";
  if (/Mac/i.test(ua)) return isVi ? "Mở trong Finder" : "Reveal in Finder";
  return isVi ? "Mở trong thư mục" : "Reveal in File Manager";
}

function parentDirOf(relPath: string): string {
  const norm = relPath.replace(/\\/g, "/").replace(/\/+$/, "");
  const idx = norm.lastIndexOf("/");
  return idx < 0 ? "" : norm.slice(0, idx);
}

export function FileContextMenu({
  target,
  x,
  y,
  isVi,
  onClose,
  onOpen,
  onNewFile,
  onNewFolder,
  onOpenIde,
  onCopyPath,
  onAskAi,
  onRename,
  onDelete,
}: FileContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: x, top: y });
  const [openSub, setOpenSub] = useState<SubmenuKey>(null);
  const [flipSubLeft, setFlipSubLeft] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);

  const createParent = target.isRoot ? "" : target.isDir ? target.path : parentDirOf(target.path);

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
  }, [onClose]);

  return createPortal(
    <div
      ref={menuRef}
      className="thread-ctx-menu"
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onContextMenu={(e) => e.preventDefault()}
      onMouseDown={(e) => e.stopPropagation()}
    >
      {!target.isRoot && (
        <button
          type="button"
          role="menuitem"
          className="thread-ctx-item"
          onMouseEnter={() => setOpenSub(null)}
          onClick={() => {
            onOpen(target);
            onClose();
          }}
        >
          <span className="thread-ctx-item-left">
            <FolderOpen size={15} />
            <span>
              {target.isDir
                ? target.expanded
                  ? isVi
                    ? "Thu gọn thư mục"
                    : "Collapse folder"
                  : isVi
                    ? "Mở rộng thư mục"
                    : "Expand folder"
                : isVi
                  ? "Mở tệp"
                  : "Open file"}
            </span>
          </span>
        </button>
      )}

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenSub(null)}
        onClick={() => {
          onNewFile(createParent);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <FilePlus2 size={15} />
          <span>{isVi ? "Tạo tệp mới..." : "New file..."}</span>
        </span>
      </button>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenSub(null)}
        onClick={() => {
          onNewFolder(createParent);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <FolderPlus size={15} />
          <span>{isVi ? "Tạo thư mục mới..." : "New folder..."}</span>
        </span>
      </button>

      <div className="thread-ctx-sep" role="separator" />

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenSub(null)}
        onClick={() => {
          onOpenIde("finder", target.isRoot ? "" : target.path);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <FolderOpen size={15} />
          <span>{revealLabel(isVi)}</span>
        </span>
      </button>

      <div
        className="thread-ctx-sub-wrap"
        onMouseEnter={() => setOpenSub("openWith")}
        onMouseLeave={() => setOpenSub((prev) => (prev === "openWith" ? null : prev))}
      >
        <button
          type="button"
          role="menuitem"
          aria-haspopup="menu"
          aria-expanded={openSub === "openWith"}
          className={`thread-ctx-item ${openSub === "openWith" ? "is-open" : ""}`}
          onClick={() => setOpenSub((prev) => (prev === "openWith" ? null : "openWith"))}
        >
          <span className="thread-ctx-item-left">
            <Code2 size={15} />
            <span>{isVi ? "Mở bằng..." : "Open with..."}</span>
          </span>
          <ChevronRight size={14} className="thread-ctx-arrow" />
        </button>
        {openSub === "openWith" && (
          <div className={`thread-ctx-submenu ${flipSubLeft ? "flip-left" : ""}`} role="menu">
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                onOpenIde("vscode", target.isRoot ? "" : target.path);
                onClose();
              }}
            >
              <span className="thread-ctx-item-left">
                <span>VS Code</span>
              </span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                onOpenIde("cursor", target.isRoot ? "" : target.path);
                onClose();
              }}
            >
              <span className="thread-ctx-item-left">
                <span>Cursor</span>
              </span>
            </button>
          </div>
        )}
      </div>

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
          <div className={`thread-ctx-submenu ${flipSubLeft ? "flip-left" : ""}`} role="menu">
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                onCopyPath(target.isRoot ? "." : target.path, false);
                onClose();
              }}
            >
              <span className="thread-ctx-item-left">
                <span>{isVi ? "Đường dẫn tương đối" : "Relative path"}</span>
              </span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="thread-ctx-item"
              onClick={() => {
                onCopyPath(target.isRoot ? "" : target.path, true);
                onClose();
              }}
            >
              <span className="thread-ctx-item-left">
                <span>{isVi ? "Đường dẫn tuyệt đối" : "Absolute path"}</span>
              </span>
            </button>
          </div>
        )}
      </div>

      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onMouseEnter={() => setOpenSub(null)}
        onClick={() => {
          onAskAi(target);
          onClose();
        }}
      >
        <span className="thread-ctx-item-left">
          <Sparkles size={15} />
          <span>{isVi ? "Hỏi AI về mục này" : "Ask AI about this"}</span>
        </span>
      </button>

      {!target.isRoot && (
        <>
          <div className="thread-ctx-sep" role="separator" />
          <button
            type="button"
            role="menuitem"
            className="thread-ctx-item"
            onMouseEnter={() => setOpenSub(null)}
            onClick={() => {
              onRename(target);
              onClose();
            }}
          >
            <span className="thread-ctx-item-left">
              <Pencil size={15} />
              <span>{isVi ? "Đổi tên..." : "Rename..."}</span>
            </span>
          </button>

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
              onDelete(target);
              onClose();
            }}
          >
            <span className="thread-ctx-item-left">
              <Trash2 size={15} />
              <span>
                {confirmDelete
                  ? isVi
                    ? "Bấm lại để xóa"
                    : "Click again to delete"
                  : isVi
                    ? "Xóa"
                    : "Delete"}
              </span>
            </span>
          </button>
        </>
      )}
    </div>,
    document.body,
  );
}
