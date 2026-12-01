import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { useApi } from '../../api/context';
import { ErrorNotice } from '../../components/states';

/** Registers a name and an owner without a manifest. The API decides which values are valid. */
export function RegisterPage() {
  const api = useApi();
  const queries = useQueryClient();
  const navigate = useNavigate();
  const [name, setName] = useState('');
  const [owner, setOwner] = useState('');
  const register = useMutation({
    mutationFn: () => api.register(name.trim(), owner.trim()),
    onSuccess: async ({ data }) => {
      await queries.invalidateQueries({ queryKey: ['catalog'] });
      await navigate(`/workloads/${data.name}`);
    },
  });
  return (
    <section className="narrow">
      <h1>Register a workload</h1>
      <p>Reserves a name for a team. Attach a manifest later to declare intent.</p>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          register.mutate();
        }}
      >
        <label>
          Name
          <input required value={name} onChange={(event) => setName(event.target.value)} autoComplete="off" spellCheck={false} />
        </label>
        <label>
          Owner
          <input required value={owner} onChange={(event) => setOwner(event.target.value)} autoComplete="off" spellCheck={false} />
        </label>
        <p className="hint">Lowercase letters, digits and single hyphens, up to 63 characters.</p>
        <button type="submit" className="primary" disabled={register.isPending}>
          {register.isPending ? 'Registering…' : 'Register'}
        </button>
      </form>
      {register.error ? <ErrorNotice error={register.error} /> : null}
    </section>
  );
}
