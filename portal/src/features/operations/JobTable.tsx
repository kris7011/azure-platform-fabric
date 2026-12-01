import { Link } from 'react-router';
import type { Job } from '../../api/contracts';
import { StateBadge } from '../../components/Badge';
import { DataTable, Id, Time } from '../../components/data';

export function JobTable({ caption, jobs, workload = false }: { caption: string; jobs: Job[]; workload?: boolean }) {
  return (
    <DataTable
      caption={caption}
      rows={jobs}
      rowKey={(job) => job.job_id}
      columns={[
        { header: 'Job', cell: (job) => <Link to={`/jobs/${job.job_id}`}><Id value={job.job_id} /></Link> },
        ...(workload
          ? [{ header: 'Workload', cell: (job: Job) => <Link to={`/workloads/${job.stream_id}`}>{job.stream_id}</Link> }]
          : []),
        { header: 'Version', numeric: true, cell: (job) => job.stream_version },
        { header: 'State', cell: (job) => <StateBadge state={job.state} /> },
        { header: 'Attempts', numeric: true, cell: (job) => `${job.attempt_count} of ${job.attempt_limit}` },
        { header: 'Failure', cell: (job) => job.error_class ?? '–' },
        { header: 'Updated', cell: (job) => <Time ms={job.updated_at_ms} /> },
      ]}
    />
  );
}
