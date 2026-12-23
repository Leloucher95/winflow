# Canevas et branches — design

**Date :** 2026-12-22 · **Taille :** grand projet · **Base :** `main` (v0.3.0) · **Feuille de route :** ARCHITECTURE §13.4 et §14 · **Statut :** validé par l'auteur le 2026-12-22 (direction visuelle B).

## Intention

L'éditeur actuel est un formulaire : trois cartes, des menus déroulants, rien qui montre un flux. L'auteur veut « carrément changer de dimension » : un vrai workflow visuel, une logique plus puissante, et des tests menés pour de vrai sur le PC.

## Découpage

| Lot | Contenu | Document |
|---|---|---|
| **1 (ici)** | Moteur à branches, éditeur en canevas, nouvel habillage (barre latérale, accueil en mini-flux, historique en fil), recette réelle | ce fichier |
| **2 (ensuite)** | Nouveaux blocs, voir « Lot 2 » en fin de document | son propre design |

## Objectifs

- Une règle peut prendre des chemins différents selon le fichier, et ces chemins peuvent se rejoindre.
- On voit le flux : dans l'éditeur, dans la liste des règles, dans l'historique.
- Plus aucun menu déroulant dans l'éditeur.
- Les règles existantes s'ouvrent dans le canevas et se comportent **exactement** comme avant.
- Chaque scénario de la recette ci-dessous est joué dans la vraie application.

## Non-objectifs

Boucles, exécution parallèle, variables entre étapes, thème sombre automatique, modèles de règles, export / import, nouveaux types d'actions ou de déclencheurs (lot 2).

## Anti-objectifs

- Perdre, écraser ou traiter deux fois un fichier.
- Rendre une règle simple plus longue à créer qu'aujourd'hui.
- Un canevas où l'on peut enregistrer un dessin qui ne marche pas.

## Approches

**Vue** (choix de l'auteur : B) : A. fil vertical guidé ; **B. canevas de nœuds libres, avec zoom et branches** ; C. phrase à trous.

**Modèle** (choix technique, délégué) :

| Approche | Pour | Contre |
|---|---|---|
| **Nœuds + liens (retenue, déjà prévue au §14.2)** | Positions libres, branches qui se rejoignent, correspond à ce qu'on dessine | Il faut valider le dessin (cycle, étape isolée) |
| Arbre imbriqué (« si » contenant des étapes) | Dessin toujours valide | Pas de liens libres : ce n'est plus B |
| Garder la liste et ajouter « sauter si » | Peu de code | Illisible, sans avenir |

**Bibliothèque :** `@xyflow/react` 13 (MIT, React ≥ 18), prévue au §14.4. Seule dépendance ajoutée. Le rangement automatique est une petite fonction maison.

## Le principe qui simplifie tout

**Un fichier suit toujours un seul chemin.** À un embranchement, un seul cas est choisi. Une exécution reste donc une *suite* d'étapes, même si la règle est un graphe. File durable, journal, reprise après plantage et annulation gardent leur logique actuelle ; et deux branches peuvent se rejoindre sans ambiguïté (le §14.2 l'interdisait par prudence : cette interdiction est levée).

## Modèle (`schemaVersion` 2)

`Rule` garde `id`, `name`, `enabled`, `trigger`. `matchMode`, `conditions` et `actions` sont remplacés par `nodes` et `edges`.

- **Déclencheur :** reste un champ de la règle, donc toujours un et un seul. Dans les liens, son identifiant est `trigger`. Sa position est `triggerPosition`, facultative.
- **Nœud :** `{ id, position?, kind }`, où `kind` est :
  - `action` : une `Action` d'aujourd'hui, inchangée ;
  - `branch` : une liste ordonnée de **cas** `{ id, label, matchMode, conditions }`. Il y a toujours une sortie « Sinon » en plus.
