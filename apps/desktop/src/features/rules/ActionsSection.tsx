import type { Dispatch } from "react";
import type { Action } from "../../bindings/Action";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ACTION_KINDS, actionKind } from "../../lib/kinds";
import type { ActionType } from "../../lib/defaults";
import type { RuleDraftAction } from "../../lib/ruleDraft";

export const NO_CONVERTER = "Aucun convertisseur trouvé : installez Word ou LibreOffice";

export function ActionsSection({
  actions,
  dispatch,
  hasConverter,
}: {
  actions: Action[];
  dispatch: Dispatch<RuleDraftAction>;
  /** `null` while unknown. */
  hasConverter: boolean | null;
}) {
  const needsConverter = actions.some((a) => a.type === "convertToPdf");
  return (
    <Card>
      <CardHeader>
        <CardTitle>Alors</CardTitle>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {actions.map((action, index) => {
          const kind = actionKind(action);
          return (
            <div key={index} className="flex flex-col gap-2 rounded-lg border p-3">
              <div className="flex items-center justify-between">
                <span className="font-medium">
                  {index + 1}. {kind.label}
                </span>
                <div className="flex gap-1">
                  <Button
                    type="button"
                    variant="ghost"
                    aria-label="Monter"
                    disabled={index === 0}
                    onClick={() => dispatch({ type: "moveAction", index, direction: -1 })}
                  >
                    ↑
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    aria-label="Descendre"
                    disabled={index === actions.length - 1}
                    onClick={() => dispatch({ type: "moveAction", index, direction: 1 })}
                  >
                    ↓
                  </Button>
                  <Button type="button" variant="ghost" onClick={() => dispatch({ type: "removeAction", index })}>
                    Retirer
                  </Button>
                </div>
              </div>
              <kind.Form value={action} onChange={(a) => dispatch({ type: "updateAction", index, action: a })} />
            </div>
          );
        })}

        {needsConverter && hasConverter === false && <p className="text-sm text-destructive">{NO_CONVERTER}</p>}

        <NativeSelect
          aria-label="Ajouter une action"
          value=""
          onChange={(e) => {
            if (e.target.value) dispatch({ type: "addAction", kind: e.target.value as ActionType });
          }}
        >
          <NativeSelectOption value="">Ajouter une action</NativeSelectOption>
          {(Object.keys(ACTION_KINDS) as ActionType[]).map((kind) => (
            <NativeSelectOption key={kind} value={kind}>
              {ACTION_KINDS[kind].label}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </CardContent>
    </Card>
  );
}
