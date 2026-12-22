import { useCallback, useEffect, useState } from "react";
import { deleteRule, listRules, setRuleEnabled } from "../../api";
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
import { Card, CardContent } from "@/components/ui/card";
import { Switch } from "@/components/ui/switch";
import { lookOf } from "../../lib/kinds";
import { triggerSummary } from "../../lib/triggerSummary";
import { isSystemTrigger } from "../../lib/validate";
import { RuleEditor } from "../editor/RuleEditor";
import { RunNowDialog } from "./RunNowDialog";

type Mode = { kind: "list" } | { kind: "edit"; rule?: Rule };

export function RulesPage() {
  const [rules, setRules] = useState<Rule[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<Mode>({ kind: "list" });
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

  if (mode.kind === "edit") {
    return (
      <div className="fixed inset-0 bg-background">
        <RuleEditor
          initial={mode.rule}
          onCancel={() => setMode({ kind: "list" })}
          onDone={() => {
            setMode({ kind: "list" });
            refresh();
          }}
        />
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex justify-end">
        <Button onClick={() => setMode({ kind: "edit" })}>Nouvelle règle</Button>
      </div>
      {error && <p className="text-sm text-destructive">{error}</p>}
      {rules?.length === 0 && (
        <p className="text-muted-foreground">Aucune règle pour l'instant. Créez-en une pour commencer.</p>
      )}
      {rules?.map((rule) => (
        <Card key={rule.id}>
          <CardContent className="flex items-center gap-4">
            <Switch
              aria-label={`Activer « ${rule.name} »`}
              checked={rule.enabled}
              onCheckedChange={() => toggle(rule)}
            />
            <div className="flex-1">
              <div className="font-medium">{rule.name}</div>
              <div className="text-sm text-muted-foreground">
                {triggerSummary(rule.trigger)} → {rule.flow.nodes.map((n) => lookOf(rule, n.id).title).join(", ")}
              </div>
            </div>
            {rule.enabled && rule.id !== null && !isSystemTrigger(rule.trigger) && (
              <Button variant="outline" onClick={() => setToRun(rule)}>
                Exécuter maintenant
              </Button>
            )}
            <Button variant="outline" onClick={() => setMode({ kind: "edit", rule })}>
              Modifier
            </Button>
            <Button variant="destructive" onClick={() => setToDelete(rule)}>
              Supprimer
            </Button>
          </CardContent>
        </Card>
      ))}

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
