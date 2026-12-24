import { useEffect, useState } from "react";
import { TriangleAlertIcon } from "lucide-react";
import { agentStatus, previewRunNow, runNow } from "../../api";
import type { Rule } from "../../bindings/Rule";
import type { RunNowPreview } from "../../bindings/RunNowPreview";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { replaceNote } from "../../lib/defaults";

function baseName(path: string) {
  return path.split(/[\\/]/).pop() ?? path;
}

export function RunNowDialog({ rule, onClose }: { rule: Rule; onClose: () => void }) {
  const [preview, setPreview] = useState<RunNowPreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (rule.id === null) return;
    let cancelled = false;
    previewRunNow(rule.id)
      .then((p) => !cancelled && setPreview(p))
      .catch((e) => !cancelled && setError(String(e)));
    return () => {
      cancelled = true;
    };
  }, [rule.id]);

  async function confirm() {
    if (rule.id === null || !preview) return;
    setBusy(true);
    try {
      const r = await runNow(
        rule.id,
        preview.matched.map((m) => m.file),
      );
      const status = await agentStatus().catch(() => null);
      let text = `${r.enqueued} fichier(s) mis en file d'attente.`;
      if (r.skipped > 0) text += ` ${r.skipped} ignoré(s) : déjà en file ou déjà traité(s).`;
      if (r.enqueued > 0) {
        if (status === null) text += " Ils seront traités au démarrage de l'agent.";
        else if (status.pause) text += " Winflow est en pause : ils seront traités à la reprise.";
      }
      setMessage(text);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const from = rule.trigger.type !== "idle" && rule.trigger.folders.length > 1 ? "des dossiers" : "du dossier";
  const empty = preview !== null && preview.matched.length === 0;
  const canRun = preview !== null && !empty && message === null && error === null;

  return (
    <AlertDialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>Exécuter « {rule.name} » maintenant</AlertDialogTitle>
        </AlertDialogHeader>
        <div className="flex flex-col gap-2 text-sm">
          {error && <p className="text-destructive">{error}</p>}
          {message && <p>{message}</p>}
          {!error && !message && preview === null && <p className="text-muted-foreground">Analyse {from}…</p>}
          {!error && !message && empty && <p>Aucun fichier {from} ne correspond à la règle.</p>}
          {!error && !message && preview !== null && !empty && (
            <>
              <p>{preview.matched.length} fichier(s) {from} correspondent à la règle :</p>
              <ul className="max-h-60 overflow-auto font-mono text-xs">
                {preview.matched.map((m) => (
                  <li key={m.file}>
                    {m.error ? (
                      <span className="text-destructive">
                        {baseName(m.file)} : {m.error}
                      </span>
                    ) : (
                      <>
                        {baseName(m.file)} → {m.finalPath ?? m.file}
                      </>
                    )}
                  </li>
                ))}
              </ul>
            </>
          )}
          {!error &&
            !message &&
            preview?.unreadable.map((folder) => (
              <p key={folder} className="flex gap-1.5 text-destructive">
                <TriangleAlertIcon className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                <span className="min-w-0 break-words">Dossier illisible, ignoré : {folder}</span>
              </p>
            ))}
          {!error && !message && preview !== null && preview.unmatched > 0 && (
            <p className="text-muted-foreground">
              {preview.unmatched} autre(s) fichier(s) ne correspondent pas aux conditions.
            </p>
          )}
          {canRun && replaceNote(rule.trigger) && <p className="text-muted-foreground">{replaceNote(rule.trigger)}</p>}
          {!error && !message && preview !== null && (
            <p className="text-muted-foreground">Simulation : aucun fichier n'a été modifié.</p>
          )}
        </div>
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>{canRun ? "Annuler" : "Fermer"}</AlertDialogCancel>
          {canRun && (
            <Button disabled={busy} onClick={confirm}>
              Traiter {preview.matched.length} fichier(s)
            </Button>
          )}
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
