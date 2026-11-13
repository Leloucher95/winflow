import type { JobRow } from "../../bindings/JobRow";
import { jobStatusLabel } from "../../lib/jobs";

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

export function QueueSection({ jobs }: { jobs: JobRow[] }) {
  if (jobs.length === 0) return null;
  return (
    <section className="mb-6">
      <h2 className="mb-2 text-sm font-medium">En file d'attente</h2>
      <table className="w-full text-left text-sm">
        <thead className="text-muted-foreground">
          <tr>
            <th className="py-2">Fichier</th>
            <th>Règle</th>
            <th>État</th>
          </tr>
        </thead>
        <tbody>
          {jobs.map((job) => (
            <tr key={job.id} className="border-t">
              <td className="py-2">{fileName(job.sourcePath)}</td>
              <td>{job.ruleName ?? "—"}</td>
              <td>
                {jobStatusLabel(job)}
                {job.lastError && <p className="text-destructive">{job.lastError}</p>}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
