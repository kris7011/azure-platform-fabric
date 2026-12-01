import { useQuery } from '@tanstack/react-query';
import { useEffect, useRef, type ReactNode } from 'react';
import { NavLink, useLocation } from 'react-router';
import { useApi, useSession, type Access } from '../api/context';
import { Badge } from '../components/Badge';

interface Entry {
  to: string;
  label: string;
  visible: (session: Access) => boolean;
}

const PRODUCT = 'Fabric developer portal';

const entries: Entry[] = [
  { to: '/', label: 'Workloads', visible: ({ can }) => can('reader') },
  { to: '/operations', label: 'Operations', visible: ({ can }) => can('operator') },
  { to: '/platform', label: 'Platform', visible: () => true },
  { to: '/costs', label: 'Costs', visible: ({ can }) => can('cost_reader') || can('auditor') },
  { to: '/audit', label: 'Audit', visible: ({ can }) => can('auditor') },
  { to: '/observability', label: 'Observability', visible: () => true },
];

export function Shell({ children, onLeave }: { children: ReactNode; onLeave: () => void }) {
  const session = useSession();
  const { pathname } = useLocation();
  const main = useRef<HTMLElement>(null);
  const first = useRef(true);

  // A route change replaces the page, so keyboard and screen reader users continue at its start.
  useEffect(() => {
    if (first.current) first.current = false;
    else main.current?.focus();
    // Every page names itself in its heading. Text is enough, so no value can become markup.
    const heading = main.current?.querySelector('h1')?.textContent;
    document.title = heading ? `${heading} – ${PRODUCT}` : PRODUCT;
    return () => {
      document.title = PRODUCT;
    };
  }, [pathname]);

  return (
    <div className="shell">
      <a className="skip" href="#main">Skip to content</a>
      <header className="banner">
        <span className="brand">{PRODUCT}</span>
        <Readiness />
        <span className="identity">
          {session.authenticated ? (
            <>
              <span title={session.principal?.object_id}>
                {session.teams?.length ? session.teams.join(', ') : 'No team'}
              </span>
              <button type="button" className="quiet" onClick={onLeave}>Forget token</button>
            </>
          ) : (
            <Badge tone="warning">Trusted local, no sign-in</Badge>
          )}
        </span>
      </header>
      <nav aria-label="Main">
        <ul>
          {entries.filter((entry) => entry.visible(session)).map((entry) => (
            <li key={entry.to}>
              <NavLink to={entry.to} end={entry.to === '/'}>{entry.label}</NavLink>
            </li>
          ))}
        </ul>
      </nav>
      <main id="main" ref={main} tabIndex={-1}>{children}</main>
    </div>
  );
}

function Readiness() {
  const api = useApi();
  const ready = useQuery({
    queryKey: ['ready'],
    queryFn: ({ signal }) => api.ready(signal),
    refetchInterval: 10_000,
    retry: false,
  });
  return (
    <span role="status" className="readiness">
      {ready.isPending ? null : ready.error ? (
        <Badge tone="danger">Platform unavailable</Badge>
      ) : (
        <Badge tone="success">Platform ready</Badge>
      )}
    </span>
  );
}