- **Condition dans un cas :** `{ negate, condition }`. `negate` donne « n'est pas », « ne contient pas ».
- **Lien :** `{ from, port, to }`. Ports : `out` pour le déclencheur et une action ; l'identifiant du cas, ou `else`, pour un embranchement.
- Les identifiants sont des textes uniques dans la règle, stables d'un enregistrement à l'autre.

**Règle de validité**, vérifiée par le moteur et par l'interface :

- un port a au plus un lien sortant ; un nœud peut en recevoir plusieurs ;
- pas de cycle ;
- tout nœud est atteignable depuis le déclencheur (« L'étape « X » n'est reliée à rien. ») ;
- au moins une action ;
- un cas a un libellé non vide et au moins une condition ;
- « Éteindre / redémarrer / veille » : une seule par règle, et rien après elle ;
- au plus une conversion PDF **par chemin** (deux branches peuvent chacune convertir) ;
- règle sans dossier : ni embranchement, ni action qui demande un fichier ;
- les contrôles actuels de chaque déclencheur et action sont inchangés.

Un port sans lien est permis : le chemin s'arrête là, normalement.

## Exécution

1. **La règle prend-elle ce fichier ?** On part du déclencheur et on traverse les embranchements. Si on atteint une action, oui. Sinon, la règle suivante est essayée. Une exécution qui n'a atteint aucune action n'entre pas dans l'historique, comme aujourd'hui.
2. **Choix d'un cas :** le premier cas vrai, de haut en bas ; sinon « Sinon ».
3. **Ce que les conditions regardent :** le fichier **tel qu'il est à ce moment du chemin** (nom après renommage, `.pdf` après conversion). Après « Copier », c'est toujours l'original.
4. **Chaque nœud traversé est une étape journalisée**, embranchements compris. `StepRecord` gagne `nodeId`, `port` et `label` (le libellé du cas), tous facultatifs. Un embranchement a pour action `branch`, et la même entrée et sortie : l'annulation l'ignore donc déjà.
5. **Reprise après plantage :** l'intention en cours (`StepIntent`, qui gagne `nodeId`) désigne le nœud à réconcilier. Sinon, on suit le lien qui part de la dernière étape enregistrée. Rejouer un embranchement est sans danger : il ne touche pas au disque.
6. **« Réessayer » :** l'avancement se compte en **actions**. Si aucune action n'est faite ni commencée, les embranchements traversés sont oubliés et la règle est choisie de nouveau parmi celles d'aujourd'hui, comme avant : une condition corrigée est donc prise en compte. Sinon, la version actuelle de la règle est reprise si les nœuds déjà traversés et les liens suivis y sont identiques ; sinon, on garde la version figée, comme aujourd'hui.
7. **Action système sur un lot** (dossier planifié, « Exécuter maintenant ») : elle part en fin de lot si aucun fichier n'a échoué, **et** si l'un de ces deux cas est vrai : au moins un fichier l'a atteinte ; ou la règle n'a **pris** aucun fichier (dossier vide, fichiers déjà traités, ou aucun ne menant à une action). Elle ne part donc pas quand des fichiers ont été traités mais que tous ont suivi un autre chemin. Pour une règle d'aujourd'hui, le résultat est le même qu'avant (« ranger les PDF puis éteindre » éteint aussi un soir sans PDF).
8. **Règle sans dossier :** ses étapes s'exécutent dans l'ordre des liens.
9. **Une étape échoue :** l'exécution s'arrête, comme aujourd'hui.

## Règles existantes

