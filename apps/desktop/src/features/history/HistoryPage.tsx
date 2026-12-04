import { Fragment, useRef, useState } from "react";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { listJobs, listRuns, retryJob, undoRun } from "../../api";
import type { JobRow } from "../../bindings/JobRow";
import type { RunRow } from "../../bindings/RunRow";
import { stepLabel } from "../../lib/kinds";
import { usePolling } from "../../lib/usePolling";
import { QueueSection } from "./QueueSection";

const POLL_MS = 2000;
const LIMIT = 200;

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
  const [jobs, setJobs] = useState<JobRow[]>([]);
  const [open, setOpen] = useState<number | null>(null);
  const [retryError, setRetryError] = useState<string | null>(null);
  // The run stays set after the dialog closes, so its title never shows « » while fading out.
  const [toUndo, setToUndo] = useState<RunRow | null>(null);
  const [undoOpen, setUndoOpen] = useState(false);
  const [undoing, setUndoing] = useState(false);
  const [undoError, setUndoError] = useState<{ id: number; message: string } | null>(null);

  const refresh = async () => {
    try {
      const [nextRuns, nextJobs] = await Promise.all([listRuns(LIMIT), listJobs()]);
      setRuns(nextRuns);
      setJobs(nextJobs);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  };

  usePolling(refresh, POLL_MS);

  const retrying = useRef<number | null>(null);
  const [retryingId, setRetryingId] = useState<number | null>(null);

  const retry = async (jobId: number) => {
    if (retrying.current !== null) return;
    retrying.current = jobId;
    setRetryingId(jobId);
    try {
      await retryJob(jobId);
      setRetryError(null);
    } catch (e) {
      setRetryError(String(e));
    }
    await refresh();
    retrying.current = null;
    setRetryingId(null);
  };

  const confirmUndo = async () => {
    if (!toUndo || undoing) return;
    setUndoing(true);
    try {
      await undoRun(toUndo.id);
      setUndoError(null);
    } catch (e) {
      setUndoError({ id: toUndo.id, message: String(e) });
    }
    setUndoOpen(false);
    setUndoing(false);
    await refresh();
  };

  if (error) return <p className="text-sm text-destructive">{error}</p>;
  if (runs === null) return null;
  if (runs.length === 0 && jobs.length === 0) {
    return <p className="text-muted-foreground">Aucune exécution pour l'instant.</p>;
  }

  return (
    <>
      <QueueSection jobs={jobs} />
      {retryError && <p className="mb-2 text-sm text-destructive">{retryError}</p>}
      {runs.length > 0 && (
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
                      {fileName(run.sourcePath) || "—"}
                    </button>
                  </td>
                  <td>
                    {run.status === "success" ? (
                      <span className="rounded bg-emerald-100 px-2 py-0.5 text-emerald-800">Réussi</span>
                    ) : (
                      <span className="rounded bg-red-100 px-2 py-0.5 text-red-800">Échec</span>
                    )}
                    {run.canRetry && run.jobId !== null && (
                      <button
                        type="button"
                        disabled={retryingId !== null}
                        className="ml-2 rounded border px-2 py-0.5 hover:bg-muted disabled:opacity-50"
                        onClick={() => void retry(run.jobId as number)}
                      >
                        Réessayer
                      </button>
                    )}
                    {run.undoneAt && (
                      <span className="ml-2 rounded bg-muted px-2 py-0.5 text-muted-foreground">Annulée</span>
                    )}
                    {run.canUndo && (
                      <button
                        type="button"
                        disabled={undoing}
                        className="ml-2 rounded border px-2 py-0.5 hover:bg-muted disabled:opacity-50"
                        onClick={() => {
                          setToUndo(run);
                          setUndoOpen(true);
                        }}
                      >
                        Annuler
                      </button>
                    )}
                    {undoError?.id === run.id && <p className="text-destructive">{undoError.message}</p>}
                  </td>
                </tr>
                {open === run.id && (
                  <tr>
                    <td colSpan={4} className="pb-3 pl-4">
                      <ol className="list-decimal pl-5">
                        {run.steps.map((step, i) => (
                          <li key={i}>
                            {stepLabel(step.action)} :{" "}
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
      )}
      <AlertDialog open={undoOpen} onOpenChange={(o) => !o && !undoing && setUndoOpen(false)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Annuler l'exécution de « {toUndo && fileName(toUndo.sourcePath)} » ?</AlertDialogTitle>
            <AlertDialogDescription>
              Les fichiers déplacés ou renommés reprennent leur place ; les copies et PDF créés partent à la Corbeille.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={undoing}>Ne rien faire</AlertDialogCancel>
            <AlertDialogAction
              disabled={undoing}
              onClick={(e) => {
                e.preventDefault(); // stays open until undoRun answers
                void confirmUndo();
              }}
            >
              Annuler l'exécution
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
