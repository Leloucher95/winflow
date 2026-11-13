# « Exécuter maintenant » — design court

**Date :** 2026-11-13 · **Taille :** projet moyen (5 tâches) · **Base :** `main` (v0.1.0 + « Changer l'extension ») · **Feuille de route :** ARCHITECTURE §13.8

## Intention

Une règle ne traite que les fichiers qui arrivent après sa création. Les fichiers déjà présents dans le dossier ne sont jamais traités, par exemple les `.zip` qui attendent dans le dossier de BD. L'auteur veut un bouton pour appliquer une règle à ces fichiers, en voyant d'abord ce qui va se passer.

## Objectifs / non-objectifs

- **Objectif :** appliquer **une** règle choisie aux fichiers déjà présents dans son dossier surveillé, après une simulation affichée et une confirmation.
- **Objectif :** passer par la file durable existante, pour garder les nouveaux essais, la reprise après plantage, l'historique et « Réessayer ».
- **Non-objectif :** choisir un autre dossier que celui de la règle, choisir les fichiers un par un, planifier.
- **Anti-objectifs :**
  - Qu'une autre règle s'applique à la place de celle choisie.
  - Qu'un fichier soit traité deux fois.
  - Que quoi que ce soit bouge avant la confirmation.

## Approches envisagées

| Approche | Pour | Contre |
|---|---|---|
| **Jobs « épinglés » à la règle dans la file existante (retenue)** | Toutes les garanties de la file ; pas de nouvelle commande IPC, l'interface écrit en base comme « Réessayer » (§6.6.8) | Une colonne de plus dans `jobs` (migration additive) |
| Jobs ordinaires (sans épinglage) | Aucune migration | L'agent prend la **première** règle active qui correspond (§6.1-7). Si une autre règle couvre le dossier, elle peut s'appliquer à la place : anti-objectif |
| Exécution directe par l'interface | Simple | Contourne la file : pas de reprise, pas de nouveaux essais, l'interface fermée coupe tout |

## Comportement

- **Bouton :** `Exécuter maintenant` sur chaque règle de la liste, seulement si elle est **active**.
- **Fenêtre de dialogue :**
  - Titre : `Exécuter « {nom} » maintenant`.
  - Pendant l'analyse : `Analyse du dossier…`.
  - Le dossier surveillé est parcouru, avec les sous-dossiers si la règle les inclut. Les fichiers temporaires sont exclus (même filtre qu'au §6.1-2).
  - Chaque fichier est **simulé** avec la règle (§6.5). Seuls ceux dont les conditions correspondent sont listés, triés par nom, chacun avec son chemin final prévu ou son erreur.
  - En-tête : `{n} fichier(s) du dossier correspondent à la règle :`. Si d'autres fichiers ne correspondent pas, une ligne de plus : `{m} autre(s) fichier(s) ne correspondent pas aux conditions.`
  - Pied : `Simulation : aucun fichier n'a été modifié.`
  - Boutons : `Annuler` et `Traiter {n} fichier(s)`.
  - Aucun fichier ne correspond : `Aucun fichier du dossier ne correspond à la règle.` et un seul bouton, `Fermer`.
- **Plafond :**
  - Au-delà de 1000 fichiers dans le dossier, l'analyse s'arrête et rien n'est proposé.
  - Message : `Plus de 1000 fichiers dans ce dossier : affinez la règle ou choisissez un sous-dossier.`
- **Confirmation :**
  - Chaque fichier listé devient un job **épinglé** à la règle (`pinned_rule_id`), avec la même idempotence qu'au §6.6.3.
  - Un fichier déjà en file, déjà traité (même empreinte, resté en place) ou disparu entre-temps est compté comme ignoré.
  - Message : `{n} fichier(s) mis en file d'attente.`
  - S'il y a des ignorés, on ajoute : ` {m} ignoré(s) : déjà en file ou déjà traité(s).`
  - Si l'agent est arrêté, on ajoute : ` Ils seront traités au démarrage de l'agent.`
- **Agent :**
  - Un job épinglé n'utilise que sa règle, si elle est encore active, sans regarder les autres règles.
  - Les conditions sont vérifiées de nouveau au moment de l'exécution.
  - Règle désactivée ou supprimée entre-temps : le job est `ignored` (journal : `ignoré : la règle demandée est désactivée ou supprimée`).
  - Conditions qui ne correspondent plus : `ignored`, comme aujourd'hui.
  - Tout le reste est inchangé : attente de stabilité, garde anti-boucle, nouveaux essais, reprise.
- **« Réessayer »** sur un job épinglé garde l'épinglage.
- **Erreurs côté interface :**
  - `Règle introuvable.`
  - `Activez la règle pour l'exécuter.`
  - `Dossier surveillé illisible : {erreur}`
- **Pas d'IPC :** l'agent voit les nouveaux jobs à sa prochaine scrutation de la file (≤ 2 s, comme « Réessayer »), ou à son démarrage.

## Limite connue

La simulation ne modifie pas le disque. Si deux fichiers listés visent le même nom final, elle affiche ce nom deux fois. L'exécution réelle donne `nom (1)` au second (jamais d'écrasement). C'est déjà la limite documentée au §6.5.

## Laissé à l'implémenteur

Noms internes non fixés par le plan, mise en page de la fenêtre (composants shadcn existants), ordre des commits.
