# Winflow

Moteur d'automatisation **local** pour Windows : *quand* un fichier apparaît dans un dossier, *si* il remplit vos conditions, *alors* Winflow le renomme, le déplace, le copie, le convertit en PDF et vous prévient, en arrière-plan, sans cloud et sans compte.

> Statut : conception terminée, implémentation v1 à venir. Projet personnel.

## Exemple

> Un document Word arrive dans `Entrée` → converti en PDF → renommé `2026-03-05_Compte rendu.pdf` → classé dans `Classés` → copié dans le dossier Google Drive → notification Windows.

## Documents

| Fichier | Rôle |
|---|---|
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Spécification : périmètre, modèle de données, sémantique d'exécution, décisions techniques, pièges Windows. **Source de vérité.** |
| [docs/superpowers/plans/2026-11-09-winflow-v1.md](docs/superpowers/plans/2026-11-09-winflow-v1.md) | Plan d'implémentation en 15 tâches TDD : fichiers, interfaces, tests, commandes. |
| [docs/PROMPT.md](docs/PROMPT.md) | Prompt de lancement à donner à un agent de code (Claude Code) pour exécuter le plan. |

## Architecture en bref

```
crates/core      moteur pur : règles, conditions, gabarits, actions   (testable sous Linux)
crates/store     SQLite : règles + historique
crates/ipc       UI ⇄ agent via named pipe (Ping / Status / Reload)
crates/platform  Windows : toasts, démarrage auto, conversion Word/LibreOffice
crates/agent     processus en arrière-plan : surveillance, filtre, stabilité, exécution
apps/desktop     Tauri 2 + React/TS : éditeur Quand/Si/Alors, historique, état de l'agent
```

## Stack

Rust (Tokio, notify, rusqlite, interprocess, ts-rs) · Tauri 2 · React 18 + TypeScript + Vite · Tailwind + shadcn/ui · Vitest.

## Démarrer l'implémentation

1. Ouvrir une session Claude Code à la racine du dépôt.
2. Coller le contenu de [docs/PROMPT.md](docs/PROMPT.md).
3. Valider le résumé et les risques proposés, puis laisser l'agent dérouler les tâches.
