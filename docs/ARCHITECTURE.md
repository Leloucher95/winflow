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
| Actions | Renommer (gabarit), Déplacer, Copier, Convertir en PDF, Notifier. Exécutées en séquence, chaque action reçoit le chemin produit par la précédente. |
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
│   ├── core/      winflow-core      # modèle, conditions, gabarits, actions, moteur. Pur Rust, aucun cfg(windows).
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

`winflow-core` ne fait **aucun** appel OS spécifique : la conversion PDF et les notifications y sont des **traits** (`PdfConverter`, `Notifier`), implémentés dans `winflow-platform`. Cela permet de tester tout le moteur sur Linux/macOS.

## 5. Modèle de données

### 5.1 Règle

```rust
pub struct Rule {
    pub id: Option<i64>,          // None = pas encore enregistrée
    pub name: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub match_mode: MatchMode,    // All | Any
    pub conditions: Vec<Condition>, // vide = toujours vrai
    pub actions: Vec<Action>,     // au moins une
}

pub enum Trigger   { FileAppeared { folder: PathBuf, recursive: bool } }
pub enum MatchMode { All, Any }
pub enum Condition {
    Extension    { any_of: Vec<String> },          // minuscules, sans point : ["docx","doc"]
    NameContains { text: String, case_sensitive: bool },
    NameGlob     { pattern: String },              // sur le nom de fichier complet, insensible à la casse
    SizeAtLeast  { bytes: u64 },
    SizeAtMost   { bytes: u64 },
}
pub enum Action {
    Rename       { template: String },             // gabarit du NOM SANS EXTENSION
    Move         { destination: PathBuf },
    Copy         { destination: PathBuf },
    ConvertToPdf { keep_source: bool },
    Notify       { title: String, body: String },  // gabarits autorisés
}
```

Sérialisation JSON : `serde` avec `#[serde(tag = "type", rename_all = "camelCase")]` sur les enums et `rename_all = "camelCase"` sur les structs ; sur les enums, `rename_all_fields = "camelCase"` est aussi nécessaire (`rename_all` ne renomme que les variantes, pas leurs champs). Les types TypeScript sont **générés** par `ts-rs` dans `apps/desktop/src/bindings/`. Ils ne sont jamais écrits à la main.

### 5.2 Validation (`Rule::validate`)

Messages en français, renvoyés tels quels à l'UI :

