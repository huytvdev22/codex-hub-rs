import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Check,
  Copy,
  Download,
  Maximize2,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { copyImageFromUrl, downloadImageFromUrl } from "../lib/imageActions";

export interface ImageContextMenuProps {
  x: number;
  y: number;
  url: string;
  name: string;
  isVi: boolean;
  onClose: () => void;
  onOpenPreview?: () => void;
  notify?: (msg: string) => void;
}

export function ImageContextMenu({
  x,
  y,
  url,
  name,
  isVi,
  onClose,
  onOpenPreview,
  notify,
}: ImageContextMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) {
      setPos({ left: x, top: y });
      return;
    }
    const r = el.getBoundingClientRect();
    const pad = 8;
    setPos({
      left: Math.max(pad, Math.min(x, window.innerWidth - r.width - pad)),
      top: Math.max(pad, Math.min(y, window.innerHeight - r.height - pad)),
    });
  }, [x, y]);

  useEffect(() => {
    const onMouseDown = (ev: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(ev.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        onClose();
      }
    };
    window.addEventListener("mousedown", onMouseDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", onClose);
    window.addEventListener("scroll", onClose, true);
    return () => {
      window.removeEventListener("mousedown", onMouseDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", onClose);
      window.removeEventListener("scroll", onClose, true);
    };
  }, [onClose]);

  const handleCopy = async () => {
    onClose();
    const ok = await copyImageFromUrl(url);
    if (ok) {
      notify?.(isVi ? "Đã sao chép ảnh." : "Image copied.");
    } else {
      notify?.(
        isVi ? "Không thể sao chép ảnh trên trình duyệt này." : "Failed to copy image.",
      );
    }
  };

  const handleDownload = async () => {
    onClose();
    const res = await downloadImageFromUrl(
      url,
      name,
      isVi ? "Chọn nơi lưu ảnh" : "Save image as",
    );
    if (res.status === "saved") {
      notify?.(isVi ? `Đã lưu ảnh tại ${res.path}` : `Saved image to ${res.path}`);
    } else if (res.status === "error") {
      notify?.(isVi ? `Không thể lưu ảnh: ${res.message}` : `Failed to save image: ${res.message}`);
    } else if (res.status === "fallback") {
      notify?.(isVi ? `Đang tải xuống ${name}.` : `Downloading ${name}.`);
    }
  };

  return createPortal(
    <div
      ref={menuRef}
      className="thread-ctx-menu"
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onContextMenu={(ev) => ev.preventDefault()}
      onMouseDown={(ev) => ev.stopPropagation()}
    >
      {onOpenPreview && (
        <>
          <button
            type="button"
            role="menuitem"
            className="thread-ctx-item"
            onClick={() => {
              onClose();
              onOpenPreview();
            }}
          >
            <span className="thread-ctx-item-left">
              <Maximize2 size={14} />
              <span>{isVi ? "Xem phóng to" : "Preview"}</span>
            </span>
          </button>
          <div className="thread-ctx-sep" />
        </>
      )}
      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onClick={() => void handleCopy()}
      >
        <span className="thread-ctx-item-left">
          <Copy size={14} />
          <span>{isVi ? "Sao chép ảnh" : "Copy image"}</span>
        </span>
      </button>
      <button
        type="button"
        role="menuitem"
        className="thread-ctx-item"
        onClick={() => void handleDownload()}
      >
        <span className="thread-ctx-item-left">
          <Download size={14} />
          <span>{isVi ? "Tải xuống" : "Download"}</span>
        </span>
      </button>
    </div>,
    document.body,
  );
}

/**
 * Lightbox xem ảnh tối giản (native `<dialog>`): chủ yếu icon button, không có dòng hướng dẫn rườm rà.
 */
export function ImageLightbox({
  url,
  name,
  isVi,
  onClose,
  notify,
}: {
  url: string;
  name: string;
  isVi: boolean;
  onClose: () => void;
  notify?: (msg: string) => void;
}) {
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const titleId = useId();
  const pressedOutsideRef = useRef(false);
  const panStateRef = useRef({
    active: false,
    startX: 0,
    startY: 0,
    originX: 0,
    originY: 0,
  });

  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [isPanning, setIsPanning] = useState(false);
  const [dims, setDims] = useState<{ w: number; h: number } | null>(null);
  const [copied, setCopied] = useState(false);
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number } | null>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (!dialog.open) {
      dialog.showModal();
    }
  }, []);

  useEffect(() => {
    setZoom(1);
    setPan({ x: 0, y: 0 });
    setDims(null);
    setCtxMenu(null);
  }, [url]);

  // Cuộn chuột trên stage để Zoom (0.25x -> 4.0x).
  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const onWheel = (ev: WheelEvent) => {
      ev.preventDefault();
      const delta = ev.deltaY < 0 ? 0.15 : -0.15;
      setZoom((prev) => Math.min(4, Math.max(0.25, Number((prev + delta).toFixed(2)))));
    };
    stage.addEventListener("wheel", onWheel, { passive: false });
    return () => stage.removeEventListener("wheel", onWheel);
  }, []);

  const isOutsideBox = (ev: React.PointerEvent<HTMLDialogElement>) => {
    const box = boxRef.current;
    if (!box) return false;
    const r = box.getBoundingClientRect();
    return ev.clientX < r.left || ev.clientX > r.right || ev.clientY < r.top || ev.clientY > r.bottom;
  };

  const handleReset = () => {
    setZoom(1);
    setPan({ x: 0, y: 0 });
  };

  const handleCopy = async () => {
    const ok = await copyImageFromUrl(url);
    if (ok) {
      setCopied(true);
      notify?.(isVi ? "Đã sao chép ảnh." : "Image copied.");
      window.setTimeout(() => setCopied(false), 1400);
    } else {
      notify?.(
        isVi ? "Không thể sao chép ảnh trên trình duyệt này." : "Failed to copy image.",
      );
    }
  };

  const handleDownload = async () => {
    const res = await downloadImageFromUrl(
      url,
      name,
      isVi ? "Chọn nơi lưu ảnh" : "Save image as",
    );
    if (res.status === "saved") {
      notify?.(isVi ? `Đã lưu ảnh tại ${res.path}` : `Saved image to ${res.path}`);
    } else if (res.status === "error") {
      notify?.(isVi ? `Không thể lưu ảnh: ${res.message}` : `Failed to save image: ${res.message}`);
    } else if (res.status === "fallback") {
      notify?.(isVi ? `Đang tải xuống ${name}.` : `Downloading ${name}.`);
    }
  };

  return createPortal(
    <>
      <dialog
        ref={dialogRef}
        className="img-lb-dialog"
        aria-labelledby={titleId}
        onClose={onClose}
        onPointerDown={(ev) => {
          pressedOutsideRef.current = isOutsideBox(ev);
        }}
        onPointerUp={(ev) => {
          if (pressedOutsideRef.current && isOutsideBox(ev)) {
            dialogRef.current?.close();
          }
          pressedOutsideRef.current = false;
        }}
        onContextMenu={(ev) => ev.preventDefault()}
      >
        <div ref={boxRef} className="img-lb-modal" onClick={(ev) => ev.stopPropagation()}>
          <div className="img-lb-toolbar">
            <div className="img-lb-meta">
              <h1 id={titleId} className="img-lb-title mono" title={name}>
                {name}
              </h1>
              {dims && (
                <span className="img-lb-dims mono">
                  {dims.w} × {dims.h}
                </span>
              )}
            </div>

            <div className="img-lb-actions">
              <button
                type="button"
                className="img-lb-icon-btn"
                title={isVi ? "Thu nhỏ" : "Zoom out"}
                aria-label={isVi ? "Thu nhỏ" : "Zoom out"}
                onClick={() =>
                  setZoom((prev) => Math.max(0.25, Number((prev - 0.25).toFixed(2))))
                }
              >
                <ZoomOut size={15} />
              </button>
              <span className="img-lb-zoom-pct mono">{Math.round(zoom * 100)}%</span>
              <button
                type="button"
                className="img-lb-icon-btn"
                title={isVi ? "Phóng to" : "Zoom in"}
                aria-label={isVi ? "Phóng to" : "Zoom in"}
                onClick={() =>
                  setZoom((prev) => Math.min(4, Number((prev + 0.25).toFixed(2))))
                }
              >
                <ZoomIn size={15} />
              </button>
              <button
                type="button"
                className="img-lb-icon-btn"
                title={isVi ? "Vừa khung (100%)" : "Fit (100%)"}
                aria-label={isVi ? "Vừa khung" : "Fit"}
                onClick={handleReset}
              >
                <Maximize2 size={14} />
              </button>

              <span className="img-lb-sep" aria-hidden="true" />

              <button
                type="button"
                className="img-lb-icon-btn"
                title={isVi ? "Sao chép ảnh" : "Copy image"}
                aria-label={isVi ? "Sao chép ảnh" : "Copy image"}
                onClick={() => void handleCopy()}
              >
                {copied ? <Check size={15} /> : <Copy size={15} />}
              </button>
              <button
                type="button"
                className="img-lb-icon-btn"
                title={isVi ? "Tải xuống" : "Download"}
                aria-label={isVi ? "Tải xuống" : "Download"}
                onClick={() => void handleDownload()}
              >
                <Download size={15} />
              </button>

              <span className="img-lb-sep" aria-hidden="true" />

              <button
                type="button"
                className="img-lb-icon-btn"
                title={isVi ? "Đóng (Esc)" : "Close (Esc)"}
                aria-label={isVi ? "Đóng" : "Close"}
                onClick={() => dialogRef.current?.close()}
              >
                <X size={16} />
              </button>
            </div>
          </div>

          <div
            ref={stageRef}
            className={`img-lb-stage${isPanning ? " is-panning" : ""}`}
            onDoubleClick={() => {
              if (zoom < 1.8) {
                setZoom(2);
              } else {
                handleReset();
              }
            }}
            onContextMenu={(ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              setCtxMenu({ x: ev.clientX, y: ev.clientY });
            }}
            onPointerDown={(ev) => {
              if (ev.button !== 0) return;
              ev.currentTarget.setPointerCapture(ev.pointerId);
              panStateRef.current = {
                active: true,
                startX: ev.clientX,
                startY: ev.clientY,
                originX: pan.x,
                originY: pan.y,
              };
              setIsPanning(true);
            }}
            onPointerMove={(ev) => {
              if (!panStateRef.current.active) return;
              setPan({
                x: panStateRef.current.originX + (ev.clientX - panStateRef.current.startX),
                y: panStateRef.current.originY + (ev.clientY - panStateRef.current.startY),
              });
            }}
            onPointerUp={() => {
              if (!panStateRef.current.active) return;
              panStateRef.current.active = false;
              setIsPanning(false);
            }}
            onPointerCancel={() => {
              if (!panStateRef.current.active) return;
              panStateRef.current.active = false;
              setIsPanning(false);
            }}
          >
            <div
              className="img-lb-stage-inner"
              style={{ transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})` }}
            >
              <img
                src={url}
                alt={name}
                draggable={false}
                className="img-lb-img"
                onLoad={(ev) => {
                  const im = ev.currentTarget;
                  if (im.naturalWidth > 0 && im.naturalHeight > 0) {
                    setDims({ w: im.naturalWidth, h: im.naturalHeight });
                  }
                }}
              />
            </div>
          </div>
        </div>
      </dialog>
      {ctxMenu && (
        <ImageContextMenu
          x={ctxMenu.x}
          y={ctxMenu.y}
          url={url}
          name={name}
          isVi={isVi}
          onClose={() => setCtxMenu(null)}
          notify={notify}
        />
      )}
    </>,
    document.body,
  );
}
