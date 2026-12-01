import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { ApiFailure, type Reply } from '../../api/client';
import { useApi } from '../../api/context';
import type { Manifest, RecordedManifest } from '../../api/contracts';
import { Loading, ErrorNotice } from '../../components/states';
import { fromManifest, toYaml } from './draft';
import { ManifestEditor } from './ManifestEditor';

interface Base {
  /** The version that the user saw. A submission is accepted only while it is still the newest one. */
  version: number;
  manifest: Manifest | null;
  owner: string;
}

export function ManifestSection({ name }: { name: string }) {
  const api = useApi();
  const queries = useQueryClient();
  const [recorded, setRecorded] = useState<Reply<RecordedManifest>>();
  // The base of the draft must not move while someone edits, so it is read once and never in the background.
  const base = useQuery({
    queryKey: ['manifest-base', name],
    staleTime: Infinity,
    gcTime: 0,
    queryFn: async ({ signal }): Promise<Base> => {
      try {
        const { stream_version, manifest } = await api.manifest(name, signal);
        return { version: stream_version, manifest, owner: manifest.metadata.owner };
      } catch (error) {
        if (!(error instanceof ApiFailure && error.code === 'manifest_not_found')) throw error;
        const [workload, execution] = await Promise.all([api.workload(name, signal), api.execution(name, signal)]);
        return { version: execution.intent_version, manifest: null, owner: workload.owner };
      }
    },
  });

  if (base.error && !base.data) return <ErrorNotice error={base.error} onRetry={() => void base.refetch()} />;
  if (!base.data) return <Loading label="Loading manifest" />;
  const { version, manifest, owner } = base.data;
  return (
    <section>
      <h2>Manifest</h2>
      <p>
        {manifest
          ? `Version ${String(version)} is recorded. An update is accepted only while this is the newest version.`
          : 'No manifest is recorded. Submitting one attaches it to this workload.'}
      </p>
      {recorded ? (
        <p role="status" className="notice success">
          {recorded.replayed
            ? `The platform had already recorded this command as version ${String(recorded.data.stream_version)}.`
            : `Recorded as version ${String(recorded.data.stream_version)}.`}
        </p>
      ) : null}
      <ManifestEditor
        key={version}
        initial={manifest ? fromManifest(manifest) : toYaml({ name, owner, environment: 'development' })}
        recorded={manifest}
        send={(command) => api.update(name, version, command)}
        onRecorded={(result) => {
          setRecorded(result);
          void queries.invalidateQueries();
        }}
        onReload={() => void base.refetch()}
      />
    </section>
  );
}
