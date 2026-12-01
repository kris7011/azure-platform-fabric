import { useState } from 'react';

/** Cursor paging. Earlier cursors are kept, because the API only points forward. */
export function usePages<C>() {
  const [cursors, setCursors] = useState<C[]>([]);
  return {
    cursor: cursors.at(-1) ?? null,
    page: cursors.length + 1,
    next: (cursor: C) => setCursors((all) => [...all, cursor]),
    previous: () => setCursors((all) => all.slice(0, -1)),
    reset: () => setCursors([]),
  };
}

interface PagerProps<C> {
  pages: ReturnType<typeof usePages<C>>;
  next: C | null;
  label: string;
}

export function Pager<C>({ pages, next, label }: PagerProps<C>) {
  if (pages.page === 1 && next === null) return null;
  return (
    <nav aria-label={`${label} pages`} className="pager">
      <button type="button" disabled={pages.page === 1} onClick={pages.previous}>Previous</button>
      <span aria-live="polite">Page {pages.page}</span>
      <button type="button" disabled={next === null} onClick={() => { if (next !== null) pages.next(next); }}>Next</button>
    </nav>
  );
}
