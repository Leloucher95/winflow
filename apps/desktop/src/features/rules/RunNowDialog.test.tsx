import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { Rule } from "../../bindings/Rule";
import type { Simulation } from "../../bindings/Simulation";
import { RunNowDialog } from "./RunNowDialog";
import { line, move, watch } from "../../test/flows";

vi.mock("../../api", () => ({
  previewRunNow: vi.fn(),
  runNow: vi.fn(),
  agentStatus: vi.fn(),
}));

const mocked = vi.mocked(api);

afterEach(() => vi.clearAllMocks());

const rule: Rule = {
  id: 7,
  name: "Comics",
  enabled: true,
  trigger: watch("C:\\Entree"),
  flow: line(move("C:\\Classes")),
};

function sim(name: string, final: string): Simulation {
  return {
    file: `C:\\Entree\\${name}`,
    matched: true,
    steps: [],
    finalPath: final,
    error: null,
  } as Simulation;
}

const a = sim("a.zip", "C:\\Classes\\a.cbz");
const b = sim("b.zip", "C:\\Classes\\b.cbz");

test("aperçu puis confirmation lance runNow avec les fichiers", async () => {
  mocked.previewRunNow.mockResolvedValue({ matched: [a, b], unmatched: 1, unreadable: [] });
  mocked.runNow.mockResolvedValue({ enqueued: 1, skipped: 1 });
  mocked.agentStatus.mockResolvedValue(null);
  const user = userEvent.setup();
  render(<RunNowDialog rule={rule} onClose={() => {}} />);
  expect(await screen.findByText("2 fichier(s) du dossier correspondent à la règle :")).toBeInTheDocument();
  expect(screen.getByText("Exécuter « Comics » maintenant")).toBeInTheDocument();
  expect(screen.getByText("a.zip → C:\\Classes\\a.cbz")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Annuler" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Fermer" })).toBeNull();
  expect(screen.getByText("1 autre(s) fichier(s) ne correspondent pas aux conditions.")).toBeInTheDocument();
  expect(screen.getByText("Simulation : aucun fichier n'a été modifié.")).toBeInTheDocument();
  expect(mocked.previewRunNow).toHaveBeenCalledWith(7);
  await user.click(screen.getByRole("button", { name: "Traiter 2 fichier(s)" }));
  await waitFor(() => expect(mocked.runNow).toHaveBeenCalledWith(7, [a.file, b.file]));
  expect(
    await screen.findByText(
      "1 fichier(s) mis en file d'attente. 1 ignoré(s) : déjà en file ou déjà traité(s). Ils seront traités au démarrage de l'agent.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Fermer" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Annuler" })).toBeNull();
});

test("ligne en erreur affichée avec son message", async () => {
  const bad = { ...sim("c.zip", ""), finalPath: null, error: "Disque plein" } as Simulation;
  mocked.previewRunNow.mockResolvedValue({ matched: [bad], unmatched: 0, unreadable: [] });
  render(<RunNowDialog rule={rule} onClose={() => {}} />);
  expect(await screen.findByText("c.zip : Disque plein")).toBeInTheDocument();
});

