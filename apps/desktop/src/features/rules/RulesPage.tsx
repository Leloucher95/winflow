import { useCallback, useEffect, useState } from "react";
import { CheckIcon, CopyPlusIcon, PlayIcon, PlusIcon, Trash2Icon, TriangleAlertIcon } from "lucide-react";
import { deleteRule, lastRuns, listRules, setRuleEnabled } from "../../api";
import type { LastRun } from "../../bindings/LastRun";
import type { Rule } from "../../bindings/Rule";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { formatDate } from "../../lib/format";
import { duplicateRule } from "../../lib/rules";
import { usePolling } from "../../lib/usePolling";
import { isSystemTrigger } from "../../lib/validate";
import { MiniFlow } from "./MiniFlow";
import { RunNowDialog } from "./RunNowDialog";

const POLL_MS = 5000;

/** `onEdit(undefined)`: a new rule; a rule without id: a copy, not saved yet. */
export function RulesPage({ onEdit }: { onEdit: (rule: Rule | undefined) => void }) {
  const [rules, setRules] = useState<Rule[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** By rule; `null` when unknown, which only hides that text. */
  const [last, setLast] = useState<Map<number, LastRun> | null>(null);
  const [toDelete, setToDelete] = useState<Rule | null>(null);
  const [toRun, setToRun] = useState<Rule | null>(null);

  const refresh = useCallback(() => {
    listRules()
      .then((r) => {
        setRules(r);
        setError(null);
      })
      .catch((e) => setError(String(e)));
  }, []);

  useEffect(refresh, [refresh]);
  usePolling(
    () =>
      lastRuns()
        .then((runs) => setLast(new Map(runs.map((r) => [r.ruleId, r]))))
        .catch(() => setLast(null)),
    POLL_MS,
  );

  async function toggle(rule: Rule) {
    if (rule.id === null) return;
    try {
      await setRuleEnabled(rule.id, !rule.enabled);
    } catch (e) {
      setError(String(e));
    }
    refresh();
  }

  async function confirmDelete() {
    if (toDelete?.id == null) return;
    try {
      await deleteRule(toDelete.id);
    } catch (e) {
      setError(String(e));
    }
    setToDelete(null);
    refresh();
  }

  return (
    <div className="mx-auto flex max-w-4xl flex-col gap-4">
      <div className="flex items-center justify-between">
        <h2 className="text-xl font-semibold">Règles</h2>
        <Button onClick={() => onEdit(undefined)}>
          <PlusIcon aria-hidden="true" />
          Nouvelle règle
        </Button>
      </div>
      {error && <p className="text-sm text-destructive">{error}</p>}
      {rules?.length === 0 && (
        <p className="text-muted-foreground">Aucune règle pour l'instant. Créez-en une pour commencer.</p>
      )}
      {rules && rules.length > 0 && (
        <ul className="divide-y rounded-xl border">
          {rules.map((rule) => (
            <li key={rule.id} className="flex items-center gap-3 px-4 py-3">
              <Switch
                aria-label={`Activer « ${rule.name} »`}
                checked={rule.enabled}
                onCheckedChange={() => toggle(rule)}
              />
              <button
                type="button"
                className="-my-1 flex min-w-0 flex-1 flex-col gap-2 rounded-lg px-2 py-1 text-left outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50"
                onClick={() => onEdit(rule)}
              >
                <span className="flex w-full items-baseline gap-3">
                  <span className="truncate font-medium">{rule.name}</span>
                  {!rule.enabled && <span className="text-xs text-muted-foreground">désactivée</span>}
                  <span className="ml-auto shrink-0">
                    {last && rule.id !== null && <LastRunText run={last.get(rule.id)} />}
                  </span>
                </span>
                <span className={rule.enabled ? undefined : "opacity-50 grayscale"}>
                  <MiniFlow rule={rule} />
                </span>
              </button>
              {rule.enabled && rule.id !== null && !isSystemTrigger(rule.trigger) && (
                <Button variant="outline" size="icon" aria-label="Exécuter maintenant" title="Exécuter maintenant" onClick={() => setToRun(rule)}>
                  <PlayIcon aria-hidden="true" />
                </Button>
              )}
              <Button variant="ghost" size="icon" aria-label="Dupliquer" title="Dupliquer" onClick={() => onEdit(duplicateRule(rule, rules))}>
                <CopyPlusIcon aria-hidden="true" />
              </Button>
              <Button variant="ghost" size="icon" aria-label="Supprimer" title="Supprimer" onClick={() => setToDelete(rule)}>
                <Trash2Icon aria-hidden="true" />
              </Button>
            </li>
          ))}
        </ul>
      )}

      {toRun && <RunNowDialog rule={toRun} onClose={() => setToRun(null)} />}

      <AlertDialog open={toDelete !== null} onOpenChange={(open) => !open && setToDelete(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Supprimer la règle « {toDelete?.name} » ?</AlertDialogTitle>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Annuler</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={confirmDelete}>
              Supprimer
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

function LastRunText({ run }: { run: LastRun | undefined }) {
  if (!run) return <span className="text-xs text-muted-foreground">Jamais exécutée</span>;
  const ok = run.status === "success";
  const Icon = ok ? CheckIcon : TriangleAlertIcon;
  return (
    <span className={`flex items-center gap-1 text-xs ${ok ? "text-walk" : "text-destructive"}`}>
      <Icon className="size-3.5" aria-hidden="true" />
      {`${ok ? "Réussi" : "Échec"} · ${formatDate(run.startedAt)}`}
    </span>
  );
}