- Conversion à la lecture, sans perte : déclencheur → embranchement à un cas (libellé « Correspond »), s'il y a des conditions → actions en ligne. « Sinon » reste vide. Identifiants déterministes (`n1`, `n2`, …).
- Une règle n'est réécrite au format 2 que lorsqu'on l'enregistre.
- **Pas de retour en arrière :** la v0.3 lit toutes les règles d'un bloc ; une seule règle au format 2 l'empêche de charger la liste, et son agent de démarrer. Avant le premier enregistrement au format 2, Winflow fait donc une copie de la base (`winflow-avant-0.4.db`, jamais écrasée), et les notes de version le disent.
- **Agent resté à l'ancienne version** après une mise à jour : il garderait les anciennes règles en mémoire. L'interface compare sa version à celle de l'agent (déjà donnée par `Status`, avec le `pid`). Si elles diffèrent, elle attend qu'aucun travail ne soit en cours, arrête ce processus après avoir vérifié que c'est bien `winflow-agent.exe`, puis lance le nouveau. Tant que ce n'est pas fait, l'enregistrement est bloqué avec un message clair. La file durable couvre un arrêt mal placé.
- Les travaux en file pendant la mise à jour portent une règle figée au format 1, sans numéro de version : elle est convertie à la lecture, et leurs étapes déjà faites sont rattachées à l'action de même rang.
- Une règle sans dossier dont les conditions cachées traînent encore les perd à la conversion.

## Interface

**Couleurs qui ont un sens**, identiques partout : une pour « Quand », une pour « Si », une pour « Alors ». Vert et rouge sont réservés à réussi et échec. Jamais la couleur seule : toujours une icône et un texte. Contraste AA.

**Cadre.** Barre latérale : Règles, Historique ; en bas, état de l'agent (avec « Démarrer » s'il est arrêté) et « Lancer au démarrage de Windows ». Le compte à rebours d'une action système reste une bannière en haut, toujours visible.

**Règles.** Une ligne par règle : interrupteur, nom, mini-flux d'icônes, dernière exécution. Un embranchement montre son nombre de chemins. Un clic ouvre l'éditeur. « Exécuter maintenant » et « Supprimer » restent sur la ligne.

**Éditeur**, plein cadre :

```
┌ ← Tri des téléchargements   (actif)         Tester  Enregistrer ┐
├──────────────────────────────────────────────┬──────────────────┤
│                ┌Images──▶[Déplacer]─┐        │ Embranchement    │
│ [Quand]─▶[Si ?]┤Factures▶[Renommer]─┼▶[Notif]│ Cas : Images     │
│                └Sinon ──▶ (+)       ┘        │  extension jpg…  │
│                                  − 100% +  ⤢ │ + Ajouter un cas │
└──────────────────────────────────────────────┴──────────────────┘
```

- **Ajouter :** un « + » sur chaque sortie libre et sur chaque lien ouvre dans le panneau une grille d'icônes. L'étape arrive déjà reliée, et son réglage s'ouvre.
- **Relier :** tirer depuis une sortie vers une étape. Un lien qui créerait un cycle est refusé. Tirer depuis une sortie déjà reliée remplace le lien.
- **Régler :** un clic sur une étape ouvre son formulaire (ceux d'aujourd'hui). Les choix courts deviennent des boutons ; les extensions, des étiquettes, avec des raccourcis Images, Documents, Vidéos, Archives.
- **Supprimer :** touche Suppr ou bouton. Une action supprimée au milieu d'un chemin est recousue ; un embranchement supprimé garde la suite de son premier cas relié, et le reste apparaît « non relié » plutôt que de disparaître.
- **Déplacer** librement ; « Ranger » réaligne tout. Sans position enregistrée, le rangement est automatique.
- **Ctrl+Z / Ctrl+Y**, et une confirmation avant de quitter avec des changements.
- **Nouvelle règle :** le canevas s'ouvre sur le choix du déclencheur, en tuiles. Une règle simple ne demande jamais de tirer un lien à la main.
- **Erreurs :** une pastille sur l'étape fautive et le message dans son panneau ; un clic sur le message y mène.
- **Clavier :** étapes et « + » atteignables avec Tab ; le panneau liste les sorties d'une étape avec leur destination, modifiable sans souris.
- **Fenêtre étroite** (minimum 800 × 560) : le panneau passe par-dessus le canevas.

