import { Fragment, useState } from "react";
import { listRuns } from "../../api";
import type { RunRow } from "../../bindings/RunRow";
import { usePolling } from "../../lib/usePolling";

const POLL_MS = 2000;
const LIMIT = 200;

const ACTION_LABELS: Record<string, string> = {
  rename: "Renommer",
  move: "Déplacer",
  copy: "Copier",
  convertToPdf: "Convertir en PDF",
  notify: "Notifier",
};

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

function formatDate(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? iso : date.toLocaleString("fr-FR");
}

export function HistoryPage() {
  const [runs, setRuns] = useState<RunRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<number | null>(null);

  usePolling(async () => {
    try {
      setRuns(await listRuns(LIMIT));
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, POLL_MS);

  if (error) return <p className="text-sm text-destructive">{error}</p>;
  if (runs === null) return null;
  if (runs.length === 0) return <p className="text-muted-foreground">Aucune exécution pour l'instant.</p>;

  return (
    <table className="w-full text-left text-sm">
      <thead className="text-muted-foreground">
        <tr>
          <th className="py-2">Date</th>
          <th>Règle</th>
          <th>Fichier</th>
          <th>Résultat</th>
        </tr>
      </thead>
      <tbody>
        {runs.map((run) => (
          <Fragment key={run.id}>
            <tr className="border-t">
              <td className="py-2">{formatDate(run.startedAt)}</td>
              <td>{run.ruleName}</td>
              <td>
                <button
                  type="button"
                  className="underline-offset-2 hover:underline"
                  aria-expanded={open === run.id}
                  onClick={() => setOpen(open === run.id ? null : run.id)}
                >
                  {fileName(run.sourcePath)}
                </button>
              </td>
              <td>
                {run.status === "success" ? (
                  <span className="rounded bg-emerald-100 px-2 py-0.5 text-emerald-800">Réussi</span>
                ) : (
                  <span className="rounded bg-red-100 px-2 py-0.5 text-red-800">Échec</span>
                )}
              </td>
            </tr>
            {open === run.id && (
              <tr>
                <td colSpan={4} className="pb-3 pl-4">
                  <ol className="list-decimal pl-5">
                    {run.steps.map((step, i) => (
                      <li key={i}>
                        {ACTION_LABELS[step.action] ?? step.action} :{" "}
                        {step.error ? <span className="text-destructive">{step.error}</span> : step.output}
                      </li>
                    ))}
                  </ol>
                  {run.error && run.steps.length === 0 && <p className="text-destructive">{run.error}</p>}
                  {run.finalPath && <p className="text-muted-foreground">Fichier final : {run.finalPath}</p>}
                </td>
              </tr>
            )}
          </Fragment>
        ))}
      </tbody>
    </table>
  );
}