test("agent démarré : pas de mention de démarrage", async () => {
  mocked.previewRunNow.mockResolvedValue({ matched: [a], unmatched: 0, unreadable: [] });
  mocked.runNow.mockResolvedValue({ enqueued: 1, skipped: 0 });
  mocked.agentStatus.mockResolvedValue({ pause: null } as never);
  const user = userEvent.setup();
  render(<RunNowDialog rule={rule} onClose={() => {}} />);
  await user.click(await screen.findByRole("button", { name: "Traiter 1 fichier(s)" }));
  const msg = await screen.findByText(/mis en file d'attente/);
  expect(msg.textContent).toBe("1 fichier(s) mis en file d'attente.");
});

test("en pause : les fichiers seront traités à la reprise", async () => {
  mocked.previewRunNow.mockResolvedValue({ matched: [a], unmatched: 0, unreadable: [] });
  mocked.runNow.mockResolvedValue({ enqueued: 1, skipped: 0 });
  mocked.agentStatus.mockResolvedValue({ pause: { until: null } } as never);
  const user = userEvent.setup();
  render(<RunNowDialog rule={rule} onClose={() => {}} />);
  await user.click(await screen.findByRole("button", { name: "Traiter 1 fichier(s)" }));
  expect(
    await screen.findByText(
      "1 fichier(s) mis en file d'attente. Winflow est en pause : ils seront traités à la reprise.",
    ),
  ).toBeInTheDocument();
});

test.each([[[a]], [[]]])("les dossiers illisibles sont nommés, qu'il y ait des fichiers ou non", async (matched) => {
  mocked.previewRunNow.mockResolvedValue({ matched, unmatched: 0, unreadable: ["D:\\Photos", "E:\\Scans"] });
  render(<RunNowDialog rule={rule} onClose={() => {}} />);
  expect(await screen.findByText("Dossier illisible, ignoré : D:\\Photos")).toBeInTheDocument();
  expect(screen.getByText("Dossier illisible, ignoré : E:\\Scans")).toBeInTheDocument();
});

test("rien n'est mis en file : rien n'est promis pour la reprise", async () => {
  mocked.previewRunNow.mockResolvedValue({ matched: [a], unmatched: 0, unreadable: [] });
  mocked.runNow.mockResolvedValue({ enqueued: 0, skipped: 1 });
  mocked.agentStatus.mockResolvedValue({ pause: { until: null } } as never);
  const user = userEvent.setup();
  render(<RunNowDialog rule={rule} onClose={() => {}} />);
  await user.click(await screen.findByRole("button", { name: "Traiter 1 fichier(s)" }));
  const msg = await screen.findByText(/mis en file d'attente/);
  expect(msg.textContent).toBe("0 fichier(s) mis en file d'attente. 1 ignoré(s) : déjà en file ou déjà traité(s).");
});

test("plusieurs dossiers : les textes le disent", async () => {
  const several = { ...rule, trigger: watch("C:\\Entree", "D:\\Photos") };
  mocked.previewRunNow.mockResolvedValueOnce({ matched: [a], unmatched: 0, unreadable: [] });
  const { unmount } = render(<RunNowDialog rule={several} onClose={() => {}} />);
  expect(screen.getByText("Analyse des dossiers…")).toBeInTheDocument();
  expect(await screen.findByText("1 fichier(s) des dossiers correspondent à la règle :")).toBeInTheDocument();
  unmount();
  mocked.previewRunNow.mockResolvedValueOnce({ matched: [], unmatched: 0, unreadable: [] });
  render(<RunNowDialog rule={several} onClose={() => {}} />);
  expect(await screen.findByText("Aucun fichier des dossiers ne correspond à la règle.")).toBeInTheDocument();
});

test("aperçu vide : message et seulement Fermer", async () => {
  mocked.previewRunNow.mockResolvedValue({ matched: [], unmatched: 0, unreadable: [] });
  render(<RunNowDialog rule={rule} onClose={() => {}} />);
  expect(await screen.findByText("Aucun fichier du dossier ne correspond à la règle.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Fermer" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /Traiter/ })).toBeNull();
});

test("aperçu en erreur : message affiché sans bouton Traiter", async () => {
  const cap = "Plus de 1000 fichiers dans ce dossier : affinez la règle ou choisissez un sous-dossier.";
  mocked.previewRunNow.mockRejectedValue(cap);
  render(<RunNowDialog rule={rule} onClose={() => {}} />);
  expect(await screen.findByText(cap)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /Traiter/ })).toBeNull();
});

test("pendant l'exécution, annuler est désactivé et Échap ne ferme pas", async () => {
  mocked.previewRunNow.mockResolvedValue({ matched: [a], unmatched: 0, unreadable: [] });
  mocked.runNow.mockReturnValue(new Promise(() => {}));
  const onClose = vi.fn();
  const user = userEvent.setup();
  render(<RunNowDialog rule={rule} onClose={onClose} />);
  await user.click(await screen.findByRole("button", { name: "Traiter 1 fichier(s)" }));
  await waitFor(() => expect(mocked.runNow).toHaveBeenCalled());
  expect(screen.getByRole("button", { name: "Annuler" })).toBeDisabled();
  await user.keyboard("{Escape}");
  expect(onClose).not.toHaveBeenCalled();
});