| Règle | Message |
|---|---|
| `name.trim()` non vide | `Le nom de la règle est obligatoire.` |
| dossier surveillé absolu | `Le dossier surveillé doit être un chemin absolu.` |
| au moins une action | `Ajoutez au moins une action.` |
| destination Move/Copy absolue | `La destination doit être un chemin absolu.` |
| gabarit Rename non vide et rendu valide | `Gabarit invalide : {détail}` |
| au plus un `ConvertToPdf` | `Une seule conversion PDF par règle.` |
| motif `NameGlob` valide | `Motif invalide : {pattern}` |
| extensions sans point, normalisées | (normalisation silencieuse, pas d'erreur) |

### 5.3 Schéma SQLite

```sql
CREATE TABLE rules (
  id          INTEGER PRIMARY KEY,
  name        TEXT    NOT NULL,
  enabled     INTEGER NOT NULL,
  definition  TEXT    NOT NULL,   -- JSON {trigger, matchMode, conditions, actions}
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
```

PRAGMA à l'ouverture : `journal_mode=WAL`, `busy_timeout=5000`, `foreign_keys=ON`. Migrations versionnées par `PRAGMA user_version`. L'historique est élagué aux **1000** dernières exécutions.

Emplacement : `%APPDATA%\Winflow\` (`dirs::data_dir()/Winflow`), surchargeable par la variable d'environnement `WINFLOW_DATA_DIR` (tests, dev).

## 6. Sémantique d'exécution

### 6.1 Pipeline d'un événement

1. **Watcher** (`notify` + `notify-debouncer-full`, fenêtre 500 ms) : émet un chemin pour toute création ou renommage-vers d'un **fichier** dans un dossier surveillé.
2. **Filtre** : ignore les fichiers temporaires et système (`~$*`, `.~lock.*#`, `*.tmp`, `*.crdownload`, `*.part`, `*.partial`, `desktop.ini`, `Thumbs.db`).
3. **Anti-boucle** : ignore tout chemin que le moteur lui-même a produit dans les **10 dernières secondes** (`RecentWrites`).
4. **Stabilité** : attend que la taille soit inchangée sur **2 relevés consécutifs espacés de 500 ms** et (Windows) que le fichier soit ouvrable en accès exclusif. Délai max **60 s**. Si le fichier disparaît pendant l'attente : abandon silencieux. Si le délai expire : échec enregistré (§6.1-7), attribué à la première règle active (id croissant) dont le déclencheur couvre le chemin, car un `run` exige un nom de règle ; si aucune règle ne couvre le chemin, abandon silencieux.
5. **Sélection** : parcourt les règles actives **par id croissant**. La **première** règle dont le déclencheur couvre le chemin et dont les conditions sont vraies est exécutée. Les suivantes sont ignorées (« la première règle gagne »).
6. **Exécution** : actions en séquence, dans `spawn_blocking`. Arrêt à la première erreur (statut `failed`). Les fichiers produits sont ajoutés à `RecentWrites`.
7. **Historique** : un `run` est enregistré pour chaque règle exécutée (`success` ou `failed`). Rien n'est enregistré quand aucune règle ne correspond.
8. **Échec** : notification Windows `Winflow — échec` / `{rule_name} : {erreur}`.

Concurrence : au plus **4** exécutions simultanées (sémaphore Tokio).

### 6.2 Actions

| Action | Effet | Chemin transmis à l'action suivante |
|---|---|---|
| `Rename` | Renomme dans le même dossier. Nouveau nom = `sanitize(render(template)) + "." + ext_d'origine`. | Le nouveau chemin |
| `Move` | Crée la destination si besoin. `fs::rename` ; si le volume diffère, copie puis supprime la source **après** copie réussie. | Le nouveau chemin |
| `Copy` | Copie dans la destination (créée si besoin). | **Le chemin d'origine** (la copie est une branche latérale) |
| `ConvertToPdf` | Convertit vers un dossier temporaire puis place `{stem}.pdf` à côté de la source. Supprime la source si `keep_source == false`. | Le PDF |
| `Notify` | Toast Windows avec `title`/`body` rendus comme gabarits. | Inchangé |

**Invariant absolu : Winflow n'écrase jamais un fichier existant.** Toute collision est résolue par `unique_destination` : `nom.ext`, puis `nom (1).ext`, `nom (2).ext`…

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

Avant d'activer une règle, l'utilisateur peut la **simuler** sur un fichier de son choix (« Tester sur un fichier… »). La simulation évalue les conditions, puis calcule pour chaque action le chemin qu'elle produirait, avec les mêmes fonctions que l'exécution réelle (`plan_action`, partagée avec `apply`), y compris la résolution des collisions (§6.2). Elle n'écrit **rien** sur le disque : ni création de dossier, ni copie, ni conversion, ni notification.

Limites assumées : le déclencheur est ignoré (le fichier d'essai peut être n'importe où) ; les collisions entre deux étapes d'une même chaîne sont approximatives, puisque le disque n'est pas modifié entre les étapes ; la présence d'un convertisseur PDF n'est pas vérifiée (l'éditeur l'indique déjà, §7).

## 7. Conversion PDF

Trait dans `core` : `PdfConverter::convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError>`.

Implémentations dans `platform`, ordre de détection :
1. **Microsoft Word** (Windows uniquement), si la clé `HKEY_CLASSES_ROOT\Word.Application` existe. Pilotage par PowerShell + COM (`Documents.Open`, `SaveAs2` format `17`, `Quit`) via un script embarqué (`include_str!`).
2. **LibreOffice** : `soffice --headless --convert-to pdf --outdir <out_dir> <input>`, cherché dans `C:\Program Files\LibreOffice\program\soffice.exe` puis dans le `PATH`.

Extensions acceptées : `doc docx odt rtf`. Une autre extension → `ConvertError::Unsupported(ext)`. Délai max **120 s**, puis le processus est tué → `ConvertError::Timeout`. Aucun convertisseur → `ConvertError::NoConverter`, et l'UI l'indique dans l'éditeur (« Aucun convertisseur trouvé : installez Word ou LibreOffice »).

## 8. Agent

- **Processus utilisateur, pas service Windows.** Un service tourne en session 0 : pas de toasts, pas d'accès aux lecteurs réseau mappés de l'utilisateur, COM Word inutilisable. C'est une décision ferme.
- Démarrage automatique : valeur `Winflow Agent` dans `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, activable depuis l'UI (activée par défaut au premier lancement).
- Instance unique : au démarrage, l'agent envoie `Ping` ; s'il reçoit `Pong`, il se termine (code 0).
- Pas de fenêtre console : `#![windows_subsystem = "windows"]`.
- Journaux : `tracing` + `tracing-appender`, rotation quotidienne, `%APPDATA%\Winflow\logs\agent.log`.
- Arrêt propre sur Ctrl-C / fin de session.

## 9. IPC

- Transport : `interprocess` (local socket ; named pipe sous Windows, socket Unix ailleurs), nom `winflow-agent`.
- Format : une requête JSON par ligne, une réponse JSON par ligne, connexion fermée ensuite.
- Délai client : **2 s**. Agent injoignable → `IpcError::Unavailable`, que l'UI traduit en bannière « Agent arrêté — Démarrer ».

```rust
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Request  { Ping, Status, Reload }
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Response { Pong, Status(AgentStatus), Ok, Error { message: String } }
pub struct AgentStatus { pub version: String, pub pid: u32, pub started_at: String,
                         pub active_rules: usize, pub watched_folders: Vec<PathBuf> }
```

## 10. Application desktop

- Tauri 2, React 18 + TypeScript + Vite, Tailwind + shadcn/ui, Vitest + Testing Library.
- Deux onglets sans routeur : **Règles** (la liste, d'où s'ouvre l'**Éditeur**) et **Historique**, plus une bannière d'état de l'agent (interrogée toutes les 5 s).
- L'éditeur est un **formulaire en trois sections** (Quand / Si / Alors), pas un graphe : la cible est non technique.
- Sélection de dossiers via `tauri-plugin-dialog`.
- L'agent est embarqué comme `externalBin` (sidecar) et lancé en processus **détaché** (`DETACHED_PROCESS | CREATE_NO_WINDOW`) pour survivre à la fermeture de l'UI.
- Installateur NSIS.

## 11. Contraintes globales

- Cible : Windows 10 (1809+) et Windows 11, x64.
- Rust stable ≥ 1.85 (`io::ErrorKind::CrossesDevices`), édition 2021. Node 20+, pnpm.
- Tout le code hors `#[cfg(windows)]` compile **et se teste** sous Linux (machine de dev de l'auteur) ; la CI exécute aussi tout sous `windows-latest`.
- Aucun accès réseau dans la v1.
- Interface entièrement en français ; identifiants de code en anglais.
- Ne jamais écraser un fichier ; ne jamais supprimer une source sauf `Move` réussi ou `ConvertToPdf { keep_source: false }` réussi.

## 12. Pièges Windows connus

| Piège | Réponse |
|---|---|
| Word crée `~$rapport.docx` à l'ouverture | Filtre (§6.1-2) |
| Navigateurs : `.crdownload`, `.part`, puis renommage final | Filtre + déclenchement sur renommage-vers |
| Événement reçu avant la fin de l'écriture | Stabilité (§6.1-4) |
| Règle qui renomme dans le dossier qu'elle surveille | `RecentWrites` (§6.1-3) |
| Déplacement vers un autre lecteur (`ERROR_NOT_SAME_DEVICE`) | Repli copie + suppression |
| Caractères interdits et noms réservés | `sanitize_file_stem` (§6.4) |
| Lecteurs réseau : `ReadDirectoryChangesW` peu fiable | Documenté comme limite v1 |
| Binaire non signé qui manipule des fichiers → SmartScreen/Defender | Documenté ; signature de code hors v1 |

## 13. Roadmap après v1

1. Déclencheur planifié (cron) (voir aussi le point 8).
2. Action « Exécuter un script » (PowerShell) avec avertissement explicite.
3. Classement intelligent : OCR + extraction (fournisseur, date, montant) pour nommer les factures.
4. Éditeur graphique React Flow avec branchements.
5. Connecteurs HTTP / webhooks.
6. Système de plugins (WASM).
7. **Annuler une exécution** : l'historique garde déjà, pour chaque étape, l'entrée et la sortie ; l'annulation remet les fichiers déplacés ou renommés à leur place (en refusant si le fichier a changé depuis). Inspiré de Mouzi et FolderFresh.
8. **« Exécuter maintenant »** sur les fichiers déjà présents dans un dossier, précédé de la simulation (§6.5) sur l'ensemble de ces fichiers. Aujourd'hui, une règle ne touche que les fichiers qui arrivent après sa création.
9. **Exclusions par dossier** (fichier de motifs à la `.gitignore`) et **pause par dossier**, en complément de l'activation par règle.
