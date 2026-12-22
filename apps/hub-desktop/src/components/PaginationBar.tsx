import { ChevronLeft, ChevronRight } from "lucide-react";

export function PaginationBar({
  totalItems,
  page,
  pageSize,
  pageSizeOptions = [10, 20, 50],
  onPageChange,
  onPageSizeChange,
  isVi = true,
  compact = false,
}: {
  totalItems: number;
  page: number;
  pageSize: number;
  pageSizeOptions?: number[];
  onPageChange: (nextPage: number) => void;
  onPageSizeChange?: (nextSize: number) => void;
  isVi?: boolean;
  compact?: boolean;
}) {
  if (totalItems <= 0) return null;
  const totalPages = Math.max(1, Math.ceil(totalItems / pageSize));
  const safePage = Math.min(Math.max(1, page), totalPages);
  const start = (safePage - 1) * pageSize + 1;
  const end = Math.min(totalItems, safePage * pageSize);

  const showControls = totalPages > 1 || (Boolean(onPageSizeChange) && totalItems > (pageSizeOptions[0] ?? pageSize));

  return (
    <div className={`ui-pagination ${compact ? "compact" : ""}`}>
      <span className="ui-pagination-info">
        {isVi
          ? `Hiển thị ${start}–${end} / ${totalItems}`
          : `Showing ${start}–${end} of ${totalItems}`}
      </span>

      {showControls && (
        <div className="ui-pagination-right">
          {onPageSizeChange && !compact && (
            <select
              className="select ui-pagination-select"
              aria-label={isVi ? "Số dòng mỗi trang" : "Rows per page"}
              value={pageSize}
              onChange={(e) => onPageSizeChange(Number(e.target.value))}
            >
              {pageSizeOptions.map((opt) => (
                <option key={opt} value={opt}>
                  {isVi ? `${opt} / trang` : `${opt} / page`}
                </option>
              ))}
            </select>
          )}
          <div className="ui-pagination-nav">
            <button
              type="button"
              className="btn ui-pagination-btn"
              disabled={safePage <= 1}
              aria-label={isVi ? "Trang trước" : "Previous page"}
              onClick={() => onPageChange(safePage - 1)}
            >
              <ChevronLeft size={14} />
            </button>
            <span className="ui-pagination-page mono">
              {safePage} / {totalPages}
            </span>
            <button
              type="button"
              className="btn ui-pagination-btn"
              disabled={safePage >= totalPages}
              aria-label={isVi ? "Trang sau" : "Next page"}
              onClick={() => onPageChange(safePage + 1)}
            >
              <ChevronRight size={14} />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
