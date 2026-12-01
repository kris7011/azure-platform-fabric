import { QueryClientProvider, useQuery } from '@tanstack/react-query';
import { useMemo, useState, type ReactNode } from 'react';
import { BrowserRouter, Route, Routes, useLocation } from 'react-router';
import { ApiFailure, createClient } from '../api/client';
import { ApiContext, SessionContext, useApi } from '../api/context';
import { createApi } from '../api/endpoints';
import { createQueryClient } from '../api/query';
import { ErrorBoundary } from '../components/ErrorBoundary';
import { ErrorNotice, Loading } from '../components/states';
import { AccessPage } from '../features/access/AccessPage';
import { AuditPage } from '../features/audit/AuditPage';
import { CatalogPage } from '../features/catalog/CatalogPage';
import { RegisterPage } from '../features/catalog/RegisterPage';
import { CostsPage } from '../features/costs/CostsPage';
import { NewManifestPage } from '../features/manifest/NewManifestPage';
import { ObservabilityPage } from '../features/observability/ObservabilityPage';
import { JobPage } from '../features/operations/JobPage';
import { OperationsPage } from '../features/operations/OperationsPage';
import { PlatformPage } from '../features/platform/PlatformPage';
import { WorkloadPage } from '../features/workload/WorkloadPage';
import { Shell } from './Shell';

export function App() {
  return (
    <BrowserRouter basename="/portal">
      <Connection>
        <Screens />
      </Connection>
    </BrowserRouter>
  );
}

/** Owns the access token. It lives in this component's memory and nowhere else. */
export function Connection({ children }: { children: ReactNode }) {
  const [{ token, generation }, setIdentity] = useState<{ token?: string; generation: number }>({ generation: 0 });
  const [rejected, setRejected] = useState(false);
  const identify = (next?: string) =>
    setIdentity((current) => ({ generation: current.generation + 1, ...(next === undefined ? {} : { token: next }) }));
  // A new identity starts with an empty cache, so it never sees what an earlier one was shown.
  const connection = useMemo(() => {
    const client = createClient({
      token: () => token,
      onUnauthorized: () => {
        if (token === undefined) return;
        setRejected(true);
        setIdentity((current) => (current.token === token ? { generation: current.generation + 1 } : current));
      },
    });
    return { api: createApi(client), queries: createQueryClient() };
  }, [token]);

  return (
    <QueryClientProvider client={connection.queries} key={generation}>
      <ApiContext value={connection.api}>
        <SessionGate
          rejected={rejected}
          onToken={(value) => {
            setRejected(false);
            identify(value);
          }}
          onLeave={() => identify()}
        >
          {children}
        </SessionGate>
      </ApiContext>
    </QueryClientProvider>
  );
}

interface GateProps {
  rejected: boolean;
  onToken: (token: string) => void;
  onLeave: () => void;
  children: ReactNode;
}

function SessionGate({ rejected, onToken, onLeave, children }: GateProps) {
  const api = useApi();
  const session = useQuery({ queryKey: ['session'], queryFn: ({ signal }) => api.session(signal), staleTime: Infinity });

  if (session.error instanceof ApiFailure && session.error.status === 401) {
    return <AccessPage rejected={rejected} onToken={onToken} />;
  }
  if (session.error) {
    return (
      <main className="gate">
        <h1>Fabric developer portal</h1>
        <ErrorNotice error={session.error} onRetry={() => void session.refetch()} />
      </main>
    );
  }
  if (!session.data) {
    return (
      <main className="gate">
        <h1>Fabric developer portal</h1>
        <Loading label="Connecting to the platform" />
      </main>
    );
  }
  return (
    <SessionContext value={session.data}>
      <Shell onLeave={onLeave}>{children}</Shell>
    </SessionContext>
  );
}

export function Screens() {
  const { pathname } = useLocation();
  return (
    <ErrorBoundary resetKey={pathname}>
      <Routes>
        <Route index element={<CatalogPage />} />
        <Route path="register" element={<RegisterPage />} />
        <Route path="manifests/new" element={<NewManifestPage />} />
        <Route path="workloads/:name" element={<WorkloadPage />} />
        <Route path="workloads/:name/:section" element={<WorkloadPage />} />
        <Route path="operations" element={<OperationsPage />} />
        <Route path="jobs/:id" element={<JobPage />} />
        <Route path="platform" element={<PlatformPage />} />
        <Route path="costs" element={<CostsPage />} />
        <Route path="audit" element={<AuditPage />} />
        <Route path="observability" element={<ObservabilityPage />} />
        <Route
          path="*"
          element={
            <section>
              <h1>Page not found</h1>
              <p>This address does not belong to the portal.</p>
            </section>
          }
        />
      </Routes>
    </ErrorBoundary>
  );
}
