# Winflow — Spécification d'architecture (v1)

> Document de référence. Toute décision d'implémentation doit pouvoir se justifier par une section de ce fichier. Si une tâche du plan contredit ce document, **ce document gagne** et le plan doit être corrigé.

## 1. Vision

Winflow est un moteur d'automatisation **local** pour Windows. L'utilisateur décrit des règles :

> **Quand** un fichier apparaît dans un dossier, **si** il remplit ces conditions, **alors** exécuter ces actions.

Les règles tournent en arrière-plan, même quand l'interface est fermée, sans cloud et sans compte.

Projet personnel : l'objectif v1 est un outil que l'auteur utilise **réellement** tous les jours (tri des téléchargements, renommage des scans, conversion de documents), pas une plateforme.

## 2. Périmètre

### Dans la v1

| Domaine | Contenu |
|---|---|
| Déclencheur | `FileAppeared` : un fichier est créé dans un dossier, ou y est déplacé/renommé. Option récursive. |
| Conditions | Extension, nom contient, nom correspond à un glob, taille min, taille max. Combinaison **toutes** (ET) ou **au moins une** (OU). |
| Actions | Renommer (gabarit), Changer l'extension, Déplacer, Copier, Convertir en PDF, Notifier. Exécutées en séquence, chaque action reçoit le chemin produit par la précédente. |
| UI | Liste des règles (activer/désactiver), éditeur Quand/Si/Alors en formulaire, aperçu du renommage, **simulation d'une règle sur un fichier réel** (§6.5), historique des exécutions, état de l'agent. |
| Agent | Processus utilisateur en arrière-plan, lancé à l'ouverture de session. |
| Stockage | SQLite local. |

### Hors v1 (roadmap, ne pas implémenter)

Éditeur graphique en nœuds (React Flow), déclencheurs planifiés (cron), exécution de scripts, API HTTP/connecteurs cloud natifs, automatisation d'interface (clics), OCR/IA, plugins, marketplace, branchements conditionnels dans les actions, multi-utilisateurs.

> Le « cloud » de la v1 passe par l'action **Copier** vers un dossier synchronisé (Google Drive pour ordinateur, OneDrive, Dropbox). Aucune API, aucun OAuth.

## 3. Vue d'ensemble

```
┌──────────────────────────── Session Windows de l'utilisateur ────────────────────────────┐
│                                                                                           │
│  ┌───────────────────────────┐        IPC (named pipe, JSON lines)    ┌────────────────┐  │
│  │  Winflow (Tauri 2)        │ ─────── Ping / Status / Reload ──────▶ │ winflow-agent  │  │
│  │  React + TS (UI)          │                                        │ Rust + Tokio   │  │
│  │  src-tauri (commandes)    │                                        │                │  │
│  └─────────────┬─────────────┘                                        │ notify ──▶     │  │
│                │ lecture/écriture règles                              │ filtre ──▶     │  │
│                │ lecture historique                                   │ stabilité ──▶  │  │
│                ▼                                                      │ dispatcher ──▶ │  │
│        ┌───────────────────────┐  ◀──── lecture règles / écriture runs │ moteur (core)  │  │
│        │ %APPDATA%\Winflow\    │ ───────────────────────────────────▶ └────────────────┘  │
│        │   winflow.db (WAL)    │                                                          │
│        │   logs\               │                                                          │
│        └───────────────────────┘                                                          │
└───────────────────────────────────────────────────────────────────────────────────────────┘
```

- **La base SQLite est la source de vérité.** L'UI écrit les règles, puis envoie `Reload` à l'agent. Si l'agent est arrêté, l'enregistrement réussit quand même ; l'agent relira la base au démarrage.
- **L'agent ne dépend jamais de l'UI.** Il peut tourner seul indéfiniment.
- **L'UI ne dépend pas de l'agent** pour afficher les règles et l'historique (lecture directe de la base).

## 4. Organisation du code

Workspace Cargo + application Tauri :

```
winflow/
├── Cargo.toml                    # workspace
├── crates/
│   ├── core/      winflow-core      # modèle, conditions, gabarits, actions, moteur. Pur Rust, un seul cfg(windows).
│   ├── store/     winflow-store     # SQLite : migrations, règles, historique.
│   ├── ipc/       winflow-ipc       # protocole + client/serveur local socket.
│   ├── platform/  winflow-platform  # tout ce qui est spécifique OS : toasts, autostart, convertisseurs PDF.
│   └── agent/     winflow-agent     # binaire : watcher, filtre, stabilité, dispatcher, serveur IPC.
└── apps/desktop/                    # Tauri 2 : src-tauri/ (Rust) + src/ (React/TS)
```

Règle de dépendance (aucune autre flèche autorisée) :

```
core ◀── store ◀── agent ──▶ ipc
  ▲                  │
  └──── platform ◀───┘
desktop(src-tauri) ──▶ core, store, ipc, platform
```

`winflow-core` ne fait **aucun** appel OS spécifique : la conversion PDF et les notifications y sont des **traits** (`PdfConverter`, `Notifier`), implémentés dans `winflow-platform`. Cela permet de tester tout le moteur sur Linux/macOS. Seule exception : nommer un dossier sans jamais remplacer un fichier (`rename_new`), que la bibliothèque standard ne garantit pas sous Windows.

## 5. Modèle de données

### 5.1 Règle

```rust
pub struct Rule {
    pub id: Option<i64>,          // None = pas encore enregistrée
    pub name: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub flow: Flow,
}

pub struct Flow {                 // le flux : nœuds reliés par des liens
    pub trigger_position: Option<Position>,
    pub nodes: Vec<Node>,         // le déclencheur n'y est pas : il reste un champ de la règle
    pub edges: Vec<Edge>,
}
pub struct Node { pub id: String, pub position: Option<Position>, pub kind: NodeKind }
pub enum NodeKind { Action { action: Action }, Branch { cases: Vec<Case> } }
pub struct Case  { pub id: String, pub label: String, pub match_mode: MatchMode, pub conditions: Vec<Check> }
pub struct Check { pub negate: bool, pub condition: Condition }
pub struct Edge  { pub from: String, pub port: String, pub to: String }

pub enum Trigger {
    FileAppeared { folders: Vec<PathBuf>, recursive: bool,
                   changes: bool,     // aussi quand un fichier déjà là est enregistré à nouveau
                   replace: bool },   // alors le résultat de la fois d'avant cède sa place (§6.2)
    AtTime { time: String /* HH:MM */, days: Vec<Day> /* vide = chaque jour */, date: Option<String> /* AAAA-MM-JJ : une seule fois */,
             folders: Vec<PathBuf>, recursive: bool },       // sans dossier : règle « système »
    Idle   { minutes: u32 /* >= 5 */, max_network_kib_per_s: Option<u32>, max_cpu_percent: Option<u8> },
}
pub enum MatchMode { All, Any }
pub enum Condition {
    Extension    { any_of: Vec<String> },          // minuscules, sans point : ["docx","doc"]
    NameContains { text: String, case_sensitive: bool },
    NameGlob     { pattern: String },              // sur le nom de fichier complet, insensible à la casse
    SizeAtLeast  { bytes: u64 },
    SizeAtMost   { bytes: u64 },
    ArchiveContent { any_of: Vec<String>, only: bool }, // fichiers d'un .zip ou .cbz : tous (only), ou au moins un
}
pub enum Action {
    Rename       { template: String },             // gabarit du NOM SANS EXTENSION
    Move         { destination: PathBuf },
    Copy         { destination: PathBuf },
    ConvertToPdf { keep_source: bool },
    ChangeExtension { extension: String },          // minuscules, sans point : "cbz"
    Extract,                                       // .zip ou .cbz → dossier du même nom
    Compress     { keep_source: bool },            // → .zip du même nom
    Notify       { title: String, body: String },  // gabarits autorisés
    Power        { mode: PowerMode, countdown_secs: u32 }, // Shutdown | Restart | Sleep | Hibernate ; dernière action, 30 à 600 s
    RunScript    { script: String, timeout_secs: u32 },    // source PowerShell, délai de 1 à 3600 s (300 par défaut)
}
```

