# « Annuler une exécution » — design court

**Date :** 2026-12-04 · **Taille :** projet moyen (4 tâches) · **Base :** `main` (v0.2.0) · **Feuille de route :** ARCHITECTURE §13.7 · **Validé par l'auteur :** approche B, une ligne à la fois.

## Intention

Filet de sécurité : une règle mal réglée, surtout lancée avec « Exécuter maintenant », peut toucher beaucoup de fichiers. Un bouton dans l'Historique remet les choses comme avant, pour **une** exécution (une ligne), et refuse si quelque chose a changé depuis.

## Objectifs / non-objectifs / anti-objectifs

- **Objectif :** défaire une exécution réussie ou en échec partiel :
  - les renommages, déplacements et changements d'extension, dans l'ordre inverse ;
  - les copies et PDF créés, mis à la **Corbeille**.
- **Non-objectifs :**
  - annuler un lot entier ;
  - annuler les exécutions enregistrées avant cette version ;
  - « refaire » ;
  - prévisualiser l'annulation.
- **Anti-objectifs :**
  - écraser ou perdre un fichier ;
  - annuler à moitié ;
  - qu'une règle retraite aussitôt le fichier remis en place.

## Approches (choix de l'auteur : B)

| Approche | Pour | Contre |
|---|---|---|
| A. Tâche « annulation » dans la file durable | Survit à un plantage | Nouveau type de job dans toute la file : le plus lourd |
| **B. Commande IPC à l'agent (retenue)** | Immédiat ; l'agent ignore ce qu'il remet en place (`RecentWrites`) | L'agent doit tourner |
| C. L'interface déplace elle-même | Aucune IPC | La règle retraiterait le fichier remis en place : écartée |

## Comportement

- **Données enregistrées** (nouvelles exécutions seulement), dans le run (`runs.undo`, JSON) :
  - `produced`, la liste des fichiers créés que la file connaît déjà ;
  - l'**empreinte** (`paths::fingerprint`) de chaque fichier présent en fin d'exécution : le chemin final et les fichiers créés.
- **Plan d'annulation**, déduit des étapes réussies en ordre inverse :
  - `rename` / `move` / `changeExtension` dont la sortie diffère de l'entrée : **remettre** la sortie à l'entrée.
  - `convertToPdf` : mettre le PDF (sa sortie) à la **Corbeille**. Si l'original n'existe plus (conversion « sans conserver l'original »), l'annulation est **refusée**.
  - `copy` : la copie, c'est-à-dire un `produced` qui n'est la sortie d'aucune étape, va à la **Corbeille**.
  - `notify`, et une étape dont la sortie est égale à l'entrée : rien.
- **Tout ou rien.** Avant de toucher quoi que ce soit, on vérifie :
  - que chaque fichier à remettre ou à jeter existe et a la même empreinte qu'en fin d'exécution ;
  - que chaque emplacement d'origine est libre.

  Au premier problème, rien n'est fait et le message dit pourquoi.
- **Exécution :**
  - Une remise en place va **exactement** au chemin d'origine, sans jamais écraser. Les dossiers créés par la règle restent.
  - L'agent inscrit chaque chemin rendu dans `RecentWrites` **avant** de déplacer, donc la règle ne le retraite pas.
  - Pendant la suite des opérations, une erreur imprévue (disque plein, fichier verrouillé) arrête l'annulation. Le message indique ce qui a été fait, et l'exécution n'est **pas** marquée annulée. Une nouvelle tentative reprend, car les vérifications portent sur l'état réel.
- **Après succès :** `runs.undone_at` est renseigné. La ligne affiche `Annulée`, sans bouton.
- **Concurrence :** refus si un job est en file ou en cours sur l'un des chemins concernés.

## Textes (verbatim)

- Bouton de ligne : `Annuler`. Il apparaît seulement sur les exécutions qui ont des données d'annulation, ne sont pas annulées et ont au moins une opération à défaire.
- Confirmation :
  - titre `Annuler l'exécution de « {nom du fichier source} » ?`
  - texte `Les fichiers déplacés ou renommés reprennent leur place ; les copies et PDF créés partent à la Corbeille.`
  - boutons `Ne rien faire` / `Annuler l'exécution`
- Badge : `Annulée`.
- Erreurs :
  - `Démarrez l'agent pour annuler.`
  - `Exécution déjà annulée.`
  - `Cette exécution ne peut pas être annulée.`
  - `Un traitement est en cours sur ce fichier.`
  - `Le fichier a été modifié ou déplacé depuis : {chemin}`
  - `L'emplacement d'origine est occupé : {chemin}`
  - `L'original a été supprimé par la conversion PDF : annulation impossible.`
  - `Annulation interrompue après {n} opération(s) : {erreur}`

## Technique

- **IPC :** `Request::UndoRun { runId }` → `Response::Ok` ou `Response::Error { message }`. Le client attend jusqu'à 60 s pour cette requête (les autres gardent 2 s).
- **Corbeille :** `winflow_platform::move_to_recycle_bin(path)` via `SHFileOperationW` (`FO_DELETE | FOF_ALLOWUNDO`, sans dialogue), avec `windows-sys`, déjà présent dans le graphe de dépendances. Hors Windows : suppression simple, ce qui suffit pour la CI Linux.
- **Migration 4 :** `ALTER TABLE runs ADD COLUMN undo TEXT; ALTER TABLE runs ADD COLUMN undone_at TEXT;`. C'est additif ; les anciens runs ont `undo` NULL, donc pas de bouton.

## Limite connue

Une remise en place entre deux disques recrée le fichier (nouvelle date de création). Si l'agent est arrêté juste après puis redémarré, le rattrapage peut le voir comme nouveau et le retraiter. C'est rare ; une seconde annulation reste possible.

## Laissé à l'implémenteur

Noms internes, mise en page, découpage exact entre `core` et `agent` dans les limites du plan.
