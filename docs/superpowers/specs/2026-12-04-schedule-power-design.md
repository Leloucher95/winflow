# Déclencheurs planifiés et actions système — design

**Date :** 2026-12-04 · **Taille :** projet (6 tâches) · **Base :** `main` (v0.3.0) · **Feuille de route :** ARCHITECTURE §13.1

**Validé par l'auteur :**
- moteur intégré à l'agent (approche A, sans tâche Windows) ;
- un périmètre en quatre parties : déclencheur « À une heure », déclencheur « Quand le PC est inactif », actions Éteindre / Redémarrer / Veille / Veille prolongée, et règles sur dossier à heure fixe.

## Intention

L'auteur lance de longs téléchargements, puis dort. Aujourd'hui il éteint le PC avec `shutdown /s /t 7200`, au jugé. Il veut deux choses :
- éteindre (ou mettre en veille) **à une heure donnée** ;
- éteindre **quand le PC ne fait plus rien** : personne au clavier, plus de trafic réseau, processeur calme.

C'est aussi le besoin le plus servi par les outils du marché (AutoShutDown, DShutdown, Supreme Lite…). Il veut aussi des règles sur dossier à heure fixe, par exemple « chaque soir, ranger les Téléchargements ».

## Objectifs / non-objectifs / anti-objectifs

- **Objectifs :**
  - déclencheur `À une heure` : une fois à une date, chaque jour, ou certains jours ;
  - déclencheur `Quand le PC est inactif` : clavier et souris, plus réseau sous un seuil, plus CPU sous un seuil, pendant N minutes ;
  - actions `Éteindre / redémarrer / mettre en veille` avec un compte à rebours annulable ;
  - une règle à heure fixe peut porter sur un dossier : à l'heure dite, c'est un « Exécuter maintenant » automatique.
- **Non-objectifs :**
  - réveiller le PC (cela demanderait une tâche Windows ; voir plus tard) ;
  - une syntaxe cron ;
  - un déclencheur sur événement Windows ;
  - un arrêt forcé.
- **Anti-objectifs :**
  - éteindre pendant que quelqu'un utilise le PC (pour l'inactivité) ;
  - perdre un document non enregistré ;
  - éteindre au démarrage pour « rattraper » une heure manquée ;
  - qu'une règle planifiée sur un dossier se déclenche à l'arrivée d'un fichier.

## Approches (choix de l'auteur : A)

| Approche | Pour | Contre |
|---|---|---|
| **A. Planificateur dans l'agent (retenue)** | Pas d'admin, aucune trace système, testable, réutilise la file et l'historique | Pas de réveil du PC ; rien ne s'exécute si l'agent est quitté (rattrapage au prochain lancement) |
| B. Une tâche Windows par règle | Réveil, exécution sans l'agent | Deux sources de vérité ; un exe non signé qui crée des tâches ressemble à de la persistance de malware (T1053.005) ; nettoyage à la désinstallation |

Vérifié le 2026-12-04 sur la machine de l'auteur : un compte non élevé peut créer et supprimer un dossier de tâches et une tâche. Cela garde B possible plus tard pour une option « réveiller le PC ».

## Modèle (ajouts, `schemaVersion` reste 1)

- **`Trigger::AtTime { time, days, date, folder, recursive }`**
  - `time` : `"HH:MM"`, 24 h, heure locale.
  - `days` : `Vec<Day>` ; vide = chaque jour. `Day` vaut `mon` … `sun`.
  - `date` : `Option<"AAAA-MM-JJ">` ; si présente, exécution **unique** à cette date et `days` est ignoré.
  - `folder` : `Option<PathBuf>`, avec `recursive: bool`.
- **`Trigger::Idle { minutes, max_network_kib_per_s, max_cpu_percent }`**
  - `minutes` : `u32`, au moins 5.
  - `max_network_kib_per_s` : `Option<u32>`.
  - `max_cpu_percent` : `Option<u32>`, de 1 à 100.
  - L'inactivité clavier et souris est toujours exigée.
- **`Action::Power { mode, countdown_secs }`**
  - `mode` : `shutdown | restart | sleep | hibernate`.
  - `countdown_secs` : de 30 à 600, 60 par défaut.
- **Portée d'une règle :**
  - **sur fichiers** : `FileAppeared`, ou `AtTime` avec un dossier ;
  - **système** : `Idle`, ou `AtTime` sans dossier.

  Une règle système n'accepte que les actions qui ne portent sur aucun fichier : `Power` (et `RunScript`, chantier suivant). L'action `Power` doit être la **dernière** de la chaîne.