**Ports.** Le déclencheur (identifiant `trigger` dans les liens) et une action ont une sortie `out`. Un embranchement a une sortie par cas (l'identifiant du cas) et une sortie `else` (« Sinon »). Un port sans lien est permis : le chemin s'arrête là, normalement.

**Un fichier suit toujours un seul chemin** : à un embranchement, le premier cas vrai, de haut en bas, sinon « Sinon ». Une exécution reste donc une *suite* d'étapes, même si la règle est un graphe, et deux branches peuvent se rejoindre.

**Règles de la v0.3** (`schemaVersion` 1 : `matchMode`, `conditions`, `actions`). Converties à la lecture, sans perte (`rule_v1`) : un embranchement à un cas « Correspond » s'il y a des conditions, puis les actions en ligne, identifiants `n1`, `n2`… Une règle n'est réécrite au format 2 (`schemaVersion` 2) que lorsqu'on l'enregistre. La v0.3 ne sait pas lire ce format : avant la première écriture, la base est copiée une fois dans `winflow-avant-0.4.db`, jamais écrasée ; si la copie échoue, rien n'est enregistré. Une règle figée au format 1 dans un job en cours est convertie de la même façon, et ses étapes déjà faites sont rattachées à l'action de même rang.

**Règles de la v0.4** (`schemaVersion` 2) : un seul `folder` par déclencheur. Lues telles quelles (l'ancien nom et l'ancienne forme sont acceptés), écrites au format 3 à l'enregistrement, après une copie unique `winflow-avant-0.5.db`. Il y a une copie par ancien format rencontré.

Sérialisation JSON : `serde` avec `#[serde(tag = "type", rename_all = "camelCase")]` sur les enums et `rename_all = "camelCase"` sur les structs ; sur les enums, `rename_all_fields = "camelCase"` est aussi nécessaire (`rename_all` ne renomme que les variantes, pas leurs champs). Les types TypeScript sont **générés** par `ts-rs` dans `apps/desktop/src/bindings/`. Ils ne sont jamais écrits à la main.

### 5.2 Validation (`Rule::validate`)

Messages en français, renvoyés tels quels à l'UI :

| Règle | Message |
|---|---|
| `name.trim()` non vide | `Le nom de la règle est obligatoire.` |
| au moins un dossier surveillé, tous absolus (un dossier répété ne compte qu'une fois, sans message) | `Le dossier surveillé doit être un chemin absolu.` |
| au moins une action | `Ajoutez au moins une action.` |
| tout nœud atteignable depuis le déclencheur | `L'étape « {étape} » n'est reliée à rien.` |
| pas de cycle | `Le flux contient une boucle.` |
| au plus un lien par sortie | `Une sortie ne peut mener qu'à une étape.` |
| tout lien mène à une étape connue | `Un lien mène à une étape inconnue.` |
| chaque cas a un nom | `Donnez un nom à chaque cas.` |
| chaque cas a au moins une condition | `Le cas « {cas} » n'a aucune condition.` |
| pas de condition vide (extensions, texte ou motif) ; refusée à l'enregistrement seulement, une règle de la v0.3 qui en a une continue de tourner | `Le cas « {cas} » a une condition vide.` |
| une seule action `Power` | `Une seule action « Éteindre / redémarrer / veille » par règle.` |
| règle système : pas d'embranchement | `Cette règle ne porte sur aucun fichier : l'embranchement n'est pas possible.` |
| destination Move/Copy absolue | `La destination doit être un chemin absolu.` |
| gabarit Rename non vide et rendu valide | `Gabarit invalide : {détail}` |
| au plus un `ConvertToPdf` **par chemin** | `Une seule conversion PDF par chemin.` |
| motif `NameGlob` valide | `Motif invalide : {pattern}` |
| extension cible de `ChangeExtension` non vide | `Indiquez la nouvelle extension.` |
| extension cible sans `< > : " / \ \| ? *`, espace, point ni caractère de contrôle | `Extension invalide : {valeur}` |
| extension cible normalisée (espaces et points en tête retirés, minuscules) | (normalisation silencieuse) |
| extensions sans point, normalisées | (normalisation silencieuse, pas d'erreur) |
| `AtTime.time` au format `HH:MM` | `Heure invalide : utilisez HH:MM.` |
| `AtTime.date` valide si présente | `Date invalide : utilisez AAAA-MM-JJ.` |
| `Idle.minutes` au moins 5 | `La durée d'inactivité doit être d'au moins 5 minutes.` |
| `Idle.max_cpu_percent` entre 1 et 100 | `Le seuil processeur doit être entre 1 et 100 %.` |
| `Power.countdown_secs` entre 30 et 600 | `Le compte à rebours doit être entre 30 et 600 secondes.` |
| règle système (`Idle`, ou `AtTime` sans dossier) : seules les actions sans fichier | `Cette règle ne porte sur aucun fichier : l'action « {libellé} » n'est pas possible.` |
| `Power` en dernière position | `L'action « {libellé} » doit être la dernière.` |

### 5.3 Schéma SQLite

```sql
CREATE TABLE rules (
  id          INTEGER PRIMARY KEY,
  name        TEXT    NOT NULL,
  enabled     INTEGER NOT NULL,
  definition  TEXT    NOT NULL,   -- JSON {schemaVersion: 3, trigger, flow} ; les formats 1 et 2 sont lus aussi (§5.1)
  created_at  TEXT    NOT NULL,   -- RFC 3339
  updated_at  TEXT    NOT NULL
);
CREATE TABLE runs (
  id          INTEGER PRIMARY KEY,
  rule_id     INTEGER REFERENCES rules(id) ON DELETE SET NULL,
  rule_name   TEXT    NOT NULL,   -- copie : l'historique survit à la suppression de la règle
  source_path TEXT    NOT NULL,
  final_path  TEXT,
  status      TEXT    NOT NULL CHECK (status IN ('success','failed')),
  error       TEXT,
  steps       TEXT    NOT NULL,   -- JSON Vec<StepRecord>
  started_at  TEXT    NOT NULL,
  finished_at TEXT    NOT NULL
);
CREATE INDEX runs_started_at ON runs(started_at DESC);

-- Migration 2 : file de tâches durable (§6.6)
CREATE TABLE jobs (
  id               INTEGER PRIMARY KEY,
  source_path      TEXT    NOT NULL,   -- chemin d'arrivée du fichier
  path_key         TEXT    NOT NULL,   -- source_path normalisé (minuscules sous Windows)
  fingerprint      TEXT    NOT NULL,   -- "{taille}:{mtime_ms}:{création_ms ou -}"
  state            TEXT    NOT NULL CHECK (state IN ('queued','running','done','ignored','failed','dead')),
  attempts         INTEGER NOT NULL DEFAULT 0,   -- prises en charge (§6.6.4)
  next_attempt_at  TEXT    NOT NULL,   -- RFC 3339 UTC
  owner            TEXT,               -- instance d'agent qui tient le job (state = running)
  rule_id          INTEGER REFERENCES rules(id) ON DELETE SET NULL,
  rule_snapshot    TEXT,               -- JSON Rule figée au début de la 1re étape
  current_path     TEXT    NOT NULL,   -- où est le fichier après la dernière étape terminée
  step_index       INTEGER NOT NULL DEFAULT 0,   -- prochaine étape à exécuter
  step_intent      TEXT,               -- JSON StepIntent de l'étape commencée, NULL sinon (§6.6.5)
  steps            TEXT    NOT NULL DEFAULT '[]', -- JSON Vec<StepRecord> des étapes terminées
  produced         TEXT    NOT NULL DEFAULT '[]', -- JSON Vec<chemin> créés par le moteur
  last_error       TEXT,
  first_started_at TEXT,
  created_at       TEXT    NOT NULL,
  updated_at       TEXT    NOT NULL
);
CREATE UNIQUE INDEX jobs_one_active_per_file ON jobs(path_key) WHERE state IN ('queued','running');
CREATE INDEX jobs_due ON jobs(state, next_attempt_at);
CREATE INDEX jobs_by_fingerprint ON jobs(path_key, fingerprint);
CREATE TABLE agent_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);  -- last_alive_at
ALTER TABLE runs ADD COLUMN job_id INTEGER REFERENCES jobs(id) ON DELETE SET NULL;
CREATE INDEX runs_job_id ON runs(job_id);
ALTER TABLE runs ADD COLUMN undo TEXT;        -- JSON : données d'annulation de l'exécution
ALTER TABLE runs ADD COLUMN undone_at TEXT;   -- RFC 3339, renseigné une fois l'exécution annulée
ALTER TABLE jobs ADD COLUMN held INTEGER NOT NULL DEFAULT 0;     -- arrivé pendant une pause : attend une décision (§8)
ALTER TABLE jobs ADD COLUMN changed INTEGER NOT NULL DEFAULT 0;  -- déjà là, enregistré à nouveau : règles « changes » seulement
```

PRAGMA à l'ouverture : `journal_mode=WAL`, `synchronous=FULL` (une transaction validée survit à une coupure de courant), `busy_timeout=5000`, `foreign_keys=ON`. Migrations versionnées par `PRAGMA user_version` : chacune est appliquée dans une transaction `BEGIN IMMEDIATE` qui relit `user_version`, si bien que l'interface et l'agent qui ouvrent en même temps une ancienne base ne l'appliquent jamais deux fois. L'historique est élagué aux **1000** dernières exécutions ; les jobs terminés sont purgés après **30 jours** (§6.6.3).

Emplacement : `%APPDATA%\Winflow\` (`dirs::data_dir()/Winflow`), surchargeable par la variable d'environnement `WINFLOW_DATA_DIR` (tests, dev).

## 6. Sémantique d'exécution

### 6.1 Pipeline d'un événement

1. **Watcher** (`notify` + `notify-debouncer-full`, fenêtre 500 ms) : émet un chemin pour toute création ou renommage-vers d'un **fichier** dans un dossier surveillé. Pour les règles `changes`, il émet aussi les modifications d'un fichier déjà là, si son empreinte (§6.6.3) n'est plus celle qu'il connaissait : relevée au démarrage de la surveillance, puis à chaque événement. Un attribut touché par un antivirus ou un client cloud ne compte donc pas.
2. **Filtre** : ignore les fichiers temporaires et système (`~$*`, `.~lock.*#`, `*.tmp`, `*.crdownload`, `*.part`, `*.partial`, `desktop.ini`, `Thumbs.db`) et tout ce qui est dans un dossier d'extraction en cours (`.winflow-*.partial`).
3. **Anti-boucle** : ignore tout chemin que le moteur lui-même a produit dans les **10 dernières secondes** (`RecentWrites`, en mémoire). Chaque chemin est enregistré **avant** d'être créé, et vérifié à nouveau après l'attente de stabilité puis une fois la place d'exécution obtenue, juste avant la sélection : un renommage suivi d'une action lente ne redéclenche pas la règle. Un chemin qu'aucune règle active ne couvre est ignoré ici aussi. Un script ne dit pas ce qu'il écrit : un fichier modifié dans le dossier du fichier traité **pendant** l'exécution d'un script (à 1 s près, et jusqu'à 60 s après la fin pour les événements tardifs) est ignoré à la sélection (`ScriptWindows`), sauf pour « Exécuter maintenant ». Un fichier copié ou déplacé là pendant ce temps garde sa date de modification plus ancienne et est traité ; un fichier fraîchement écrit par un autre programme dans ce dossier pendant le script ne l'est pas.
4. **Mise en file** : le chemin devient un **job** enregistré en base (§6.6.3) avant toute autre chose. Dès cet instant, un arrêt brutal de l'agent ou de Windows ne le perd plus. Un événement pour un fichier qui a déjà un job actif, ou dont l'empreinte a déjà été traitée, est absorbé.
5. **Prise en charge** : un worker réclame le job (`queued` → `running`, §6.6.4).
6. **Stabilité** : attend que la taille soit inchangée sur **2 relevés consécutifs espacés de 500 ms**, qu'aucun autre programme ne tienne le fichier **en écriture** (Windows : ouverture qui ne partage que la lecture ; un lecteur, comme une visionneuse PDF, ne bloque pas) et qu'aucun fichier `<nom>.part` voisin n'existe (téléchargement Firefox). Le délai de **60 s** ne court que **sans progression** : un fichier qui grossit (copie lente de plusieurs Go) est attendu jusqu'à un plafond de **30 min**. Si le fichier disparaît pendant l'attente : job `ignored`, sans historique. Si le délai ou le plafond expire : **nouvel essai programmé** (erreur passagère, §6.6.6) ; pour une règle `changes`, simple report de 30 s sans compter la tentative (un classeur peut rester ouvert des heures). Un document ouvert dans Word, Excel ou PowerPoint (fichier `~$…` voisin) est lu sans attendre sa fermeture si la règle `changes` le laisse en place : Office écrit à côté puis renomme, ce qui est là est toujours complet. L'attente de stabilité n'occupe pas de place d'exécution.
7. **Sélection** : au moment de l'exécution, avec les règles **du moment**, parcourt les règles actives **par id croissant**. Seules les règles `FileAppeared` sont candidates (les règles `AtTime` et `Idle` sont déclenchées par le planificateur, §8 ; un job épinglé accepte aussi le dossier d'une règle `AtTime`). La **première** règle dont le déclencheur couvre le chemin et dont le flux mène ce fichier à **au moins une action** est exécutée. Les suivantes sont ignorées (« la première règle gagne »). Aucune règle ne correspond : job `ignored`, rien dans l'historique. La règle choisie est **figée** dans le job (`rule_snapshot`) : une reprise termine la chaîne commencée, même si la règle a été modifiée entre-temps. Un job **épinglé** à une règle (« Exécuter maintenant », §6.6.3) ne considère que cette règle : si elle n'est plus active, le job est `ignored` ; ses conditions et son déclencheur sont revérifiés comme pour toute sélection.
8. **Exécution durable** : étapes du chemin en séquence, dans `spawn_blocking`, chacune encadrée par le journal d'étapes (§6.6.5). Arrêt à la première erreur. Les fichiers produits sont ajoutés à `RecentWrites` et au job.
9. **Issue** : succès → job `done` ; erreur passagère → nouvel essai avec délai croissant, puis `dead` après **5** tentatives ; autre erreur → `failed` (§6.6.6). À l'issue finale (`done`, `failed`, `dead`), un `run` est enregistré dans la même transaction que le changement d'état du job. Un essai intermédiaire n'est pas un `run`.
10. **Échec** : à l'issue finale seulement, notification Windows `Winflow — échec` / `{rule_name} : {erreur}` (suffixe « (abandonné après 5 tentatives) » pour `dead`).

Concurrence : au plus **4** exécutions simultanées (sémaphore Tokio) et au plus **16** jobs pris en charge à la fois (attente de stabilité comprise).

### 6.2 Actions

| Action | Effet | Chemin transmis à l'action suivante |
|---|---|---|
| `Rename` | Renomme dans le même dossier. Nouveau nom = `sanitize(render(template)) + "." + ext_d'origine`. | Le nouveau chemin |
| `Move` | Crée la destination si besoin. `fs::rename` ; si le volume diffère, copie puis supprime la source **après** copie réussie. | Le nouveau chemin |
| `Copy` | Copie dans la destination (créée si besoin). | **Le chemin d'origine** (la copie est une branche latérale) |
| `ConvertToPdf` | Convertit vers un dossier temporaire puis place `{stem}.pdf` à côté de la source. Supprime la source si `keep_source == false`. | Le PDF |
| `ChangeExtension` | Dans le même dossier, même nom : `nom.zip` → `nom.cbz` (`unique_destination` en cas de collision). Déplacement comme `Rename`, rien n'est copié ni recompressé. Extension déjà identique (casse ignorée) : aucune opération, note « Extension inchangée ». Fichier sans extension : l'extension est ajoutée. Reprise après plantage : comme `Rename`. | Le nouveau chemin |
| `Extract` | Extrait un `.zip` ou `.cbz` dans un dossier du même nom, à côté (`unique_destination`). Le dossier est rempli sous un nom de travail `.winflow-{job}-{étape}.partial`, puis renommé en une fois. Refus définitif, sans rien laisser : pas une archive, illisible, mot de passe, chemin qui sort du dossier, plus de 100 000 fichiers, plus de 1 Gio **et** de 200 fois sa taille (mesuré, pas déclaré). Liens symboliques sautés, noms rendus valides, dates conservées. Le contenu n'est pas repris par les règles. | **L'archive** |
| `Compress` | Met le fichier dans `{stem}.zip`, à côté. Supprime la source si `keep_source == false`, après relecture du `.zip` octet par octet. Déjà un `.zip` : aucune opération. | Le `.zip` |
| `Notify` | Toast Windows avec `title`/`body` rendus comme gabarits. | Inchangé |
| `RunScript` | Exécute le script avec vos droits dans un `powershell.exe` caché (`-NoProfile -NonInteractive -ExecutionPolicy Bypass -File`, fichier temporaire UTF-8 avec BOM dans `{data_dir}\tmp`, supprimé ensuite). Variables `WINFLOW_FILE` (règles sur fichier seulement) et `WINFLOW_RULE`. Jamais exécuté en simulation, jamais rejoué après un arrêt de l'agent ; un run qui contient un script réussi n'est pas annulable. Dans une règle système (`AtTime` sans dossier, `Idle`), les scripts s'exécutent dans l'ordre sur leur propre fil, avant l'action `Power` ; le premier échec arrête la suite et empêche l'extinction. Limite connue : si l'agent s'arrête pendant le script d'une règle système, le script n'est pas rejoué et aucune ligne d'historique n'est écrite pour lui. | Inchangé |

**Invariant absolu : Winflow n'écrase jamais un fichier existant.** Toute collision est résolue par `unique_destination` : `nom.ext`, puis `nom (1).ext`, `nom (2).ext`… Le fichier est ensuite posé par une opération qui échoue si le nom a été pris entre-temps (lien physique puis suppression, ou copie en création exclusive), et Winflow passe alors au numéro suivant. Le nom du PDF est choisi après la conversion.

**Remplacer la version précédente** (`replace`, avec `changes` seulement). Ce n'est pas une exception à l'invariant : si le nom voulu (numéroté ou non) est tenu par un résultat que **cette règle** a produit depuis **ce même fichier** (même chemin, même date de création) et que personne n'a touché depuis (empreinte de fin d'exécution), ce résultat part à la Corbeille juste avant la pose, et son nom redevient libre. Tout autre fichier garde sa place et le nouveau prend le numéro suivant. Rien n'est remplacé sur un disque sans Corbeille (réseau, clé USB) : le numéro suivant est pris. Rien non plus si la règle emporte le fichier lui-même (`Flow::leaves_the_file`) : le prochain à porter son nom serait un autre fichier.

**Aucun fichier tronqué sous un vrai nom.** Toute écriture qui copie des octets (`Copy`, `Move` vers un autre volume, pose du PDF, renommage sur un volume sans liens physiques) écrit d'abord un fichier de travail `.winflow-{job}-{étape}.partial` dans le dossier cible (ignoré par le filtre, §6.1-2), le vide sur le disque (`sync_all`, comme toute copie d'octets avant la suppression d'une source), puis le pose sous le nom final par lien physique, et supprime le fichier de travail. Une erreur supprime le fichier de travail. Limite assumée : sur un volume sans liens physiques (FAT32, exFAT, certains partages), la pose finale est une copie en création exclusive ; un arrêt brutal pendant cette copie peut laisser un fichier tronqué sous le nom final (jamais à la place d'un fichier existant, et la source est conservée).

**Embranchement.** Il ne touche pas au disque. Ses conditions regardent le fichier **tel qu'il est à ce moment du chemin** : nom après un renommage, `.pdf` après une conversion ; après `Copy`, c'est toujours l'original. Il est journalisé comme une étape : `action = "branch"`, entrée et sortie identiques, `port` et `label` du cas suivi. L'annulation l'ignore. `StepRecord` porte `nodeId`, `port` et `label`, tous facultatifs (absents des exécutions de la v0.3).

**L'avancement se compte en actions**, jamais en embranchements : « En cours (étape k/n) », « rien n'est commencé » et l'anti-boucle ignorent les étapes `branch`.

**Action système sur un lot** (dossier planifié, « Exécuter maintenant ») : elle part en fin de lot si aucun fichier n'a échoué, et si au moins un fichier l'a atteinte, ou si la règle n'a pris aucun fichier. Elle ne part pas quand tous les fichiers traités ont suivi un autre chemin.

### 6.3 Gabarits

Le gabarit de `Rename` produit le **nom sans extension** (l'extension d'origine est conservée automatiquement, ce qui évite de perdre `.pdf` par oubli).

| Jeton | Valeur |
|---|---|
| `{name}` | nom d'origine sans extension |
| `{ext}` | extension d'origine sans point (vide si aucune) |
| `{date}` | date d'exécution `%Y-%m-%d` |
| `{date:FMT}` | date d'exécution, format `chrono` |
| `{modified}` / `{modified:FMT}` | date de dernière modification du fichier |
| `{{` / `}}` | accolade littérale |

Piège : dans un gabarit `Rename`, `{ext}` produit une double extension (`{name}.{ext}` → `scan.pdf.pdf`), puisque l'extension d'origine est ajoutée automatiquement. `{ext}` est surtout utile dans `Notify`.

Jeton inconnu → `TemplateError::UnknownToken(nom)`. Accolade non fermée → `TemplateError::Unclosed`.

### 6.4 Assainissement des noms (Windows)

`sanitize_file_stem` :
- remplace `< > : " / \ | ? *` et les caractères de contrôle (0x00–0x1F) par `_` ;
- supprime les points et espaces finaux ;
- si le résultat (insensible à la casse) vaut `CON PRN AUX NUL COM1…COM9 LPT1…LPT9`, ajoute `_` ;
- chaîne vide → `_` ;
- tronque à **200** caractères (marge sous `MAX_PATH`).

### 6.5 Simulation

Avant d'activer une règle, l'utilisateur peut la **simuler** sur un fichier de son choix (« Tester sur un fichier… »). La simulation suit le chemin du fichier à travers les embranchements et calcule pour chaque action le nom qu'elle produirait, avec les mêmes fonctions que l'exécution réelle (`plan_action`, partagée avec `apply`), y compris la résolution des collisions (§6.2). Elle n'écrit **rien** sur le disque : ni création de dossier, ni copie, ni conversion, ni notification.

Limites assumées : le déclencheur est ignoré (le fichier d'essai peut être n'importe où) ; les collisions entre deux étapes d'une même chaîne sont approximatives, puisque le disque n'est pas modifié entre les étapes ; la présence d'un convertisseur PDF n'est pas vérifiée (l'éditeur l'indique déjà, §7) ; après une conversion ou un script, la taille et le contenu sont inconnus, et une condition de taille utilise ceux d'origine (l'interface le dit).

