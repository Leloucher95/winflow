# Winflow 0.5 : pause, plusieurs dossiers, fichier modifié, archives, dupliquer

Demandé le 2026-12-24. L'utilisateur a choisi six idées et laissé les détails à notre jugement. Les invariants
de `docs/ARCHITECTURE.md` (§6.2, §11) tiennent : ne jamais écraser un fichier, ne jamais supprimer une source sur
une supposition, ne jamais perdre un fichier accepté.

## 1. Pause générale

**Ce que voit l'utilisateur**

- Icône de notification : sous-menu « Mettre en pause » → `15 minutes`, `30 minutes`, `1 heure`, `4 heures`,
  `Jusqu'à ce que je reprenne`. Puis « Reprendre maintenant » (actif seulement en pause), « Traiter les fichiers
  arrivés pendant la pause (n) » et « Ignorer ces fichiers » (actifs seulement quand une décision est attendue).
  En pause, l'icône est grise et l'info-bulle dit « Winflow — en pause jusqu'à HH:MM » (ou « Winflow — en pause »).
- Application : dans la barre latérale, bouton « Mettre en pause » qui déplie les mêmes durées. Au-dessus de tous
  les écrans, un bandeau : « Winflow est en pause jusqu'à HH:MM » + [Reprendre] ; puis, après la pause, s'il y a eu
  des fichiers : « n fichier(s) arrivé(s) pendant la pause » + [Traiter] [Ignorer].

**Ce que fait l'agent**

- État en base (`agent_state`, clé `pause`, JSON `{"until": "<RFC 3339>" | null}`) : une pause survit au redémarrage.
- Pendant la pause : aucune prise en charge de job. Une chaîne déjà commencée se termine. Un job qui attendait la
  stabilité ou une place est rendu à la file sans compter la tentative.
