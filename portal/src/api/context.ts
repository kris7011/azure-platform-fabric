import { createContext, useContext } from 'react';
import type { Permission, Session } from './contracts';
import type { Api } from './endpoints';

export const ApiContext = createContext<Api | null>(null);
export const SessionContext = createContext<Session | null>(null);

export function useApi(): Api {
  const api = useContext(ApiContext);
  if (!api) throw new Error('useApi needs an ApiContext');
  return api;
}

export interface Access extends Session {
  can: (permission: Permission) => boolean;
  /** Planning, governance and cost routes need an authenticated principal. */
  authenticated: boolean;
}

/** Decides what to show. The API decides what is allowed. */
export function useSession(): Access {
  const session = useContext(SessionContext);
  if (!session) throw new Error('useSession needs a SessionContext');
  return {
    ...session,
    can: (permission) => session.permissions.includes(permission),
    authenticated: session.auth_mode === 'entra',
  };
}