**Tester.** On choisit un fichier : son chemin s'allume étape par étape, son nom s'affiche sur chaque lien, les branches non prises s'estompent. Rien n'est modifié sur le disque. Limite affichée : après une conversion ou un script, la taille et le contenu sont inconnus ; les conditions de taille utilisent celle d'origine.

**Historique.** Le détail d'une exécution est un fil : les étapes traversées, le cas choisi à chaque embranchement, le nom du fichier entre elles, l'étape en échec en rouge à sa place. Il se dessine depuis les étapes enregistrées, y compris pour les anciennes exécutions : aucune copie de la règle n'est nécessaire.

## Tests

**Automatiques** (écrits avant le code) :

- équivalence : pour les règles v1 des tests actuels, la règle convertie donne les mêmes étapes, le même résultat et la même annulation ;
- choix du cas, « Sinon », négation, conditions après renommage et conversion, branches qui se rejoignent ;
- chaque règle de validité ;
- les points de plantage actuels, rejoués avant, dans et après un embranchement ;
- « Réessayer » avec une règle modifiée ; travaux en file au format 1 ;
- réducteur de l'éditeur (insérer, recoudre, relier, annuler), rangement, parcours clavier.

**Recette réelle, menée par Claude sur le PC de l'auteur**, après son accord au moment voulu :

- *Isolation :* build de développement, avec `WINFLOW_DATA_DIR` et `WINFLOW_SOCKET` propres au test et des dossiers jetables. La base `%APPDATA%\Winflow` et l'application installée ne sont ni lues ni modifiées. L'interface doit respecter `WINFLOW_SOCKET` comme l'agent.
- *Jamais fait :* éteindre, redémarrer ou mettre en veille pour de vrai (on vérifie le compte à rebours, puis on annule) ; cocher le démarrage automatique ; toucher à un fichier personnel.
- *Scénarios :*
  1. Créer à la souris une règle « Tri » à trois cas qui se rejoignent, l'enregistrer, la rouvrir : même dessin.
  2. Déposer une image, une facture, un fichier inconnu : chacun suit son chemin.
  3. Tester un fichier : le chemin annoncé est celui de l'exécution réelle qui suit.
  4. Tuer l'agent pendant la copie d'un gros fichier dans une branche, le relancer : un seul exemplaire, rien de perdu.
  5. Annuler une exécution passée par une branche.
  6. Ouvrir une base v0.3 fabriquée pour le test : règles identiques, exécution identique.
  7. Fichier verrouillé dans une branche : nouvel essai, puis réussite.
  8. Créer une règle entière au clavier ; fenêtre à 800 × 560.
  9. Extinction dans une branche d'un lot : elle part si un fichier l'a atteinte ou si la règle n'a pris aucun fichier, et pas si tous ont suivi un autre chemin ; annulée à chaque fois.
  10. Agent v0.3 en marche sur le profil de test, puis ouverture de la nouvelle interface : il est remplacé, et une règle à branches s'exécute.
- Le résultat de chaque scénario, échecs compris, est noté dans `docs/ACCEPTANCE.md`.

## Laissé au constructeur

Découpage en tâches, noms internes, algorithme de rangement, forme exacte des nœuds, textes des aides. `docs/ARCHITECTURE.md` (§5, §6, §10, §14) est mis à jour avec le code. Version visée : 0.4.0. À vérifier pendant la construction : ce que fait l'installateur quand un agent tourne.

## Lot 2 — proposition, à trancher après le lot 1

Par ordre de valeur estimée :

1. **Dossiers dynamiques :** `Classés\{date:%Y}\{ext}` dans Déplacer et Copier.
2. **Conditions :** âge du fichier, sous-dossier d'origine, jour et heure.
3. **Actions :** compresser, décompresser, Corbeille, attendre.
4. **Sortie « En cas d'erreur »** sur une action.
5. **Déclencheurs :** clé USB branchée, ouverture de session.
6. **Lecture du contenu** (OCR de factures), le plus gros morceau : à part.