### 6.6 File de tâches durable

#### 6.6.1 Garanties

- **Aucun fichier accepté n'est perdu** si l'agent est tué, plante, ou si Windows redémarre : le job est en base avant tout traitement, et repris au démarrage suivant.
- **Les fichiers arrivés pendant l'arrêt de l'agent sont traités** au démarrage, si l'arrêt a duré **7 jours** au plus (§6.6.7).
- **Une chaîne interrompue reprend où elle s'était arrêtée** : une étape terminée n'est jamais refaite ; une étape interrompue est soit constatée terminée, soit refaite.
- **Au moins une fois, jamais de perte** : dans le doute, Winflow refait une étape et accepte un doublon (`nom (1).ext`) ; il ne supprime **jamais** une source sur une supposition. Les invariants du §6.2 et du §11 tiennent en toute circonstance. Une notification (`Notify`) peut être rejouée après une reprise.
- Hypothèse : **un seul agent à la fois** (§8, `Ping`). Il n'y a donc ni bail ni battement par job : au démarrage, tout job resté `running` est orphelin.

Le code reste réparti selon la règle de dépendance du §4 : `core` porte le journal d'étapes et la réconciliation (sans appel OS, testables partout), `store` la table `jobs`, `agent` les workers, la reprise et le rattrapage.

