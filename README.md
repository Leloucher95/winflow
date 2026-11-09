# Winflow

**L'automatisation de fichiers pour Windows, en local.**
*Quand* un fichier apparaît dans un dossier, *si* il remplit vos conditions, *alors* Winflow le renomme, le déplace, le copie, le convertit en PDF et vous prévient. En arrière-plan, sans cloud et sans compte.

> **Statut :** conception terminée, implémentation de la v1 à venir. Projet personnel, utilisé au quotidien par son auteur avant tout.

## Exemple

> Un document Word arrive dans `Entrée` → converti en PDF → renommé `2026-03-05_Compte rendu.pdf` → classé dans `Classés` → copié dans le dossier Google Drive → notification Windows.

## Pourquoi Winflow

- **Local et privé.** Vos fichiers ne quittent jamais votre machine. Aucun compte, aucun réseau en v1.
- **Sûr par construction.** Winflow n'écrase jamais un fichier, et ne supprime une source qu'après un déplacement ou une conversion réussis.
- **Fiable sur Windows.** Fichiers temporaires Office, téléchargements partiels, copies lentes de gros fichiers, boucles de renommage : chaque piège connu a son test.
- **Essayez avant d'activer.** « Tester sur un fichier » montre le chemin exact que produirait une règle, sans rien modifier.
- **Tourne sans l'interface.** L'agent vit en arrière-plan ; l'application ne sert qu'à éditer les règles et consulter l'historique.

## Ce que fait la v1

| | |
|---|---|
| **Quand** | un fichier apparaît dans un dossier (créé, déplacé ou renommé vers), sous-dossiers en option |
| **Si** | extension, nom contient, motif de nom, taille min / max, en « toutes » ou « au moins une » |
| **Alors** | renommer (gabarits `{date}`, `{name}`…), déplacer, copier, convertir en PDF (Word ou LibreOffice), notifier |
| **Interface** | éditeur Quand / Si / Alors, aperçu du renommage, simulation, historique, état de l'agent |

## Et ensuite

Éditeur graphique en nœuds avec branchements, déclencheurs planifiés, annulation d'une exécution, puis **extensions et partage de workflows** (relecture et signature par l'administrateur). La v1 est conçue pour accueillir tout cela sans migration douloureuse : voir les chapitres 13 à 15 de la spécification.

## Documents

| Fichier | Rôle |
|---|---|
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Spécification : périmètre, modèle de données, sémantique d'exécution, décisions techniques, pièges Windows, feuille de route. **Source de vérité.** |
| [docs/superpowers/plans/2026-11-09-winflow-v1.md](docs/superpowers/plans/2026-11-09-winflow-v1.md) | Plan d'implémentation en 16 tâches TDD : fichiers, interfaces, tests, commandes. |
| [docs/PROMPT.md](docs/PROMPT.md) | Prompt de lancement à donner à un agent de code (Claude Code) pour exécuter le plan. |

## Architecture en bref

```
crates/core      moteur pur : règles, conditions, gabarits, actions   (testable partout)
crates/store     SQLite : règles + historique
crates/ipc       UI ⇄ agent via named pipe (Ping / Status / Reload)
crates/platform  Windows : toasts, démarrage auto, conversion Word/LibreOffice
crates/agent     processus en arrière-plan : surveillance, filtre, stabilité, exécution
apps/desktop     Tauri 2 + React/TS : éditeur Quand/Si/Alors, historique, état de l'agent
```

L'agent est un **processus utilisateur**, pas un service Windows : un service tournerait en session 0, sans notifications, sans lecteurs réseau et sans Word.

## Stack

Rust (Tokio, notify, rusqlite, interprocess, ts-rs) · Tauri 2 · React 18 + TypeScript + Vite · Tailwind + shadcn/ui · Vitest.

## Prérequis de développement (Windows 10 1809+ / 11, x64)

- Rust stable ≥ 1.85 (via [rustup](https://rustup.rs)) et les **Build Tools Visual Studio** avec la charge « Développement Desktop en C++ »
- Node 20+ et pnpm
- WebView2 (déjà présent sur Windows 11)
- Optionnel : Microsoft Word ou LibreOffice, pour l'action « Convertir en PDF »

## Démarrer l'implémentation

1. Ouvrir une session Claude Code à la racine du dépôt.
2. Coller le contenu de [docs/PROMPT.md](docs/PROMPT.md).
3. Valider le résumé et les risques proposés, puis laisser l'agent dérouler les tâches.

## Licence

À définir.
