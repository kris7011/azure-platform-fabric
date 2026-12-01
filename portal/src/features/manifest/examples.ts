// The repository's own examples, so the portal cannot drift from what the demos submit.
import development from '../../../../examples/workloads/ledger.yaml?raw';
import staging from '../../../../examples/workloads/ledger-staging.yaml?raw';
import duplicate from '../../../../examples/workloads/invalid-duplicate-owner.yaml?raw';

export const examples: { label: string; text: string }[] = [
  { label: 'Development workload', text: development },
  { label: 'Staging workload', text: staging },
  { label: 'Invalid: duplicate owner', text: duplicate },
];
