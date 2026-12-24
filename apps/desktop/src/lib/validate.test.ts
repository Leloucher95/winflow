import { replaceNote } from "./defaults";
import { expect, test } from "vitest";
import { emptyRule } from "./rules";
import type { Condition } from "../bindings/Condition";
import type { Rule } from "../bindings/Rule";
import { act, branch, edge, ext, line, move, ruleWith, tri, watch } from "../test/flows";
import { isAbsoluteWindowsPath, validateRule } from "./validate";

const messages = (rule: Rule) => validateRule(rule).map((p) => p.message);

test("règle vide → messages de la spec", () => {
  expect(messages(emptyRule())).toEqual([
    "Le nom de la règle est obligatoire.",
    "Le dossier surveillé doit être un chemin absolu.",
    "Ajoutez au moins une action.",
  ]);
});

test("chemins absolus Windows acceptés", () => {
  expect(isAbsoluteWindowsPath("C:\\Users\\x")).toBe(true);
  expect(isAbsoluteWindowsPath("\\\\nas\\partage")).toBe(true);
  expect(isAbsoluteWindowsPath("dossier")).toBe(false);
});

test("destination relative et double conversion signalées", () => {
  const rule = {
    ...emptyRule(),
    name: "R",
    trigger: watch("C:\\in"),
    flow: line(
      { type: "copy", destination: "drive" },
      { type: "convertToPdf", keepSource: true },
      { type: "convertToPdf", keepSource: true }),
  };
  expect(messages(rule)).toEqual([
    "La destination doit être un chemin absolu.",
    "Une seule conversion PDF par chemin.",
  ]);
});

test("extension cible vide signalée", () => {
  const rule = {
    ...emptyRule(),
    name: "BD",
    trigger: watch("C:\\in"),
    flow: line({ type: "changeExtension", extension: " . " }),
  };
  expect(messages(rule)).toEqual(["Indiquez la nouvelle extension."]);
});

test("extension cible : point initial accepté, caractère interdit signalé", () => {
  const base = { ...emptyRule(), name: "BD", trigger: watch("C:\\in") };
  expect(messages({ ...base, flow: line({ type: "changeExtension", extension: ".CBZ" }) })).toEqual([]);
  expect(messages({ ...base, flow: line({ type: "changeExtension", extension: "c/z" }) })).toEqual([
    "Extension invalide : c/z",
  ]);
});

test("extension cible : espace après le point retiré comme côté store", () => {
  const base = { ...emptyRule(), name: "BD", trigger: watch("C:\\in") };
  expect(messages({ ...base, flow: line({ type: "changeExtension", extension: ". cbz" }) })).toEqual([]);
});

test("déclencheurs système : messages de la spec", () => {
  const base = { ...emptyRule(), name: "R" };
  const at = (over: object) => ({
    ...base,
    trigger: { type: "atTime" as const, time: "23:00", days: [], date: null, folders: [] as string[], recursive: false, ...over },
  });
  const shutdown = { type: "power" as const, mode: "shutdown" as const, countdownSecs: 60 };
  expect(messages({ ...at({}), flow: line(shutdown) })).toEqual([]);
  expect(messages({ ...at({ time: "25:00", date: "2026-13-01" }), flow: line(shutdown) })).toEqual([
    "Heure invalide : utilisez HH:MM.",
    "Date invalide : utilisez AAAA-MM-JJ.",
  ]);
  expect(
    messages({
      ...base,
      trigger: { type: "idle", minutes: 4, maxNetworkKibPerS: null, maxCpuPercent: 101 },
      flow: line({ ...shutdown, countdownSecs: 10 }, { type: "notify", title: "a", body: "b" }),
    }),
  ).toEqual([
    "La durée d'inactivité doit être d'au moins 5 minutes.",
    "Le seuil processeur doit être entre 1 et 100 %.",
    "Cette règle ne porte sur aucun fichier : l'action « Notifier » n'est pas possible.",
    "Le compte à rebours doit être entre 30 et 600 secondes.",
    "L'action « Éteindre / redémarrer / veille » doit être la dernière.",
  ]);
  expect(messages({ ...at({ folders: ["rel"] }), flow: line(shutdown) })).toEqual([
    "Le dossier surveillé doit être un chemin absolu.",
  ]);
  // With a folder, file actions are fine.
  expect(
    messages({ ...at({ folders: ["C:\\in"] }), flow: line({ type: "convertToPdf", keepSource: true }) }),
  ).toEqual([]);
});

test("script : vide ou délai hors bornes, et permis sans fichier", () => {
  const base = { ...emptyRule(), name: "R", trigger: { type: "idle" as const, minutes: 10, maxNetworkKibPerS: null, maxCpuPercent: null } };
  const script = (s: string, t: number) => ({ type: "runScript" as const, script: s, timeoutSecs: t });
  expect(messages({ ...base, flow: line(script("Get-Date", 300)) })).toEqual([]);
  expect(messages({ ...base, flow: line(script("  ", 0)) })).toEqual([
    "Le script est vide.",
    "Délai du script : entre 1 et 3600 secondes.",
  ]);
  expect(messages({ ...base, flow: line(script("x", 3601)) })).toEqual(["Délai du script : entre 1 et 3600 secondes."]);
});