#### 6.6.2 États d'un job

```
             ┌──────────── erreur passagère, tentatives < 5 ───────────┐
             ▼                                                         │
 (événement) queued ──prise en charge──▶ running ──┬─▶ done     (succès, run « success »)
             ▲                              │      ├─▶ ignored  (aucune règle / fichier disparu, pas de run)
             │                              │      ├─▶ failed   (erreur non passagère, run « failed »)
             └── démarrage : running orphelin┘      └─▶ dead     (5 tentatives épuisées, run « failed »)
 « Réessayer » (UI) : failed | dead ──▶ queued
```

`done`, `ignored`, `failed`, `dead` sont terminaux. Dans l'interface, un job `running` sans règle figée s'affiche « Attente de fin d'écriture », avec règle figée « En cours (étape k/n) ».

#### 6.6.3 Mise en file et idempotence

- **Empreinte** d'un fichier : taille, date de modification et **date de création** (en ms ; `-` si le système ne la fournit pas). La date de création compte parce qu'une copie par l'Explorateur conserve la date de modification : sans elle, déposer à nouveau un fichier déjà traité serait pris pour un doublon.
- `enqueue(chemin, empreinte)`, dans une transaction :
  1. un job actif (`queued`/`running`) existe pour ce `path_key` → **absorbé** (l'index unique `jobs_one_active_per_file` le garantit aussi) ;
  2. un job terminé existe pour ce `path_key` avec la même empreinte, et ce job a laissé le fichier à cet endroit → **déjà traité**, absorbé. Le job a laissé le fichier en place si aucune de ses étapes terminées (`steps`) dont l'entrée est ce fichier (même `path_key`) ne l'a emporté : un renommage, un déplacement, ou une conversion PDF dont l'action figée (`rule_snapshot.actions[i]`) a `keep_source = false`. Une étape qui finit sur sa propre entrée (renommage vers le même nom, conversion d'un fichier déjà en PDF) ne l'a pas emporté. Sont donc absorbés : une copie, une conversion qui garde l'original (l'option par défaut ; le job continue sur le PDF, mais l'original reste avec la même empreinte), un job `ignored` ou un échec sans étape terminée. Un fichier que la règle a déplacé ailleurs puis que l'utilisateur remet en place (déplacement sur le même volume, restauration depuis la Corbeille : toutes les dates sont conservées) est en revanche traité à nouveau ;
  3. sinon, nouveau job `queued`, `next_attempt_at` = maintenant.
- L'empreinte du job est relevée à nouveau **juste avant la sélection** : c'est celle du contenu vraiment traité. Un enregistrement fait pendant le traitement, absorbé par le job actif, est repris à la fin : si une règle `changes` couvre le fichier et que son empreinte a changé, il est remis en file. Un script qui modifie le fichier traité ne relance pas sa règle : l'empreinte est relevée après lui. Limite : un enregistrement fait par l'utilisateur **pendant** un script ne s'en distingue pas, il n'est repris qu'au suivant.
- **Job épinglé** : « Exécuter maintenant » met en file des jobs dont `pinned_rule_id` désigne une règle ; l'idempotence ci-dessus s'applique à l'identique, et l'agent n'exécute alors que cette règle (§6.1-7), sans regarder les autres.
- **Rétention** : les jobs terminés depuis plus de **30 jours** sont purgés (au démarrage, puis une fois par jour). Cette durée dépasse la fenêtre de rattrapage (7 jours), ce qui suffit à l'idempotence. `runs.job_id` passe alors à `NULL` (plus de « Réessayer » sur ces exécutions).

#### 6.6.4 Prise en charge, démarrage, arrêt

