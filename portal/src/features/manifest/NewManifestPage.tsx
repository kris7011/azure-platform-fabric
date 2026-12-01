import { useQueryClient } from '@tanstack/react-query';
import { useNavigate } from 'react-router';
import { useApi } from '../../api/context';
import { ManifestEditor } from './ManifestEditor';
import { examples } from './examples';

export function NewManifestPage() {
  const api = useApi();
  const queries = useQueryClient();
  const navigate = useNavigate();
  return (
    <section>
      <h1>New manifest</h1>
      <p>Declares a new workload. To change an existing one, open its Manifest section.</p>
      <ManifestEditor
        initial={examples[0]?.text ?? ''}
        recorded={null}
        send={(command) => api.submit(command)}
        onRecorded={({ data }) => {
          void queries.invalidateQueries();
          void navigate(`/workloads/${data.manifest.metadata.name}`);
        }}
      />
    </section>
  );
}
