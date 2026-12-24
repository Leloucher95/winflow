import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { ArrowLeftIcon, PlayIcon, XIcon } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { closeWindow, converterName, onWindowClose, saveRule, simulateRule } from "../../api";
import type { Rule } from "../../bindings/Rule";
import type { Simulation } from "../../bindings/Simulation";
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
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { freshId, mapWalk, OUT, target, TRIGGER, type StepKind } from "../../lib/flow";
import { mergeKey, ruleDraftReducer, type PortRef } from "../../lib/ruleDraft";
import { emptyRule } from "../../lib/rules";
import { useUndoable } from "../../lib/undoable";
import { isSystemTrigger, validateRule } from "../../lib/validate";
import { FlowCanvas } from "./FlowCanvas";
import { StepLibrary } from "./StepLibrary";
import { StepPanel } from "./StepPanel";
import { TestResult } from "./TestResult";

/** What the panel shows: a step to set, a place where to add one, or nothing. */
type PanelView = { step: string } | { add: PortRef } | null;

/** On the canvas, or nowhere: elsewhere Suppr belongs to what has the focus. */
const onCanvas = (target: EventTarget | null) =>
  target === document.body || (target instanceof Element && target.closest(".react-flow") !== null);

const isTyping = (target: EventTarget | null) =>
  target instanceof HTMLElement && (target.matches("input:not([type=radio]):not([type=checkbox]), textarea") || target.isContentEditable);

const WALK_MS = 350;

/** Without a browser setting to ask, no animation. */
const reducedMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? true;