- **Workers** : une boucle relit la file toutes les **2 s**, et immédiatement après chaque mise en file. Elle réclame les jobs `queued` dont `next_attempt_at` est échu, par `next_attempt_at` puis `id` croissants, tant que moins de **16** jobs sont pris en charge : `state = running`, `owner` = identifiant de l'instance (`{pid}-{démarrage}`), `attempts = attempts + 1`. Toute écriture ultérieure sur le job vérifie `owner`.
- **La tentative est comptée à la prise en charge**, pas à l'échec : un fichier qui fait planter ou tuer l'agent à chaque fois atteint `dead` au lieu de tourner en boucle. Une panique dans le moteur (`spawn_blocking` en erreur) est une erreur passagère.
- Un job pris en charge : si aucune règle n'est figée, attente de stabilité (§6.1-6), contrôle anti-boucle, place d'exécution (sémaphore de 4), nouveau contrôle anti-boucle, sélection (§6.1-7), puis chaîne. Si une règle est figée (reprise), pas d'attente de stabilité : réconciliation de l'étape commencée (§6.6.5), puis suite de la chaîne.
- **Démarrage**, dans cet ordre : instance unique (`Ping`) ; ouverture de la base ; lecture de l'ancien `last_alive_at` ; premier battement s'il n'y en a pas encore (premier démarrage) ; écoute IPC (`Ping`, `Status`, `Reload`) ; jobs `running` → `queued` (sans toucher à `attempts`, `next_attempt_at` = maintenant) ; purge (§6.6.3) ; watcher ; rattrapage (§6.6.7) ; workers ; battement périodique. L'agent répond à `Ping` **avant** de toucher aux jobs : un second agent lancé pendant un long rattrapage (l'interface en démarre un quand `Ping` reste sans réponse) se termine aussitôt au lieu de remettre en file les jobs vivants du premier. Le watcher démarre **avant** le rattrapage pour ne laisser aucun trou ; les doublons sont absorbés par §6.6.3. Le rattrapage s'interrompt à l'arrêt : il ne met plus rien en file. Un `Reload` reçu pendant le démarrage est pris en compte (les rechargements s'exécutent un à la fois, chacun relisant les règles). L'agent répond à `Ping` avant d'avoir chargé ses règles : sur un tout premier démarrage, un fichier déposé dans ces quelques millisecondes n'est pas vu ; aux démarrages suivants, le rattrapage le couvre.
- **Battement** : `agent_state.last_alive_at` (RFC 3339 UTC) est écrit toutes les **30 s** et à l'arrêt propre, mais n'avance qu'une fois le rattrapage terminé (y compris « arrêt trop long » ou « pas de rattrapage »). Un rattrapage interrompu (arrêt brutal ou volontaire) laisse l'ancienne valeur : le démarrage suivant reprend le rattrapage depuis le même point, les fichiers déjà mis en file étant absorbés (§6.6.3).
- **Arrêt propre** (Ctrl-C, « Quitter l'agent », fin de session), dans cet ordre : plus aucune prise en charge (le rattrapage s'interrompt, le watcher s'arrête) ; les jobs encore en attente de stabilité ou d'une place d'exécution reviennent en `queued` avec `attempts - 1` (un arrêt volontaire ne consomme pas de tentative) ; les chaînes en cours sont **attendues**, **150 s** au plus (les 120 s du convertisseur, §7, plus une marge), pendant que l'agent répond encore à `Ping` et `Status` : un second agent lancé pendant cette attente reçoit `Pong` et se termine aussitôt ; puis l'écoute IPC s'arrête ; enfin le dernier battement est écrit, sauf si le rattrapage a été interrompu. Ce battement porte l'heure à laquelle le watcher s'est arrêté : le rattrapage suivant couvre les fichiers arrivés pendant l'attente. Attendre la chaîne évite qu'une pose finale par copie (volume sans liens physiques, §6.2) soit coupée et laisse un fichier tronqué sous son vrai nom. Au-delà de 150 s (journalisé), la chaîne est tuée au milieu de son étape, réconciliée et reprise au démarrage suivant (§6.6.5) ; une fois `run` terminé, le processus ne laisse plus que **1 s** aux tâches restantes (filet de sécurité).
- **L'interface ne parle pas aux workers** : « Réessayer » écrit en base, la boucle le voit au plus tard 2 s après, ou au prochain démarrage si l'agent est arrêté. Aucune commande IPC n'est ajoutée.

#### 6.6.5 Exécution durable d'une chaîne

Le moteur (`core`) exécute la chaîne à partir de `step_index` sur `current_path`, en appelant un **journal** (trait `Journal`, implémenté par l'agent sur le store) :

| Moment | Appel | Ce qui est validé en base |
|---|---|---|
| avant de créer la cible d'une étape (à chaque nom candidat, §6.2) | `intent(StepIntent)` | `step_intent` = `{index, action (complète), input, target, partial, phase: planned}` |
| `ConvertToPdf` : PDF posé, avant de supprimer l'original | `placed(StepIntent)` | `step_intent.phase = placed` |
| étape terminée | `step_done(record, produced, next)` | **une transaction** : `steps` += record, `produced` += fichiers, `current_path = next`, `step_index += 1`, `step_intent = NULL` |

Une étape `branch` n'a pas d'intention : elle est seulement enregistrée par `step_done`. À la reprise, l'étape suivante est celle que désigne l'intention en cours, sinon celle que relie la dernière étape enregistrée ; rejouer un embranchement est sans danger.

Une écriture du journal qui échoue arrête la chaîne (erreur passagère) : Winflow ne touche jamais au disque sans que l'intention correspondante soit validée.

**Réconciliation** (`reconcile`, avant toute étape dont `step_intent` n'est pas `NULL` : après un arrêt brutal, avant un nouvel essai, avant un « Réessayer »). On constate le disque ; `I` = entrée de l'étape, `T` = cible prévue, `P` = fichier de travail ; « identiques » = même taille et même contenu octet par octet.

| Action | Constat | Décision |
|---|---|---|
| `Rename`, `Move` | `I` présent, `T` absent | supprimer `P` s'il existe ; **refaire** l'étape |
| | `I` absent, `T` présent | supprimer `P` ; étape **terminée**, sortie `T` |
| | `I` et `T` présents, identiques | supprimer `I` (le lien ou la copie vers `T` était fait) et `P` ; étape terminée |
| | `I` et `T` présents, différents | `T` appartient à quelqu'un d'autre : supprimer `P` ; refaire (nouveau nom) |
| | `I` et `T` absents | échec `Le fichier n'existe plus` ; `P` est **conservé** (ce peut être la seule copie) |
| `Copy` | `T` présent et identique à `I` | supprimer `P` ; étape terminée, sortie `I` |
| | sinon, `I` présent | supprimer `P` ; refaire |
| `ConvertToPdf` | phase `placed`, `T` présent | supprimer `P` ; supprimer `I` si `keep_source == false` et s'il existe ; étape terminée, sortie `T` |
| | phase `placed`, `T` absent | pas de PDF en place : l'original n'est jamais supprimé sur cette supposition. `I` présent : supprimer `P` ; refaire la conversion. `I` absent : échec `Le fichier n'existe plus` |
| | phase `planned`, `P` et `T` présents et identiques | le PDF était posé : comme `placed` avec `T` présent |
| | phase `planned`, autre cas, `I` présent | supprimer `P` ; refaire la conversion |
| `Compress` | comme `ConvertToPdf` | |
| `ConvertToPdf`, `Compress`, `keep_source == false` | résultat posé, mais `I` a été modifié depuis (`Compress` : le `.zip` ne contient plus les mêmes octets ; PDF : l'empreinte de `I` n'est plus celle relevée avant la conversion) | `I` est conservé ; refaire (nouveau nom) |
| `Extract` | phase `filled` (le dossier de travail était plein), `P` absent, `T` présent | étape **terminée**, sortie `I` |
| | autre cas, `I` présent | supprimer `P` ; refaire |
| tout | `I` absent sans autre cas applicable | échec `Le fichier n'existe plus` |

`Notify` n'a pas d'intention : interrompue, elle est rejouée. Un `ConvertToPdf` sur un `.pdf` (sans effet, §7) non plus.

Le fichier de travail `P` porte un nom déterministe (`.winflow-{job}-{étape}.partial` dans le dossier de `T`), connu avant d'être créé et enregistré dans l'intention. Hors file (tests, simulation), le jeton est unique par processus.

#### 6.6.6 Erreurs et nouveaux essais

`ActionError::Io` conserve le type d'erreur (`io::ErrorKind`) et le code OS, au lieu d'une chaîne seule. `ActionError::is_transient()` décide :

| Passagère (nouvel essai) | Définitive (`failed` immédiat) |
|---|---|
| fichier utilisé ou verrouillé (Windows 32, 33), accès refusé | gabarit invalide |
| lecteur ou partage indisponible (Windows 21, 53, 64) | extension non convertible |
| disque plein | aucun convertisseur |
| délai de conversion dépassé, échec du convertisseur | fichier disparu (`Le fichier n'existe plus`, lecture impossible) |
| stabilité expirée (« Le fichier est resté en cours d'écriture ») | aucun nom libre après 1000 essais |
| panique du moteur, écriture du journal impossible | |

- Après une erreur passagère à la tentative `n` (`n < 5`) : `queued`, `next_attempt_at = maintenant + 30 s × 4^(n−1)` (30 s, 2 min, 8 min, 32 min), `last_error` = message, `owner = NULL`. L'intention en cours est **conservée** pour la réconciliation (ex. `Move` dont le lien vers `T` est fait mais dont la suppression de `I` a échoué parce que `I` est verrouillé).
- À la 5ᵉ tentative en échec : `dead`, `run` « failed » avec l'erreur suivie de « (abandonné après 5 tentatives) ».
- Le délai est en base : il survit aux redémarrages.

#### 6.6.7 Rattrapage au démarrage

- Écart = maintenant − ancien `last_alive_at`. Pas d'ancien `last_alive_at` (premier démarrage, base v1 migrée) : pas de rattrapage. `last_alive_at` dans le futur (horloge revenue en arrière) : ramené à maintenant, pas de rattrapage.
- Candidats : fichiers des dossiers surveillés (récursivement si une règle l'est, comme le watcher, §6.1-1), après filtre (§6.1-2), couverts par une règle active, dont `max(création, modification) > last_alive_at − 60 s`, qui ne sont pas un fichier **produit par le moteur** (`produced` d'un job encore conservé, ou son `current_path` s'il n'est plus le fichier d'origine, ou `target` et `partial` de son `step_intent` : après un arrêt brutal entre le lien vers `T` et `step_done`, `T` porte les dates de `I`). La marge de 60 s couvre l'intervalle du battement ; les doublons qu'elle crée sont absorbés par l'empreinte (§6.6.3).
- **Écart ≤ 7 jours** : chaque candidat est mis en file. Si au moins un l'a été : notification `Winflow — rattrapage` / `{N} fichier(s) arrivé(s) pendant l'arrêt de l'agent en cours de traitement.`
- **Écart > 7 jours** : rien n'est mis en file. S'il y a des candidats : notification `Winflow — rattrapage` / `{N} fichier(s) arrivé(s) pendant un arrêt de plus de 7 jours : non traité(s).` Ils ne seront pas proposés à nouveau (« Exécuter maintenant », §13.8, s'en chargera).
- Le parcours est une fonction réutilisable (`scan_since(dossiers, depuis)`) : « Exécuter maintenant » (§13.8) l'appellera sans borne de date.

#### 6.6.8 Historique et interface

- Un `run` par **issue finale** d'un job, avec `runs.job_id`. `steps` contient toutes les étapes terminées, quel que soit l'essai, plus l'étape en échec. `started_at` = première prise en charge (`first_started_at`).
- **Historique**, en haut : section « En file d'attente » (jobs `queued` et `running`, du plus ancien au plus récent) : nom du fichier, règle (figée, sinon « — »), et un état : « En attente », « Attente de fin d'écriture », « En cours (étape k/n) », ou « Nouvel essai à HH:MM (n/5) » suivi de la dernière erreur. Section masquée quand la file est vide.
- **« Réessayer »** sur une exécution échouée dont le job existe encore, est `failed` ou `dead`, et dont c'est la dernière exécution. Commande Tauri `retry_job(job_id)`, dans une transaction : refusée si un job actif existe déjà pour ce fichier (« Ce fichier est déjà en file d'attente. ») ; sinon `queued`, `attempts = 0`, `next_attempt_at` = maintenant, `last_error = NULL`, `first_started_at = NULL` : le nouvel essai est daté de sa propre première prise en charge. Version de la règle :
  - aucune **action** terminée ni commencée : les embranchements traversés sont oubliés, `rule_snapshot = NULL`, la sélection est refaite avec les règles du moment (stabilité comprise) ;
  - sinon : si la règle existe encore et que les actions déjà faites et les liens suivis y sont **identiques** à ceux de la version figée (les conditions d'un embranchement déjà traversé ne comptent pas : le fichier l'a passé ; mais la sortie prise doit encore exister), la version actuelle devient la version figée (une correction de la règle s'applique aux étapes restantes) ; sinon la version figée est gardée. La chaîne reprend à `step_index`, sur `current_path`, après réconciliation.
- **« Exécuter maintenant »** (`run_now`) : aucun IPC vers l'agent. Comme « Réessayer », la commande écrit les jobs en base ; la boucle les voit au plus tard 2 s après, ou au prochain démarrage si l'agent est arrêté.
- Commandes Tauri : `list_jobs()` → `Vec<JobRow>` (jobs actifs) ; `list_runs` renvoie aussi `jobId` et `canRetry`. Types générés par `ts-rs`.

#### 6.6.9 Paramètres

Réglables dans `QueueOpts` (les tests les raccourcissent) :

| Paramètre | Valeur |
|---|---|
| relecture de la file | 2 s |
| jobs pris en charge simultanément | 16 |
| exécutions simultanées | 4 |
| tentatives max | 5 |
| délai de nouvel essai | 30 s × 4^(n−1) |
| battement `last_alive_at` | 30 s |
| marge de rattrapage | 60 s |
| écart max de rattrapage | 7 jours |
| rétention des jobs terminés | 30 jours |
| attente des chaînes en cours à l'arrêt propre | 150 s |

## 7. Conversion PDF

Trait dans `core` : `PdfConverter::convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError>`.

Implémentations dans `platform`, ordre de détection :
1. **Microsoft Word** (Windows uniquement), si la clé `HKEY_CLASSES_ROOT\Word.Application` existe. Pilotage par PowerShell + COM (`Documents.Open`, `SaveAs2` format `17`, `Quit`) via un script embarqué (`include_str!`).
2. **LibreOffice** : `soffice --headless --convert-to pdf --outdir <out_dir> <input>`, cherché dans `C:\Program Files\LibreOffice\program\soffice.exe` puis dans le `PATH`.

Extensions acceptées : `doc docx odt rtf`. Un fichier déjà en `.pdf` est laissé tel quel : l'action ne fait rien et la chaîne continue avec le même fichier (« Déjà au format PDF »). Une autre extension → `ConvertError::Unsupported(ext)`. La variable d'environnement `WINFLOW_CONVERTER` (`none`, `word`, `libreoffice`) force le choix du convertisseur ; `none` sert à tester la recette « aucun convertisseur » sur une machine équipée de Word. Délai max **120 s**, puis le processus est tué → `ConvertError::Timeout`. Aucun convertisseur → `ConvertError::NoConverter`, et l'UI l'indique dans l'éditeur (« Aucun convertisseur trouvé : installez Word ou LibreOffice »).

## 8. Agent

- **Processus utilisateur, pas service Windows.** Un service tourne en session 0 : pas de toasts, pas d'accès aux lecteurs réseau mappés de l'utilisateur, COM Word inutilisable. C'est une décision ferme.
- Démarrage automatique : valeur `Winflow Agent` dans `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, activable depuis l'UI (activée par défaut au premier lancement).
- Instance unique : au démarrage, l'agent envoie `Ping` ; s'il reçoit `Pong`, il se termine (code 0).
- La variable d'environnement `WINFLOW_SOCKET` surcharge le nom du socket IPC (tests, dev), comme `WINFLOW_DATA_DIR` (§5) et `WINFLOW_CONVERTER` (§7) : un agent de test ne rencontre pas l'agent réel de la machine.
- Pas de fenêtre console : `#![windows_subsystem = "windows"]`.
- Journaux : `tracing` + `tracing-appender`, rotation quotidienne, `%APPDATA%\Winflow\logs\agent.log`.
- Arrêt propre sur Ctrl-C / fin de session (§6.6.4).
- **File de tâches durable** (§6.6) : reprise des jobs interrompus et rattrapage des fichiers arrivés pendant l'arrêt, au démarrage ; battement `last_alive_at` toutes les 30 s.
- **Icône dans la zone de notification** (portée par l'agent, puisqu'il tourne même interface fermée) : info-bulle « Winflow — agent actif », menu « Ouvrir Winflow » (lance `winflow-desktop.exe` situé à côté de l'agent ; double-clic idem) et « Quitter l'agent ». Elle porte aussi la **pause**.
- **Pause** : depuis l'icône ou l'application, pour 15 min, 30 min, 1 h, 4 h ou jusqu'à la reprise. État en base (`agent_state`, clé `pause`) : elle survit à un redémarrage. Aucun job n'est pris en charge ; une chaîne commencée se termine. Ce qui arrive devient un job **retenu** (`held`). À la fin, les règles reprennent et les retenus attendent une décision, sans limite de temps : « Traiter » ou « Ignorer ». « Exécuter maintenant » sur un fichier retenu vaut décision. Un retenu dont le fichier a disparu est oublié. Une heure planifiée qui tombe pendant la pause (même déjà finie quand l'agent la regarde, après une veille) compte comme manquée : jamais d'action système, les fichiers d'une règle avec dossier sont retenus. L'inactivité n'est plus suivie, un compte à rebours en cours est annulé.
- **Planificateur** (tick de 30 s) : déclenche les règles `AtTime` ; un horaire manqué depuis plus de 10 min est ignoré pour une règle système et exécuté une fois pour une règle avec dossier ; une règle à `date` se désactive après son exécution. L'état est gardé dans `agent_state` (clé `schedule:{id}`).
- **Moniteur d'inactivité** (tick de 15 s) : déclenche les règles `Idle` quand la machine est inactive depuis `minutes` et sous les seuils réseau et processeur. Tant qu'une règle `Idle` est active, l'agent empêche la mise en veille automatique.
- **Action système** (`Power`) : compte à rebours annulable (30 à 600 s, 60 par défaut) ; toast `Winflow — {libellé} dans {n} s`, élément de menu de l'icône « Annuler l'action programmée », bannière de l'interface. Jamais de `shutdown /f` ni de tâche planifiée Windows. Un mouvement de souris ou de clavier pendant le compte à rebours d'une règle `Idle` l'annule.
- Journal : chaque fichier vu par l'agent laisse une ligne expliquant ce qui en a été fait (ignoré et pourquoi, ou exécution et son statut).

## 9. IPC

- Transport : `interprocess` (local socket ; named pipe sous Windows, socket Unix ailleurs), nom `winflow-agent`.
- Format : une requête JSON par ligne, une réponse JSON par ligne, connexion fermée ensuite.
- Délai client : **2 s** (**60 s** pour `UndoRun`, qui déplace des fichiers). Agent injoignable → `IpcError::Unavailable`, que l'UI traduit en bannière « Agent arrêté — Démarrer ».

```rust
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Request  { Ping, Status, Reload, UndoRun { run_id: i64 }, CancelPower,
                    Pause { minutes: Option<u32> }, Resume, DecideHeld { process: bool } }
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Response { Pong, Status(AgentStatus), Ok, Error { message: String } }
pub struct AgentStatus { pub version: String, pub pid: u32, pub started_at: String,
                         pub active_rules: usize, pub watched_folders: Vec<PathBuf>,
                         pub pending_power: Option<PendingPower> /* mode, at (RFC 3339), rule_name */,
                         pub pause: Option<PauseInfo> /* until (RFC 3339) */, pub held_files: usize }
// Tout champ ajouté à `AgentStatus` porte `serde(default)` : l'interface doit lire l'état d'un agent plus ancien pour le remplacer.
```

`CancelPower` annule l'action système en attente ; sans action en attente, l'agent répond `Error { message: "Aucune action système en attente." }`, affiché tel quel par l'UI.

## 10. Application desktop

- Tauri 2, React 18 + TypeScript + Vite, Tailwind + shadcn/ui, Vitest + Testing Library.
- Une barre latérale (Règles, Historique ; en bas, l'état de l'agent, interrogé une fois toutes les 5 s pour toute l'application, et « Lancer au démarrage de Windows »), sans routeur. L'**éditeur** prend toute la fenêtre. Quand l'interface voit un agent actif s'arrêter, elle affiche aussi une notification Windows « Winflow — agent arrêté » (une seule par arrêt ; rien si l'agent était déjà arrêté à l'ouverture). Le compte à rebours d'une action système, la pause et la question sur les fichiers retenus sont des bannières au-dessus de tous les écrans.
- **Couleurs** : une pour « Quand », une pour « Si », une pour « Alors », les mêmes partout ; vert et rouge sont réservés à réussi et échec. Jamais la couleur seule : toujours une icône et un texte. Contraste ≥ 4,5:1.
- **Historique** : section « En file d'attente » (jobs en attente, en cours, en nouvel essai) au-dessus des exécutions, et bouton « Réessayer » sur une exécution échouée (§6.6.8). Le détail d'une exécution est le **trajet** du fichier, dessiné depuis ses étapes : le cas suivi à chaque embranchement, son nom là où il change, l'étape en échec à sa place.
- **Règles** : une ligne par règle, avec son mini-flux d'icônes et sa dernière exécution (`last_runs`) ; bouton « Exécuter maintenant » sur une règle activée, et « Dupliquer », qui ouvre l'éditeur sur une copie non enregistrée. Une boîte de dialogue montre d'abord l'aperçu (commande `preview_run_now`, simulation de chaque fichier du dossier, rien n'est modifié), puis `run_now` met en file les fichiers confirmés.
- L'éditeur est un **canevas** de nœuds (`@xyflow/react`) avec un panneau de réglage. Le brouillon (`ruleDraft`, reducer pur, avec annuler et rétablir) est la seule source de vérité ; le canevas ne fait que le dessiner. Un « + » sur chaque lien et chaque sortie libre ajoute une étape déjà reliée : une règle simple ne demande jamais de tirer un lien. Un embranchement montre en quelques mots ce que chaque cas attend (`.zip`, `contient « facture »`). Aucun menu déroulant. Tout se fait aussi au clavier (le panneau liste les sorties d'une étape et permet de les changer). « Tester » allume le chemin d'un fichier réel (§6.5).
- **Agent resté à une autre version** après une mise à jour : l'interface attend qu'aucun travail ne soit en cours, vérifie que le `pid` donné par `Status` est bien un `winflow-agent.exe`, l'arrête et lance le sien. Tant que ce n'est pas fait, l'enregistrement est refusé avec un message.
- Sélection de dossiers via `tauri-plugin-dialog`.
- L'agent est embarqué comme `externalBin` (sidecar) et lancé en processus **détaché** (`DETACHED_PROCESS | CREATE_NO_WINDOW`) pour survivre à la fermeture de l'UI.
- Installateur NSIS. Tauri n'arrête que le programme principal : `installer-hooks.nsh` arrête aussi l'agent **de ce dossier** (repéré par son chemin) avant de le remplacer ou de le désinstaller, sinon l'ancien agent resterait en place sans aucun message. L'agent repart à l'ouverture de Winflow ou de la session.

## 11. Contraintes globales

- Cible : Windows 10 (1809+) et Windows 11, x64.
- Rust stable ≥ 1.85 (`io::ErrorKind::CrossesDevices`), édition 2021. Node 20+, pnpm.
- Tout le code hors `#[cfg(windows)]` compile **et se teste** sous Linux (machine de dev de l'auteur) ; la CI exécute aussi tout sous `windows-latest`.
- Aucun accès réseau dans la v1.
- Interface entièrement en français ; identifiants de code en anglais.
- Ne jamais écraser un fichier ; ne jamais supprimer une source sauf `Move` réussi, ou `ConvertToPdf` et `Compress` réussis avec `keep_source: false`.

## 12. Pièges Windows connus

| Piège | Réponse |
|---|---|
| Word crée `~$rapport.docx` à l'ouverture | Filtre (§6.1-2) |
| Navigateurs : `.crdownload`, `.part`, puis renommage final | Filtre + déclenchement sur renommage-vers |
| Événement reçu avant la fin de l'écriture | Stabilité (§6.1-4) |
| Règle qui renomme dans le dossier qu'elle surveille | `RecentWrites` (§6.1-3) |
| Script qui écrit dans le dossier surveillé (`$env:WINFLOW_FILE.log`) | `ScriptWindows` (§6.1-3) |
| Antivirus qui lit encore les fichiers extraits au moment de renommer leur dossier | Quelques essais rapprochés, puis erreur passagère |
| Déplacement vers un autre lecteur (`ERROR_NOT_SAME_DEVICE`) | Repli copie + suppression |
| Caractères interdits et noms réservés | `sanitize_file_stem` (§6.4) |
| Lecteurs réseau : `ReadDirectoryChangesW` peu fiable | Documenté comme limite v1 |
| Agent tué, plantage, redémarrage de Windows pendant un traitement | File de tâches durable : reprise et rattrapage (§6.6) |
| Fichier verrouillé par un autre programme (Word, antivirus, synchronisation) | Erreur passagère : nouvel essai avec délai croissant (§6.6.6) |
| Binaire non signé qui manipule des fichiers → SmartScreen/Defender | Documenté ; signature de code hors v1 |

## 13. Roadmap après v1

1. ✅ Fait : **Déclencheurs planifiés et d'inactivité, action « Éteindre / redémarrer / veille »** (`AtTime`, `Idle`, `Power` ; §5, §8). Bannière « {libellé} à HH:MM:SS » avec `Annuler`.
2. ✅ Fait : **Action « Exécuter un script »** (PowerShell) avec avertissement explicite (`RunScript`, §6.2).
3. Classement intelligent : OCR + extraction (fournisseur, date, montant) pour nommer les factures.
4. ✅ Fait (v0.4) : **Éditeur en canevas avec embranchements** (§5.1, §10, §14).
5. Connecteurs HTTP / webhooks.
6. Système de plugins (WASM).
7. ✅ Fait : **Annuler une exécution** : l'historique garde déjà, pour chaque étape, l'entrée et la sortie ; l'annulation remet les fichiers déplacés ou renommés à leur place (en refusant si le fichier a changé depuis). Inspiré de Mouzi et FolderFresh.
8. ✅ Fait : **« Exécuter maintenant »** sur les fichiers déjà présents dans un dossier, précédé de la simulation (§6.5) sur l'ensemble de ces fichiers. Aujourd'hui, une règle ne touche que les fichiers qui arrivent après sa création (ou pendant un arrêt de l'agent, §6.6.7). Réutilise le parcours `scan_since` du rattrapage, sans borne de date.
9. **Exclusions par dossier** (fichier de motifs à la `.gitignore`). ✅ Fait (v0.5) : la **pause générale** (§8) ; une pause par dossier reste possible en désactivant sa règle.
10. **Export / import de workflows** avec paramètres de dossiers, résumé lisible et activation manuelle (voir §15.7, phase 1).
11. **Extensions et partage de workflows** : partage libre, puis soumission à un site, relecture et signature par l'administrateur (voir §15).

## 14. Éditeur graphique : ce qui était prévu, ce qui a été fait

> Construit en v0.4 ([design](superpowers/specs/2026-12-22-canvas-branches-design.md)). Les chapitres 5, 6 et 10 décrivent l'état actuel ; celui-ci garde le raisonnement de départ. **Écarts décidés :** le déclencheur reste un champ de la règle au lieu d'être un nœud (il y en a toujours un et un seul) ; un embranchement porte plusieurs cas ordonnés et « Sinon », au lieu d'un nœud « Si » à deux sorties ; **la fusion de branches est permise**, puisqu'un fichier suit un seul chemin ; le formulaire Quand/Si/Alors est remplacé, pas gardé comme « mode simple » ; le rangement automatique va de gauche à droite.

Objectif : offrir plus tard un éditeur en nœuds, façon n8n, avec enchaînement et branchements, **sans réécrire le moteur et sans perdre les règles déjà créées**. Rien de ce chapitre n'est construit en v1, sauf les garanties du §14.3, qui coûtent peu et évitent une migration douloureuse.

### 14.1 Principe

Une règle v1 est un graphe dégénéré : `Déclencheur → Si (conditions) → Action 1 → … → Action n`. La conversion v1 → graphe est déterministe et sans perte. Le formulaire Quand/Si/Alors reste le « mode simple » et s'affiche tant que le graphe est une chaîne ; la vue graphe est une seconde vue sur les mêmes données, pas un second produit.

### 14.2 Modèle cible (`schemaVersion` 2)

- `nodes` : `{ id, kind: trigger | condition | action, config, position? }`. La configuration d'un nœud est exactement celle d'aujourd'hui (`Trigger`, `Condition`/`MatchMode`, `Action`).
- `edges` : `{ from, port, to }`, avec les ports `out` (déclencheur, action) et `then` / `else` (nœud « Si »).
- Contraintes de validation, en messages français : un seul déclencheur ; graphe acyclique ; une seule arête entrante par nœud (pas de fusion de branches) ; toute branche se termine sans erreur de configuration.
- La donnée qui circule reste le chemin du fichier courant (§6.2). `Copy` reste une branche latérale qui ne change pas ce chemin.
- Les ids de nœuds sont attribués **à la migration** (`n1`, `n2`, …) : la v1 n'a pas besoin d'en stocker.

### 14.3 Garanties de compatibilité à respecter dès la v1

1. **`definition` est versionné** : le JSON porte `schemaVersion` (1). Le store refuse une version supérieure à celle qu'il connaît (`UnsupportedSchema`) au lieu de la lire de travers. La migration v1 → v2 est une fonction du store.
2. **Le moteur est découpé en trois briques** : évaluer *une* condition (`evaluate`), exécuter *une* action (`apply`, avec `plan_action` pour la simulation), exécuter *une chaîne* d'actions (`run_chain`). Un moteur de graphe n'est qu'un parcours qui appelle ces briques ; la simulation (§6.5) en profite aussi.
3. **L'UI est découpée en trois couches** : état du brouillon (reducer pur `ruleDraft`), description des types d'éléments (registre `kinds`, avec libellé, valeur par défaut, résumé et formulaire de configuration) et vue (formulaire). Une vue graphe réutilise le reducer, le registre, la validation et les formulaires, qui deviennent le panneau de configuration d'un nœud.
4. **Le registre est exhaustif pour le compilateur** (`Record<Action["type"], …>`) : ajouter une variante côté Rust sans la décrire pour l'UI casse `tsc`.
5. **Les ajouts futurs sont additifs** : positions des nœuds, libellés, notes. Ils entrent dans le JSON avec une valeur par défaut serde, sans migration.

### 14.4 Choix techniques prévus

- Bibliothèque : React Flow (`@xyflow/react`), compatible avec React 18 et Tauri. Nœuds personnalisés dont le contenu vient du registre `kinds`. Aucune dépendance ajoutée en v1.
- Positionnement initial d'une règle migrée : chaîne verticale calculée automatiquement.
- Historique : `StepRecord` gagnera un `nodeId` optionnel en v2 ; en v1, l'identité d'une étape est son index.
- Hors périmètre même après le graphe : boucles, fusion de branches, variables entre nœuds (à décider avec l'action « Exécuter un script » et l'OCR).

## 15. Extensions et partage de workflows (tout à la fin de la feuille de route)

> Chapitre de conception uniquement. Rien n'est construit en v1, qui n'a **aucun accès réseau** (§11). Cette fonctionnalité en suppose un, uniquement à la demande de l'utilisateur et jamais en arrière-plan.

### 15.1 Idée

Une **extension** n'est pas du code : c'est un **workflow empaqueté** (une règle ou, plus tard, un graphe, §14) avec un nom, une description, un auteur, une version et des paramètres. Elle ne peut faire que ce que les actions de Winflow savent faire. C'est ce qui rend la vérification humaine réaliste, et ce qui la distingue du système de plugins WASM du §13.6, qui exécuterait du vrai code.

### 15.2 Deux circuits

| | Partage libre | Extension validée |
|---|---|---|
| Qui publie | n'importe quel utilisateur | n'importe quel utilisateur, après relecture par l'administrateur |
| Contrôle | aucun, l'utilisateur est averti | relecture manuelle puis **signature** |
| Badge dans l'application | « Non vérifié » | « Vérifié » |
| Installation | import d'un fichier ou d'un lien, règle créée **désactivée** | idem, depuis la galerie du site |

### 15.3 Format d'un paquet

Un fichier unique (`.winflow`, JSON ou archive) contenant :
- un manifeste : `id`, `name`, `version`, `author`, `description`, `schemaVersion` (§14.3), la liste des types d'actions utilisés, et les convertisseurs requis ;
- le workflow lui-même, dans le format de `definition` (§5.3) ;
- des **paramètres** : un workflow partagé ne peut pas contenir `C:\Users\Juste\Entrée`. Les dossiers deviennent des paramètres nommés (`dossier_entree`, `dossier_classes`) que l'utilisateur renseigne à l'installation ;
- pour une extension validée : l'empreinte du contenu et la signature de l'administrateur.

### 15.4 Garde-fous à l'import (valables pour les deux circuits)

1. La règle importée est **désactivée** tant que l'utilisateur ne l'a pas activée.
2. Un **résumé lisible** s'affiche d'abord, produit par le registre `kinds` (§14.3) : « Ce workflow déplacera les fichiers `.pdf` de *Entrée* vers *Classés*, puis enverra une notification. »
3. Les dossiers sont à choisir par l'utilisateur ; aucun chemin venu du paquet n'est utilisé tel quel.
4. Les actions à risque sont signalées : suppression de l'original (`ConvertToPdf` sans conservation) et, un jour, scripts.
5. L'utilisateur peut **simuler** (§6.5) le workflow importé sur un de ses fichiers avant de l'activer.
6. Aucune mise à jour automatique : une nouvelle version d'une extension s'installe sur demande.

### 15.5 Vérification et signature

- L'administrateur dispose d'une file de relecture avec une liste de contrôle : actions utilisées, destinations et paramètres, suppressions, cohérence entre description et contenu, absence d'usurpation de nom ou de marque.
- À la validation, le site signe l'empreinte du paquet (Ed25519). L'application embarque la **clé publique** et vérifie hors ligne ; toute modification du paquet invalide la signature.
- La clé privée reste hors ligne, sur la machine de l'administrateur ; une procédure de rotation de clé est à prévoir.
- Une **liste de révocation signée**, récupérable à la demande, permet de retirer une extension déjà publiée.

### 15.6 Le site (projet séparé, hors de ce dépôt)

Galerie des extensions validées, dépôt de paquets, file de modération, gestion des versions, signalements. L'application fonctionne sans compte ; seul le dépôt d'une extension en demande un. Technologie, hébergement et coût non décidés.

### 15.7 Ordre de réalisation (chaque phase est utile seule)

1. **Export / import de fichier** avec paramètres de dossiers, résumé lisible et règle importée désactivée. Aucun réseau.
2. **Partage libre** par lien ou galerie, avec signalement.
3. **Soumission, relecture et signature** de l'administrateur, badge « Vérifié », révocation.

### 15.8 Prérequis et questions ouvertes

- Prérequis déjà prévus : `definition` versionné (§14.3.1), registre `kinds` pour les résumés (§14.3.3), simulation (§6.5). Les paramètres de dossiers sont à concevoir avec le modèle de graphe.
- L'action « Exécuter un script » (§13.2) est livrée avant ce modèle de confiance : une règle qui en contient une sera **exclue du partage** (spec : une règle avec script ne pourra pas être partagée).
- À trancher plus tard : hébergement et coût du site ; responsabilité sur les contenus partagés librement (hébergés ou simplement échangés par fichier) ; licence des workflows partagés ; volume de relecture que l'administrateur peut absorber seul ; protection des données des comptes déposants.
