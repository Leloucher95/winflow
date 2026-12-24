# Winflow

**L'automatisation de fichiers pour Windows, en local.**
*Quand* un fichier apparaît ou change dans un dossier, *si* il remplit vos conditions, *alors* Winflow le renomme, le déplace, le copie, le convertit en PDF et vous prévient. En arrière-plan, sans cloud et sans compte.

> **Statut :** v0.5 (pause, plusieurs dossiers, fichiers modifiés, archives) ; recette Windows en cours ([docs/ACCEPTANCE.md](docs/ACCEPTANCE.md)). Projet personnel, utilisé au quotidien par son auteur avant tout.

## Exemple

> Un document Word arrive dans `Entrée` → converti en PDF → renommé `2026-03-05_Compte rendu.pdf` → classé dans `Classés` → copié dans le dossier Google Drive → notification Windows.

## Pourquoi Winflow

- **Local et privé.** Vos fichiers ne quittent jamais votre machine. Aucun compte, aucun réseau en v1.
- **Sûr par construction.** Winflow n'écrase jamais un fichier, et ne supprime une source qu'après un déplacement ou une conversion réussis.
- **Fiable sur Windows.** Fichiers temporaires Office, téléchargements partiels, copies lentes de gros fichiers, boucles de renommage : chaque piège connu a son test.
- **Essayez avant d'activer.** « Tester » allume dans le canevas le chemin exact que suivrait un fichier, sans rien modifier.
- **Tourne sans l'interface.** L'agent vit en arrière-plan ; l'application ne sert qu'à éditer les règles et consulter l'historique.

## Ce que fait Winflow

| | |
|---|---|
| **Quand** | un fichier apparaît dans un ou plusieurs dossiers (créé, déplacé ou renommé vers), ou y est enregistré à nouveau, sous-dossiers en option ; à une heure donnée ; quand le PC est inactif |
| **Si** | des embranchements à plusieurs cas, qui peuvent se rejoindre : extension, nom contient, motif de nom, taille min / max, contenu d'une archive, ou leur contraire, en « toutes » ou « au moins une », et une sortie « Sinon » |
| **Alors** | renommer (gabarits `{date}`, `{name}`…), changer l'extension, déplacer, copier, convertir en PDF (Word ou LibreOffice), décompresser, compresser en `.zip`, notifier, exécuter un script PowerShell, éteindre / redémarrer / mettre en veille |
| **Interface** | canevas de nœuds, test sur un fichier réel, historique qui montre le trajet de chaque fichier, annulation d'une exécution, « Exécuter maintenant », dupliquer une règle, pause depuis l'application ou l'icône de notification |

## Et ensuite

Dossiers dynamiques, nouvelles conditions et actions, puis **extensions et partage de workflows** (relecture et signature par l'administrateur). Voir les chapitres 13 à 15 de la spécification.

## Passer de la v0.3 à la v0.4

Vos règles s'ouvrent telles quelles dans le canevas et se comportent comme avant. **Il n'y a pas de retour en arrière :** dès qu'une règle est enregistrée en v0.4, la v0.3 ne sait plus lire la base. Winflow en garde donc une copie, faite juste avant : `%APPDATA%\Winflow\winflow-avant-0.4.db`. Pour revenir à la v0.3, quittez l'agent et Winflow, supprimez `winflow.db-wal` et `winflow.db-shm`, puis remplacez `winflow.db` par cette copie.

Même chose de la v0.4 à la v0.5 : copie `winflow-avant-0.5.db`, faite avant le premier enregistrement.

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
apps/desktop     Tauri 2 + React/TS : canevas, historique, état de l'agent
```

L'agent est un **processus utilisateur**, pas un service Windows : un service tournerait en session 0, sans notifications, sans lecteurs réseau et sans Word.

## Stack

Rust (Tokio, notify, rusqlite, interprocess, ts-rs) · Tauri 2 · React 18 + TypeScript + Vite · Tailwind + shadcn/ui · Vitest.

## Prérequis de développement (Windows 10 1809+ / 11, x64)

- Rust stable ≥ 1.85 (via [rustup](https://rustup.rs)) et les **Build Tools Visual Studio** avec la charge « Développement Desktop en C++ »
- Node 20+ et pnpm
- WebView2 (déjà présent sur Windows 11)
- Optionnel : Microsoft Word ou LibreOffice, pour l'action « Convertir en PDF »

## Développement

```powershell
cd apps/desktop
pnpm install
pnpm tauri dev          # compile l'agent (debug), le copie en sidecar, lance l'interface
```

| Commande | Effet |
|---|---|
| `cargo test --workspace` | Tous les tests Rust (exige le sidecar : `scripts/build-agent.ps1 -Configuration debug` une fois) |
| `cargo test --workspace --exclude winflow-desktop` | Tests Rust sans l'application Tauri (ce que lance la CI Linux) |
| `cargo test -p winflow-platform -- --ignored` | Conversions réelles avec Word et/ou LibreOffice installés |
| `pnpm vitest run` (dans `apps/desktop`) | Tests de l'interface |
| `pnpm tauri build` (dans `apps/desktop`) | Installateur NSIS dans `target/release/bundle/nsis/` |

Données isolées pour le développement : définir `WINFLOW_DATA_DIR` vers un dossier temporaire avant de lancer l'agent ou l'interface. Une version de développement n'active jamais le démarrage automatique de l'agent.

Les types TypeScript de `apps/desktop/src/bindings/` sont générés par `ts-rs` lors de `cargo test` : ne jamais les modifier à la main.

## Limites connues

- Lecteurs réseau : la surveillance de fichiers y est peu fiable.
- Conversion Word : si elle dépasse 120 s, `WINWORD.EXE` peut rester ouvert.
- Exécutables non signés : SmartScreen ou Defender peuvent avertir.
- Archives : `.zip` et `.cbz` seulement (ni `.rar` ni `.7z`).
- Une nouvelle règle ne traite que les fichiers qui arrivent après sa création.

## Licence

[Apache-2.0](LICENSE) © 2026 AHOYO Juste. Le nom « Winflow » et le badge « Vérifié » des extensions relues ne sont pas couverts par la licence (section 6, voir [NOTICE](NOTICE)).
