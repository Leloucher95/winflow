import { Fragment, useRef, useState } from "react";
import { CheckIcon, ChevronRightIcon, TriangleAlertIcon } from "lucide-react";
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
import { Button } from "@/components/ui/button";
import { listJobs, listRuns, retryJob, undoRun } from "../../api";
import type { JobRow } from "../../bindings/JobRow";
import type { RunRow } from "../../bindings/RunRow";
import { baseName } from "../../lib/flow";
import { formatDate } from "../../lib/format";
import { usePolling } from "../../lib/usePolling";
import { QueueSection } from "./QueueSection";
import { RunTrail } from "./RunTrail";

const POLL_MS = 2000;
const LIMIT = 200;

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
    return (
      <div className="mx-auto flex max-w-4xl flex-col gap-4">
        <h2 className="text-xl font-semibold">Historique</h2>
        <p className="text-muted-foreground">Aucune exécution pour l'instant.</p>
      </div>
    );
  }

  return (
    <div className="mx-auto flex max-w-4xl flex-col gap-4">
      <h2 className="text-xl font-semibold">Historique</h2>
      <QueueSection jobs={jobs} />
      {retryError && <p className="text-sm text-destructive">{retryError}</p>}
      {runs.length > 0 && (
        <table className="w-full text-left text-sm">
          <thead className="text-muted-foreground">
            <tr>
              <th className="py-2 pr-4">Date</th>
              <th className="pr-4">Règle</th>
              <th>Fichier</th>
              <th>Résultat</th>
            </tr>
          </thead>
          <tbody>
            {runs.map((run) => (
              <Fragment key={run.id}>
                <tr className="border-t">
                  <td className="py-2 pr-4">{formatDate(run.startedAt)}</td>
                  <td className="pr-4">{run.ruleName}</td>
                  <td className="pr-4">
                    <button
                      type="button"
                      className="flex items-center gap-1 rounded-md text-left break-all underline-offset-2 outline-none hover:underline focus-visible:ring-3 focus-visible:ring-ring/50"
                      aria-expanded={open === run.id}
                      onClick={() => setOpen(open === run.id ? null : run.id)}
                    >
                      <ChevronRightIcon
                        className={`size-4 shrink-0 text-muted-foreground transition-transform ${open === run.id ? "rotate-90" : ""}`}
                        aria-hidden="true"
                      />
                      {baseName(run.sourcePath) || "—"}
                    </button>
                  </td>
                  <td className="py-2">
                    <div className="flex flex-wrap items-center gap-2">
                      {run.status === "success" ? (
                        <span className="inline-flex items-center gap-1 text-walk">
                          <CheckIcon className="size-3.5" aria-hidden="true" />
                          <span>Réussi</span>
                        </span>
                      ) : (
                        <span className="inline-flex items-center gap-1 text-destructive">
                          <TriangleAlertIcon className="size-3.5" aria-hidden="true" />
                          <span>Échec</span>
                        </span>
                      )}
                      {run.canRetry && run.jobId !== null && (
                        <Button
                          type="button"
                          size="xs"
                          variant="outline"
                          disabled={retryingId !== null}
                          onClick={() => void retry(run.jobId as number)}
                        >
                          Réessayer
                        </Button>
                      )}
                      {run.undoneAt && (
                        <span className="rounded bg-muted px-2 py-0.5 text-muted-foreground">Annulée</span>
                      )}
                      {run.canUndo && (
                        <Button
                          type="button"
                          size="xs"
                          variant="outline"
                          disabled={undoing}
                          onClick={() => {
                            setToUndo(run);
                            setUndoOpen(true);
                          }}
                        >
                          Annuler
                        </Button>
                      )}
                    </div>
                    {undoError?.id === run.id && <p className="text-destructive">{undoError.message}</p>}
                  </td>
                </tr>
                {open === run.id && (
                  <tr>
                    <td colSpan={4} className="pt-1 pb-4 pl-6">
                      <RunTrail run={run} />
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
            <AlertDialogTitle>Annuler l'exécution de « {toUndo && baseName(toUndo.sourcePath)} » ?</AlertDialogTitle>
            <AlertDialogDescription>
              Les fichiers déplacés ou renommés reprennent leur place ; les copies, PDF, archives et dossiers créés partent à la Corbeille.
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
    </div>
  );
}