const problems = (flow: Rule["flow"], over: Partial<Rule> = {}) => validateRule(ruleWith(flow, over));

test("un flux à branches est valide, Sinon libre et jonction compris", () => {
  expect(problems(tri())).toEqual([]);
});

test("chaque problème désigne son étape", () => {
  const flow = tri();
  flow.nodes[1] = act("n2", move("relatif"));
  flow.nodes[2] = act("n3", { type: "changeExtension", extension: "" });
  expect(problems(flow)).toEqual([
    { nodeId: "n2", message: "La destination doit être un chemin absolu." },
    { nodeId: "n3", message: "Indiquez la nouvelle extension." },
  ]);
  // Said once, whatever the number of wrong folders; no folder at all is wrong too.
  for (const trigger of [watch("relatif"), watch("C:\\in", "relatif", ""), watch()]) {
    expect(problems(tri(), { trigger })).toEqual([
      { nodeId: "trigger", message: "Le dossier surveillé doit être un chemin absolu." },
    ]);
  }
  expect(problems(tri(), { trigger: watch("C:\\in", "D:\\Telegram") })).toEqual([]);
  expect(problems(tri(), { name: " " })).toEqual([{ nodeId: null, message: "Le nom de la règle est obligatoire." }]);
});

test("étape non reliée", () => {
  const flow = tri();
  flow.edges = flow.edges.filter((e) => e.to !== "n2");
  flow.nodes.push(branch("n5", [["c1", "X", ext("a")]]));
  expect(problems(flow)).toEqual([
    { nodeId: "n2", message: "L'étape « Déplacer vers » n'est reliée à rien." },
    { nodeId: "n5", message: "L'étape « Embranchement » n'est reliée à rien." },
  ]);
});

test("cas sans nom ou sans condition", () => {
  const flow = tri();
  const kind = flow.nodes[0].kind;
  if (kind.type !== "branch") throw new Error("embranchement attendu");
  kind.cases[0].label = " ";
  kind.cases[1].conditions = [];
  expect(problems(flow)).toEqual([
    { nodeId: "n1", message: "Donnez un nom à chaque cas." },
    { nodeId: "n1", message: "Le cas « Factures » n'a aucune condition." },
  ]);
});

test("une condition vide est refusée : elle serait toujours fausse, ou toujours vraie", () => {
  const blank: Condition[] = [
    { type: "extension", anyOf: [] },
    { type: "nameContains", text: "", caseSensitive: false },
    { type: "nameGlob", pattern: "" },
    { type: "archiveContent", anyOf: [], only: true },
  ];
  for (const condition of blank) {
    const flow = line(move("C:\\a"));
    flow.nodes.push(branch("b", [["c1", "Images", condition]]));
    flow.edges = [edge("trigger", "out", "b"), edge("b", "c1", "n1")];
    expect(problems(flow)).toEqual([{ nodeId: "b", message: "Le cas « Images » a une condition vide." }]);
  }
});

test("un embranchement demande un fichier", () => {
  const idle = { type: "idle" as const, minutes: 10, maxNetworkKibPerS: null, maxCpuPercent: null };
  expect(problems(tri(), { trigger: idle })[0]).toEqual({
    nodeId: "n1",
    message: "Cette règle ne porte sur aucun fichier : l'embranchement n'est pas possible.",
  });
});

test("une conversion PDF par chemin, une extinction par règle", () => {
  const pdf = { type: "convertToPdf" as const, keepSource: true };
  const flow = tri();
  flow.nodes[1] = act("n2", pdf);
  flow.nodes[2] = act("n3", pdf);
  expect(problems(flow)).toEqual([]);
  flow.nodes[3] = act("n4", pdf);
  expect(problems(flow)).toEqual([{ nodeId: "n4", message: "Une seule conversion PDF par chemin." }]);

  const off = { type: "power" as const, mode: "shutdown" as const, countdownSecs: 60 };
  const two = tri();
  two.nodes[3] = act("n4", off);
  two.nodes.push(act("n5", off));
  two.edges.push(edge("n1", "else", "n5"));
  expect(problems(two)).toEqual([
    { nodeId: "n5", message: "Une seule action « Éteindre / redémarrer / veille » par règle." },
  ]);
});

test("décompresser et compresser demandent un fichier", () => {
  const idle = { type: "idle" as const, minutes: 10, maxNetworkKibPerS: null, maxCpuPercent: null };
  const flow = line({ type: "extract" }, { type: "compress", keepSource: true });
  expect(problems(flow)).toEqual([]);
  expect(problems(flow, { trigger: idle }).map((p) => p.message)).toEqual([
    "Cette règle ne porte sur aucun fichier : l'action « Décompresser » n'est pas possible.",
    "Cette règle ne porte sur aucun fichier : l'action « Compresser en .zip » n'est pas possible.",
  ]);
});

test("la note de remplacement ne concerne que les règles qui remplacent", () => {
  const trigger = (changes: boolean, replace: boolean): Rule["trigger"] => ({ type: "fileAppeared", folders: ["C:\\in"], recursive: false, changes, replace });
  expect(replaceNote(trigger(true, true))).toMatch(/sera remplacé/);
  expect(replaceNote(trigger(true, false))).toBe("");
  expect(replaceNote(trigger(false, true))).toBe("");
});