/** The canvas, its panel, and the draft they edit. */
export function RuleEditor({
  initial,
  onDone,
  onCancel,
}: {
  initial?: Rule;
  onDone: (saved: Rule) => void;
  onCancel: () => void;
}) {
  const { state: rule, dispatch, undo, redo, dirty } = useUndoable(ruleDraftReducer, initial ?? emptyRule(), mergeKey);
  const [view, setView] = useState<PanelView>(initial ? null : { step: TRIGGER });
  const [saving, setSaving] = useState(false);
  /** What the person is leaving with unsaved changes: the editor, or Winflow. */
  const [leaving, setLeaving] = useState<"editor" | "window" | null>(null);
  /** Problems show once a save (or a test) has been tried, then follow the draft. */
  const [checked, setChecked] = useState(false);
  /** Refusals of the backend, for the draft it was given. */
  const [refused, setRefused] = useState<{ rule: Rule; messages: string[] } | null>(null);
  /** The last test, for the draft it was run on, and how many of its steps are lit. */
  const [test, setTest] = useState<{ rule: Rule; result: Simulation; lit: number } | null>(null);
  const [hasConverter, setHasConverter] = useState<boolean | null>(null);
  const nameId = useId();

  const problems = useMemo(() => (checked ? validateRule(rule) : []), [checked, rule]);
  const tested = test?.rule === rule ? test : null;
  const walk = useMemo(() => tested && mapWalk(tested.result.steps.slice(0, tested.lit)), [tested]);
  const problemIds = useMemo(() => {
    const ids = new Set(problems.flatMap((p) => p.nodeId ?? []));
    if (tested?.result.error) {
      // The step that would fail comes right after the last planned one.
      const { steps } = tested.result;
      const last = steps.length > 0 ? steps[steps.length - 1] : null;
      const failing = target(rule.flow, last?.nodeId ?? TRIGGER, last?.port ?? OUT);
      if (failing !== null) ids.add(failing);
    }
    return ids;
  }, [problems, tested, rule.flow]);
  const messages = refused?.rule === rule ? refused.messages : [];

  // The step shown may be gone after a deletion or an undo.
  const selected =
    view && "step" in view && (view.step === TRIGGER || rule.flow.nodes.some((n) => n.id === view.step)) ? view.step : null;
  const adding =
    view && "add" in view && (view.add.from === TRIGGER || rule.flow.nodes.some((n) => n.id === view.add.from)) ? view.add : null;

  useEffect(() => {
    converterName()
      .then((name) => setHasConverter(name !== null))
      .catch(() => setHasConverter(false));
  }, []);

  const walking = tested !== null && tested.lit < tested.result.steps.length;
  useEffect(() => {
    if (!walking) return;
    const timer = setInterval(() => setTest((t) => t && { ...t, lit: t.lit + 1 }), WALK_MS);
    return () => clearInterval(timer);
  }, [walking]);

  const select = useCallback((id: string | null) => setView(id === null ? null : { step: id }), []);
  const startAdding = useCallback((at: PortRef) => setView({ add: at }), []);
  const removeStep = useCallback(
    (id: string) => {
      dispatch({ type: "remove", id });
      setView(null);
    },
    [dispatch],
  );

  useEffect(() => {
    if (leaving) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") return setView(null);
      if (isTyping(e.target)) return; // the field's own deletion and undo
      const key = e.key.toLowerCase();
      if (e.key === "Delete" && onCanvas(e.target) && selected !== null && selected !== TRIGGER) removeStep(selected);
      else if (e.ctrlKey && (key === "y" || (key === "z" && e.shiftKey))) redo();
      else if (e.ctrlKey && key === "z") undo();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [leaving, selected, removeStep, undo, redo]);

  useEffect(() => {
    if (!dirty) return;
    const listening = onWindowClose(() => setLeaving("window"));
    const onReload = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", onReload);
    return () => {
      void listening.then((stop) => stop());
      window.removeEventListener("beforeunload", onReload);
    };
  }, [dirty]);

  function add(kind: StepKind, at: PortRef) {
    const id = freshId(rule.flow);
    dispatch({ type: "insert", id, kind, at });
    setView({ step: id });
  }

  /** Shows the problems of the draft; `false` when it has some. */
  function check(): boolean {
    setChecked(true);
    setRefused(null);
    if (rule.name.trim() === "") document.getElementById(nameId)?.focus();
    return validateRule(rule).length === 0;
  }

  async function runTest() {
    setTest(null);
    if (!check()) return;
    const { trigger } = rule;
    const file = await open({
      directory: false,
      multiple: false,
      defaultPath: trigger.type === "idle" ? undefined : trigger.folders.find(Boolean),
    });
    if (typeof file !== "string") return;
    try {
      const result = await simulateRule(rule, file);
      setTest({ rule, result, lit: reducedMotion() ? result.steps.length : 0 });
    } catch (e) {
      setRefused({ rule, messages: String(e).split("\n") });
    }
  }

  async function save() {
    if (!check()) return;
    setSaving(true);
    try {
      onDone(await saveRule(rule));
    } catch (e) {
      setRefused({ rule, messages: String(e).split("\n") });
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex items-center gap-3 border-b px-3 py-2">
        <Button type="button" variant="ghost" size="icon" aria-label="Retour aux règles" onClick={() => (dirty ? setLeaving("editor") : onCancel())}>
          <ArrowLeftIcon aria-hidden="true" />
        </Button>
        <Input
          id={nameId}
          aria-label="Nom de la règle"
          placeholder="Nom de la règle"
          className="max-w-md flex-1 font-medium"
          value={rule.name}
          onChange={(e) => dispatch({ type: "setName", name: e.target.value })}
        />
        <label className="flex items-center gap-2 text-sm">
          <Switch checked={rule.enabled} onCheckedChange={(enabled) => dispatch({ type: "setEnabled", enabled })} />
          Active
        </label>
        <div className="ml-auto flex gap-2">
          <Button type="button" variant="outline" onClick={runTest}>
            <PlayIcon aria-hidden="true" />
            Tester
          </Button>
          <Button type="button" onClick={save} disabled={saving}>
            Enregistrer
          </Button>
        </div>
      </header>

      {(problems.length > 0 || messages.length > 0) && (
        <ul role="alert" className="flex max-h-28 flex-col gap-0.5 overflow-auto border-b bg-destructive/10 px-4 py-2 text-sm text-destructive">
          {problems.map((p) => (
            <li key={`${p.nodeId}:${p.message}`}>
              {p.nodeId === null ? (
                p.message
              ) : (
                <button type="button" className="text-left underline underline-offset-2" onClick={() => select(p.nodeId)}>
                  {p.message}
                </button>
              )}
            </li>
          ))}
          {messages.map((m) => (
            <li key={m}>{m}</li>
          ))}
        </ul>
      )}

      <div className="relative flex min-h-0 flex-1">
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="min-h-0 flex-1">
            <FlowCanvas
              rule={rule}
              selected={selected}
              panelOpen={selected !== null || adding !== null}
              problemIds={problemIds}
              walk={walk}
              onSelect={select}
              onInsert={startAdding}
              onUndo={undo}
              onRedo={redo}
              dispatch={dispatch}
            />
          </div>
          {tested && <TestResult result={tested.result} trigger={rule.trigger} onClose={() => setTest(null)} />}
        </div>
        {(selected !== null || adding !== null) && (
          <aside
            aria-label={selected !== null ? "Réglages de l'étape" : "Ajouter une étape"}
            className="relative w-84 shrink-0 overflow-y-auto border-l bg-background p-4 max-[1000px]:absolute max-[1000px]:inset-y-0 max-[1000px]:right-0 max-[1000px]:shadow-lg"
          >
            <Button type="button" variant="ghost" size="icon-sm" className="absolute top-3 right-3" aria-label="Fermer le panneau" onClick={() => setView(null)}>
              <XIcon aria-hidden="true" />
            </Button>
            {adding !== null && (
              <>
                <h2 className="mb-4 font-medium">Ajouter une étape</h2>
                <StepLibrary
                  system={isSystemTrigger(rule.trigger)}
                  hasNext={target(rule.flow, adding.from, adding.port) !== null}
                  hasPower={rule.flow.nodes.some((n) => n.kind.type === "action" && n.kind.action.type === "power")}
                  onPick={(kind) => add(kind, adding)}
                />
              </>
            )}
            {selected !== null && (
              <StepPanel
                key={selected}
                rule={rule}
                selected={selected}
                problems={problems.filter((p) => p.nodeId === selected)}
                hasConverter={hasConverter}
                dispatch={dispatch}
                onSelect={select}
                onDelete={() => removeStep(selected)}
              />
            )}
          </aside>
        )}
      </div>

      <AlertDialog open={leaving !== null} onOpenChange={(open) => !open && setLeaving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Quitter sans enregistrer ?</AlertDialogTitle>
            <AlertDialogDescription>Les changements faits depuis l'ouverture seront perdus.</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Continuer l'édition</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => (leaving === "window" ? void closeWindow() : onCancel())}
            >
              Quitter
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
