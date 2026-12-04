// Draft state of the rule being edited, without React (spec §14.3): a future graph view reuses it as is.
import type { Action } from "../bindings/Action";
import type { Condition } from "../bindings/Condition";
import type { MatchMode } from "../bindings/MatchMode";
import type { Rule } from "../bindings/Rule";
import type { Trigger } from "../bindings/Trigger";
import { ACTION_DEFAULTS, CONDITION_DEFAULTS, isSystemTrigger, type ActionType, type ConditionType } from "./defaults";

export type RuleDraftAction =
  | { type: "setName"; name: string }
  | { type: "setEnabled"; enabled: boolean }
  | { type: "setTrigger"; trigger: Trigger }
  | { type: "setMatchMode"; matchMode: MatchMode }
  | { type: "addCondition"; kind: ConditionType }
  | { type: "updateCondition"; index: number; condition: Condition }
  | { type: "removeCondition"; index: number }
  | { type: "addAction"; kind: ActionType }
  | { type: "updateAction"; index: number; action: Action }
  | { type: "moveAction"; index: number; direction: -1 | 1 }
  | { type: "removeAction"; index: number };

function replaceAt<T>(items: T[], index: number, value: T): T[] {
  return items.map((item, i) => (i === index ? value : item));
}

function removeAt<T>(items: T[], index: number): T[] {
  return items.filter((_, i) => i !== index);
}

/** Pure: always returns a new rule, never mutates its input. */
export function ruleDraftReducer(rule: Rule, action: RuleDraftAction): Rule {
  switch (action.type) {
    case "setName":
      return { ...rule, name: action.name };
    case "setEnabled":
      return { ...rule, enabled: action.enabled };
    case "setTrigger":
      // A system trigger hides the conditions: none may stay behind to block the save.
      return isSystemTrigger(action.trigger)
        ? { ...rule, trigger: action.trigger, conditions: [] }
        : { ...rule, trigger: action.trigger };
    case "setMatchMode":
      return { ...rule, matchMode: action.matchMode };
    case "addCondition":
      return { ...rule, conditions: [...rule.conditions, CONDITION_DEFAULTS[action.kind]()] };
    case "updateCondition":
      return { ...rule, conditions: replaceAt(rule.conditions, action.index, action.condition) };
    case "removeCondition":
      return { ...rule, conditions: removeAt(rule.conditions, action.index) };
    case "addAction":
      return { ...rule, actions: [...rule.actions, ACTION_DEFAULTS[action.kind]()] };
    case "updateAction":
      return { ...rule, actions: replaceAt(rule.actions, action.index, action.action) };
    case "removeAction":
      return { ...rule, actions: removeAt(rule.actions, action.index) };
    case "moveAction": {
      const target = action.index + action.direction;
      if (target < 0 || target >= rule.actions.length) return { ...rule };
      const actions = [...rule.actions];
      [actions[action.index], actions[target]] = [actions[target], actions[action.index]];
      return { ...rule, actions };
    }
  }
}
