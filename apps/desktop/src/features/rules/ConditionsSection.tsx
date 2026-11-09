import type { Dispatch } from "react";
import type { Condition } from "../../bindings/Condition";
import type { MatchMode } from "../../bindings/MatchMode";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { CONDITION_KINDS, conditionKind } from "../../lib/kinds";
import type { ConditionType } from "../../lib/defaults";
import type { RuleDraftAction } from "../../lib/ruleDraft";

export function ConditionsSection({
  matchMode,
  conditions,
  dispatch,
}: {
  matchMode: MatchMode;
  conditions: Condition[];
  dispatch: Dispatch<RuleDraftAction>;
}) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Si</CardTitle>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        <NativeSelect
          aria-label="Mode de combinaison"
          value={matchMode}
          onChange={(e) => dispatch({ type: "setMatchMode", matchMode: e.target.value as MatchMode })}
        >
          <NativeSelectOption value="all">Toutes les conditions</NativeSelectOption>
          <NativeSelectOption value="any">Au moins une condition</NativeSelectOption>
        </NativeSelect>

        {conditions.map((condition, index) => {
          const { Form } = conditionKind(condition);
          return (
            <div key={index} className="flex items-end gap-2 rounded-lg border p-3">
              <div className="flex-1">
                <Form value={condition} onChange={(c) => dispatch({ type: "updateCondition", index, condition: c })} />
              </div>
              <Button type="button" variant="ghost" onClick={() => dispatch({ type: "removeCondition", index })}>
                Retirer
              </Button>
            </div>
          );
        })}

        <NativeSelect
          aria-label="Ajouter une condition"
          value=""
          onChange={(e) => {
            if (e.target.value) dispatch({ type: "addCondition", kind: e.target.value as ConditionType });
          }}
        >
          <NativeSelectOption value="">Ajouter une condition</NativeSelectOption>
          {(Object.keys(CONDITION_KINDS) as ConditionType[]).map((kind) => (
            <NativeSelectOption key={kind} value={kind}>
              {CONDITION_KINDS[kind].label}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </CardContent>
    </Card>
  );
}