- Un fichier qui arrive (ou change) pendant la pause devient un job **retenu** (`jobs.held = 1`), jamais réclamé.
- À la fin (durée écoulée ou « Reprendre ») : les règles s'appliquent de nouveau aux nouveaux fichiers et aux jobs
  d'avant la pause. Les jobs retenus **attendent la décision** : rien n'est fait sans elle, même après un redémarrage.
  Les retenus dont le fichier n'existe plus (deux relevés de suite) sont oubliés : revenu, il serait un nouveau fichier.
  « Traiter » : `held = 0`, dû maintenant. « Ignorer » : `ignored` (l'empreinte reste : le rattrapage ne le reprend pas).
- Notification à la fin : s'il y a des retenus, `Winflow — fin de la pause` / `{n} fichier(s) arrivé(s) pendant la
  pause : ouvrez Winflow ou son icône pour les traiter ou les ignorer.` Sinon, seulement si la durée s'est écoulée
  toute seule : `Les règles s'appliquent de nouveau.`
- Règles à heure fixe : une heure qui tombe pendant la pause ne déclenche jamais d'action système ni de script de
  règle système (comme une heure manquée). Une règle avec dossier met ses fichiers en file **retenus**, sans action
  système.
- Règles d'inactivité : rien pendant la pause, le suivi repart de zéro à la reprise, et l'agent ne retient plus la
  mise en veille du PC.
- Une action système en compte à rebours est annulée par la mise en pause ; aucune ne démarre pendant la pause.
- « Exécuter maintenant » et « Réessayer » pendant la pause : mis en file (non retenus), traités à la reprise.
  « Exécuter maintenant » sur un fichier retenu vaut décision.
- Rattrapage au démarrage : si une pause est en base (même finie entre-temps), ses fichiers sont retenus.
- `Annuler une exécution` reste possible : c'est un geste explicite.

**IPC** : `Pause { minutes: Option<u32> }` (`None` : jusqu'à la reprise ; 1 à 10 080, sinon erreur
`Durée de pause invalide.`), `Resume`, `DecideHeld { process: bool }`. `AgentStatus` gagne `pause: Option<PauseInfo>`
(`{ until: Option<String> }`) et `held_files: usize`, tous deux avec `serde(default)` : l'interface neuve doit
savoir lire l'état d'un agent 0.4 pour le remplacer.

## 2. Dupliquer une règle

Bouton « Dupliquer » sur chaque ligne de la liste. Il ouvre l'éditeur sur une copie **non enregistrée** : même
déclencheur, même flux, même état actif, nom « {nom} (copie) », puis « (copie 2) »… si le nom est pris. Rien n'est créé
tant qu'on n'enregistre pas. Aucun code côté Rust.

## 3. Plusieurs dossiers

- `Trigger::FileAppeared { folders: Vec<PathBuf>, recursive, changes, replace }` et `Trigger::AtTime { …, folders, recursive }`
  (vide = règle système). `recursive` vaut pour tous les dossiers.
- Lecture compatible : l'ancien `folder` (chaîne ou `null`) est accepté (`serde(alias)`), sans migration.
  `DEFINITION_SCHEMA_VERSION` passe à 3 : une 0.4 refuse la règle avec un message clair. Avant la première écriture au
  format 3, copie unique `winflow-avant-0.5.db`, comme pour la 0.4.
- `Trigger::folders() -> (&[PathBuf], bool)` remplace `folder()`.
- Validation : au moins un dossier pour `FileAppeared`, tous absolus, même message qu'avant. Doublons retirés à
  l'enregistrement.
- Parcours (« Exécuter maintenant », dossier planifié) : chaque fichier une fois, 1000 au total. Un dossier illisible
  n'arrête pas les autres : l'aperçu le dit (`RunNowPreview.unreadable`), le lot planifié n'éteint alors pas le PC. Tous
  illisibles : erreur comme avant.

## 4. Fichier modifié

- Case « Aussi quand un fichier déjà là est modifié » (`changes`, faux par défaut).
- Le watcher envoie `FileEvent { path, changed }`. Une modification ne compte que si l'empreinte du fichier a vraiment
  changé depuis ce que le watcher en savait (un simple attribut touché par OneDrive ou l'antivirus ne compte pas) : il
  garde l'empreinte des fichiers des dossiers concernés, relevée au démarrage de la surveillance.
- `jobs.changed = 1` : seules les règles avec `changes` peuvent prendre un tel job.
- L'empreinte du job est relevée à nouveau juste avant la sélection : c'est celle du fichier vraiment traité.
- Un enregistrement fait **pendant** le traitement n'est pas perdu : à la fin d'un job, si une règle `changes` couvre
  son fichier et que l'empreinte a changé, il est remis en file.
- Un fichier que Winflow n'a pas écrit (étape Copier, Notifier…) n'est plus considéré comme « produit par Winflow ».
- Un fichier encore ouvert en écriture (Excel) n'est pas un échec pour ces règles : le job est reporté de 30 s sans
  compter la tentative, jusqu'à la fermeture. Exception, vue à l'essai avec le vrai Word : un document ouvert dans Office
  est lu tout de suite si la règle le laisse en place, car Office écrit à côté puis renomme.
- **Les versions ne s'empilent pas** : sous cette case, « Remplacer ce que la règle avait produit la fois d'avant »
  (`replace`, coché d'office dans l'interface quand on coche `changes`, sans effet sans lui). Au moment de poser un
  fichier, quelle que soit l'action (copie, PDF, renommage, déplacement, archive), si le nom est pris par un résultat que
  **cette règle** a produit depuis **ce même fichier** (même chemin, même date de création) et que personne n'a touché
  depuis (empreinte de fin d'exécution), ce résultat part à la Corbeille et son nom est repris. Sinon, nom suivant,
  comme toujours. Un autre fichier arrivé sous le même nom ne remplace donc rien, et rien n'est remplacé sur
  un disque sans Corbeille, ni par une règle qui emporte le fichier lui-même. Décoché : une version par
  enregistrement.

## 5. Contenu d'une archive

- `Condition::ArchiveContent { any_of: Vec<String>, only: bool }`. `only` : tous les fichiers de l'archive ont une de
  ces extensions ; sinon : au moins un. Extensions normalisées comme `Extension`.
- Archives lues : `.zip` et `.cbz` (`ARCHIVE_EXTENSIONS`). Autre format, archive illisible ou sans fichier : la condition
  est fausse. On ne lit que la table des matières.
- Ne comptent pas : dossiers, `__MACOSX/`, `.DS_Store`, `Thumbs.db`, `desktop.ini`.
- Un fichier verrouillé est une erreur passagère (nouvel essai), jamais un « non ».

## 6. Décompresser et compresser

- `Action::Extract` : extrait dans un dossier du même nom, à côté de l'archive (`Photos.zip` → `Photos\`, sinon
  `Photos (1)\`). Le chemin **continue avec l'archive**. Extraction dans un dossier de travail
  `.winflow-{job}-{étape}.partial`, puis renommage en une fois : jamais de dossier à moitié rempli sous son vrai nom.
  Dates des fichiers conservées. Ce qui en sort n'est pas repris par les règles.
- `Action::Compress { keep_source }` (vrai par défaut) : `rapport.docx` → `rapport.zip`. Le chemin **continue avec le
  .zip**. L'original n'est supprimé qu'après relecture du .zip, octet par octet. Déjà un `.zip` : rien.
- Refus (erreurs définitives, rien n'est laissé sur le disque) : pas une archive `.zip`/`.cbz`, illisible, protégée par
  mot de passe, chemin qui sort du dossier, plus de 100 000 fichiers, plus de 1 Gio **et** plus de 200 fois la taille de
  l'archive. Les liens symboliques sont sautés. Les noms sont rendus valides pour Windows.
- Annulation : le dossier extrait ou le .zip va à la Corbeille, s'il est intact.
