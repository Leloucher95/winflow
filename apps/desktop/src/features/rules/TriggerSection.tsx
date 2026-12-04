import { useId } from "react";
import type { Dispatch } from "react";
import type { Trigger } from "../../bindings/Trigger";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { FolderField } from "../../lib/kinds";
import type { RuleDraftAction } from "../../lib/ruleDraft";

export function TriggerSection({ trigger, dispatch }: { trigger: Trigger; dispatch: Dispatch<RuleDraftAction> }) {
  const recursiveId = useId();
  // The other triggers get their forms in a later task.
  if (trigger.type !== "fileAppeared") return null;
  return (
    <Card>
      <CardHeader>
        <CardTitle>Quand</CardTitle>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        <FolderField
          label="Quand un fichier apparaît dans"
          value={trigger.folder}
          onChange={(folder) => dispatch({ type: "setTrigger", trigger: { ...trigger, folder } })}
        />
        <div className="flex items-center gap-2">
          <Checkbox
            id={recursiveId}
            checked={trigger.recursive}
            onCheckedChange={(v) => dispatch({ type: "setTrigger", trigger: { ...trigger, recursive: v === true } })}
          />
          <Label htmlFor={recursiveId}>Inclure les sous-dossiers</Label>
        </div>
      </CardContent>
    </Card>
  );
}
