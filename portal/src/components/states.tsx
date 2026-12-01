import type { ReactNode } from 'react';
import { ApiFailure } from '../api/client';

export function Loading({ label }: { label: string }) {
  return <p role="status" className="loading">{label}…</p>;
}

export function Empty({ children }: { children: ReactNode }) {
  return <p className="empty">{children}</p>;
}

interface Guidance {
  title: string;
  advice: string;
}

function guidance(failure: ApiFailure): Guidance {
  switch (failure.kind) {
    case 'network':
      return { title: 'Platform unavailable', advice: 'Check that the API is running, then try again.' };
    case 'timeout':
      return { title: 'No answer in time', advice: 'The platform or its database may be overloaded. Try again.' };
    case 'contract':
      return { title: 'Unexpected answer', advice: 'The portal and the API may have different versions.' };
    case 'api':
      if (failure.status === 403) return { title: 'Not permitted', advice: 'Your identity does not have this permission for this team.' };
      if (failure.status === 404) return { title: 'Not found', advice: 'Check the name or return to the list.' };
      if (failure.status === 409) return { title: 'Conflict', advice: 'Nothing was recorded. Read the current state before you continue.' };
      if (failure.code === 'internal_error') {
        return { title: 'Platform error', advice: 'The database may be unavailable. Try again, or give the correlation ID to an operator.' };
      }
      if ((failure.status ?? 0) >= 500) return { title: 'Not available', advice: 'An operator has to enable or restore this feature.' };
      return { title: 'Request refused', advice: 'Correct the input and try again.' };
  }
}

/** Shows what failed, what it means and the identifiers that lead to the server's own records. */
export function ErrorNotice({ error, onRetry }: { error: unknown; onRetry?: () => void }) {
  if (!(error instanceof ApiFailure)) {
    return (
      <div role="alert" className="notice danger">
        <strong>Portal error</strong>
        <p>Something failed in this page. Reload it.</p>
      </div>
    );
  }
  const { title, advice } = guidance(error);
  return (
    <div role="alert" className="notice danger">
      <strong>{title}</strong>
      <p>{error.message}</p>
      <p>{advice}</p>
      <p className="ids">
        <span>Code <code>{error.code}</code></span>{' '}
        <span>Correlation ID <code>{error.correlationId}</code></span>
      </p>
      {onRetry ? <button type="button" onClick={onRetry}>Try again</button> : null}
    </div>
  );
}

interface QueryLike<T> {
  data: T | undefined;
  error: Error | null;
  refetch: () => unknown;
}

/** The loading, failed and loaded states of one read. Old data stays visible next to a new failure. */
export function Loaded<T>({ query, label, children }: { query: QueryLike<T>; label: string; children: (data: T) => ReactNode }) {
  const { data, error, refetch } = query;
  return (
    <>
      {error ? <ErrorNotice error={error} onRetry={() => void refetch()} /> : null}
      {data === undefined ? (error ? null : <Loading label={label} />) : children(data)}
    </>
  );
}
