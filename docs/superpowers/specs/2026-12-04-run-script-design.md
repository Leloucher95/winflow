# Action « Exécuter un script PowerShell » — design court

**Date :** 2026-12-04 · **Taille :** petit projet (2 tâches) · **Base :** branche du chantier « planification » · **Feuille de route :** ARCHITECTURE §13.2

**Validé par l'auteur :** les chantiers s'enchaînent, et une règle contenant un script est exclue du futur partage (§15).

## Intention

L'auteur est développeur. Il veut brancher ses propres commandes PowerShell dans une règle :
- sur un fichier, par exemple décompresser ou envoyer quelque part ;
- seul, depuis une règle planifiée ou d'inactivité (chantier précédent).

Winflow fournit le déclencheur, la file, l'historique et le journal ; le script fait le reste.

## Objectifs / non-objectifs / anti-objectifs

- **Objectifs :**
  - action `Exécuter un script` (PowerShell 5.1, toujours présent sur Windows) ;
  - le fichier courant est transmis ;
  - code de sortie et erreurs dans l'historique ;
  - délai maximal.
- **Non-objectifs :**
  - autres langages ;
  - exécution en administrateur ;
  - variables entre étapes ;
  - éditeur de code avancé.
- **Anti-objectifs :**
  - exécuter un script en simulation ;
  - relancer automatiquement un script interrompu (effets inconnus) ;
  - annuler à moitié une exécution qui contient un script ;
  - qu'un script soit partagé sans vérification.

## Approches

| Approche | Pour | Contre |
|---|---|---|
| **Script en ligne, enregistré dans la règle (retenue)** | La règle se suffit à elle-même (export futur, historique cohérent) | Un éditeur de texte dans l'interface |
| Chemin vers un `.ps1` | Édition dans l'éditeur de l'auteur | Une règle qui dépend d'un fichier externe pouvant changer ou disparaître |

Mon choix : le script en ligne. Un utilisateur qui préfère son fichier écrit `& 'C:\scripts\x.ps1'` dans la règle.

## Comportement

- **Modèle :** `Action::RunScript { script: String, timeout_secs: u32 }`. Délai par défaut 300, de 1 à 3600.
- **Validation :**
  - `Le script est vide.`
  - `Délai du script : entre 1 et 3600 secondes.`
- **Exécution :**
  - Le script est écrit dans un fichier temporaire `.ps1` (UTF-8 **avec BOM**, sinon PowerShell 5.1 lit mal les accents), sous `{dossier de données}\tmp`, supprimé après l'exécution.
  - Commande : `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File <tmp>`, sans fenêtre (`CREATE_NO_WINDOW`, comme le convertisseur Word).
  - Variables d'environnement :
    - `WINFLOW_FILE` : chemin du fichier courant, seulement pour une règle sur fichiers ;
    - `WINFLOW_RULE` : nom de la règle.
  - Sortie `0` : réussite ; le fichier transmis à l'étape suivante reste le même chemin. Si le script l'a déplacé, l'étape suivante échoue comme aujourd'hui (`fichier introuvable`).
  - Autre code de sortie : échec **définitif** (pas de nouvel essai), message `Le script a échoué (code {n}) : {fin de la sortie d'erreur}` (500 derniers caractères).
  - Délai dépassé : processus arrêté, échec `Le script a dépassé {n} s : arrêté.`
- **Règles système** (sans fichier) : les scripts s'exécutent dans l'ordre, puis l'éventuelle action `Power`. Le résultat va dans l'Historique (fichier `—`).
- **Simulation :** l'étape est listée avec la note `Script non exécuté en simulation`. Le chemin ne change pas.
- **Reprise après plantage :** une étape script commencée mais non terminée n'est **pas** relancée. Le job échoue avec `Le script a été interrompu par l'arrêt de l'agent : vérifiez son effet avant de réessayer.`
- **Annulation :** une exécution qui contient une étape script réussie n'est pas annulable (pas de bouton), puisque les effets du script sont inconnus.
- **Interface :**
  - libellé `Exécuter un script` ;
  - champ `Script PowerShell` (zone de texte, police à chasse fixe) ;
  - champ `Délai maximal (s)` ;
  - résumé `Exécuter un script ({n} ligne(s))`.
  - Avertissement toujours visible : `Un script s'exécute avec vos droits et peut tout faire sur ce PC. N'ajoutez que des scripts que vous comprenez. Une règle qui contient un script ne pourra pas être partagée.`

## Laissé à l'implémenteur

Noms internes, détails de capture de la sortie.