## Validation (messages verbatim)

- `Heure invalide : utilisez HH:MM.`
- `Date invalide : utilisez AAAA-MM-JJ.`
- Dossier d'une règle `AtTime` : même règle qu'aujourd'hui (`Le dossier surveillé doit être un chemin absolu.`).
- `La durée d'inactivité doit être d'au moins 5 minutes.`
- `Le seuil processeur doit être entre 1 et 100 %.`
- `Le compte à rebours doit être entre 30 et 600 secondes.`
- `Cette règle ne porte sur aucun fichier : l'action « {libellé} » n'est pas possible.`
- `L'action « {libellé} » doit être la dernière.`

## Comportement

- **Sélection de règle :** à l'arrivée d'un fichier (observateur, rattrapage, job non épinglé), seules les règles `FileAppeared` sont candidates. Une règle `AtTime` sur dossier ne s'exécute que par l'heure ou par « Exécuter maintenant » (jobs épinglés, qui acceptent son dossier).
- **À une heure :**
  - L'agent vérifie toutes les 30 s.
  - La dernière exécution de chaque règle est mémorisée dans `agent_state`, clé `schedule:{id}`.
  - Une règle jamais exécutée prend comme point de départ l'instant où l'agent la voit pour la première fois. Une règle créée à 21 h pour 22 h s'exécute donc ce soir ; créée à 23 h, elle s'exécute demain.
  - **Heure manquée** de plus de 10 min (PC éteint, agent arrêté) :
    - règle système : **ignorée** (journal `heure manquée, action système ignorée`) ;
    - règle sur dossier : exécutée **une fois** au démarrage.
  - Une règle à date unique se **désactive** après son exécution.
  - Une règle sur dossier fait comme « Exécuter maintenant » : parcours (1000 fichiers maximum), puis jobs épinglés. Au-delà de 1000 fichiers : notification `Winflow — {règle}` / `Plus de 1000 fichiers dans ce dossier : affinez la règle ou choisissez un sous-dossier.`
- **Inactivité :**
  - Un échantillon est pris toutes les 15 s :
    - inactivité clavier et souris (`GetLastInputInfo`) ;
    - débit réseau total hors boucle locale (`GetIfTable2`, octets entrée + sortie) ;
    - CPU (`GetSystemTimes`).
  - La règle se déclenche quand l'utilisateur est inactif depuis au moins N minutes **et** que chaque échantillon des N dernières minutes respecte les seuils.
  - Après un déclenchement, la règle ne se réarme qu'après une nouvelle activité clavier ou souris.
  - Tant qu'au moins une règle `Idle` est active, l'agent empêche la mise en veille automatique (`SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)`). Sinon Windows dormirait avant la fin du téléchargement. L'éditeur l'indique : `Tant que cette règle est active, Winflow empêche la mise en veille automatique.`
- **Actions système :**
  - Une seule action en attente à la fois ; une deuxième demande pendant l'attente est ignorée et journalisée.
  - Au début du compte à rebours :
    - notification `Winflow — {libellé} dans {n} s` / `Ouvrez Winflow ou l'icône de notification pour annuler.` ;
    - un menu `Annuler l'action programmée` apparaît sur l'icône de notification ;
    - la bannière de l'application affiche `{libellé} à {HH:MM:SS}` avec un bouton `Annuler`.
  - Venant d'une règle `Idle`, toute activité clavier ou souris annule automatiquement.
  - **Exécution :**
    - éteindre et redémarrer passent par `shutdown.exe /s /t 0` et `/r /t 0`, **sans `/f`** : un document non enregistré bloque l'arrêt ;
    - la veille et la veille prolongée passent par `SetSuspendState`.
  - Le résultat est inscrit dans l'Historique : fichier `—`, une étape `power`, réussi ou échec avec le message de Windows. Une annulation est inscrite comme échec `Annulé par l'utilisateur`.
  - Dans une règle sur fichiers, `Power` (dernière action) est une étape sans effet sur le fichier (note `Action système programmée`). L'action est lancée une fois le job conclu avec succès.
- **Libellés :**
  - modes : `Éteindre le PC`, `Redémarrer le PC`, `Mettre en veille`, `Mettre en veille prolongée` ;
  - type d'action : `Éteindre / redémarrer / veille` ;
  - résumé d'action : `{libellé} (après {n} s)` ;
  - déclencheurs : `Quand un fichier apparaît`, `À une heure`, `Quand le PC est inactif`.

## Laissé à l'implémenteur

Noms internes, découpage des modules dans `agent`, mise en page. L'interface sera revue dans le chantier « interface ».
