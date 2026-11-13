# File de tâches durable — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Aucun fichier accepté par l'agent n'est perdu (kill, plantage, redémarrage de Windows). Une chaîne interrompue reprend sans refaire ses étapes. Les fichiers arrivés pendant un arrêt de 7 jours au plus sont traités au démarrage. Les erreurs passagères sont réessayées, et l'Historique montre la file avec un bouton « Réessayer ».

**Architecture:** Chaque événement accepté devient un job dans une table `jobs`, ajoutée au SQLite existant par la migration 2. Des workers réclament les jobs. Chaque étape est encadrée par un journal : une intention avant d'écrire, un commit après. Une réconciliation constate l'état du disque pour décider si une étape interrompue est faite ou à refaire. `core` porte le journal (trait), la pose via `.partial` et la réconciliation, sans appel OS. `store` porte la table. `agent` porte les workers, la reprise, le battement et le rattrapage. L'UI lit la file et écrit « Réessayer » directement en base.

**Tech Stack:** Rust ≥ 1.85, Tokio, rusqlite (bundled), serde_json, chrono, ts-rs ; Tauri 2, React 18, TypeScript, Vitest.

**Spec:** `docs/ARCHITECTURE.md`. Lire §5.3, §6.1, §6.2 et §6.6 en entier avant la tâche 1 : les `§` ci-dessous y renvoient, et les tableaux du §6.6.5 et du §6.6.6 font foi pour les cas à tester.

## Global Constraints

- Branche `feat/durable-queue`, worktree `.claude/worktrees/durable-queue`. Ne jamais changer de branche dans le dépôt principal.
- Rust : `RUSTUP_HOME=L:\dev\tools\rustup`, `CARGO_HOME=L:\dev\tools\cargo`, `PATH += L:\dev\tools\cargo\bin`.
- Vérifications de la CI, toutes vertes à la fin de chaque tâche qui touche du Rust : `cargo fmt --all --check` ; `cargo clippy --workspace --exclude winflow-desktop --all-targets -- -D warnings` ; `cargo test --workspace --exclude winflow-desktop`. Les tests de `cargo test` régénèrent `apps/desktop/src/bindings` ; les bindings modifiés sont commités.
- Pour l'UI (`apps/desktop`) : `pnpm vitest run` et `pnpm tsc --noEmit`.
- `core` reste sans `cfg(windows)` et sans appel OS spécifique (§4). Tout se teste aussi sous Linux.
- Textes visibles en français, copiés mot pour mot de la spec. Identifiants en anglais.
- Invariants (§6.2, §11, §6.6.1) : ne jamais écraser un fichier ; ne jamais supprimer une source sauf après un `Move` ou un `ConvertToPdf { keep_source: false }` réussi ; dans le doute, refaire et accepter un doublon.
- Les heures en base sont en RFC 3339 UTC à largeur fixe (millisecondes, `Z`), comme `runs` : leur ordre texte est leur ordre chronologique.
- Le store prend l'heure en paramètre (`now: DateTime<Utc>`) au lieu de lire l'horloge, pour que les tests la maîtrisent.
- Valeurs par défaut (§6.6.9) : relecture 2 s ; 16 jobs pris en charge ; 4 exécutions ; 5 tentatives ; délai 30 s × 4^(n−1) ; battement 30 s ; marge 60 s ; écart max 7 jours ; rétention 30 jours.
- `feat/v1` avance en parallèle (`dispatcher.rs`, `actions.rs`) : rebaser sur `feat/v1` avant la PR (tâche 11).

## Review Focus

1. **Le même fichier redéposé plus tard** : une copie par l'Explorateur garde la date de modification, mais la date de création change. Il doit être traité à nouveau, pas absorbé comme doublon. → Tâche 5 `same_path_new_creation_time_is_a_new_job`.
2. **Règle supprimée ou modifiée pendant que le job attend** : supprimée avant le début → `ignored` ; modifiée en pleine chaîne → la chaîne finit avec la version figée. → Tâche 7 `rule_deleted_while_queued_is_ignored`, `rule_edited_mid_chain_finishes_with_frozen_rule`.
3. **Dossier de téléchargements avec des milliers de fichiers anciens** : le rattrapage ne touche qu'aux fichiers arrivés après `last_alive_at − 60 s`. → Tâche 8 `catchup_ignores_files_older_than_checkpoint`.
4. **« Réessayer » alors que le même fichier est déjà en file** (redéposé entre-temps) : refus avec « Ce fichier est déjà en file d'attente. », rien n'est modifié. → Tâche 6 `retry_refused_when_file_already_queued`.
5. **Quitter l'agent pendant qu'un gros fichier est encore en cours de copie** : le job revient en file sans consommer de tentative, et il est traité au démarrage suivant. → Tâche 8 `graceful_shutdown_releases_waiting_jobs_without_consuming_attempt`.

---

### Task 1: Erreurs classées et empreinte de fichier (`core`)

**Files:**
- Modify: `crates/core/src/actions.rs` (`ActionError`, `From<io::Error>`)
- Modify: `crates/core/src/paths.rs`
- Test: `crates/core/tests/actions.rs`, `crates/core/tests/paths.rs`

**Interfaces:**
- Produces:
  - `pub struct IoFailure { pub kind: io::ErrorKind, pub os_code: Option<i32>, pub message: String }` (`Debug, Clone, PartialEq, Eq`).
  - `ActionError::Io(IoFailure)` remplace `Io(String)`. L'affichage ne change pas : `Erreur de fichier : {message}`.
  - Nouvelle variante `ActionError::Journal(String)`, affichée `Écriture du journal impossible : {0}`.
  - `impl ActionError { pub fn is_transient(&self) -> bool }`.
  - `pub fn path_key(path: &Path) -> String` : minuscules sous Windows, chemin tel quel ailleurs. Même normalisation que `filter::key` et `engine::normalize`, qui deviennent des appels à cette fonction.
  - `pub fn fingerprint(meta: &std::fs::Metadata) -> String` : `"{len}:{mtime_ms}:{created_ms}"`, avec `-` à la place de `created_ms` quand `meta.created()` échoue.

- [ ] **Step 1: Écrire les tests en échec**

  `actions.rs` : `transient_errors_follow_spec_table` construit chaque cas du tableau §6.6.6 et vérifie `is_transient()` :
  - **vrai** pour `Io` avec `os_code` 32, 33, 21, 53, 64, 112 ou 39 ; pour `Io` de kind `PermissionDenied`, `StorageFull`, `ResourceBusy`, `TimedOut` ou `Interrupted` ; pour `Convert(Timeout)`, `Convert(Failed(_))` et `Journal(_)` ;
  - **faux** pour `Template(_)`, `Convert(Unsupported(_))`, `Convert(NoConverter)` et `SourceMissing(_)`, et pour `Io` de kind `AlreadyExists` (aucun nom libre) ou `NotFound`.

  `io_failure_keeps_kind_and_os_code` : `ActionError::from(io::Error::from_raw_os_error(32))` donne un `os_code == Some(32)`, et `to_string()` commence par `Erreur de fichier : `.

  `paths.rs` : `fingerprint_changes_with_size_and_mtime` (écrire, prendre l'empreinte, ajouter un octet, comparer) et `path_key_is_case_insensitive_on_windows` (`#[cfg(windows)]` : `C:\A\B.TXT` et `c:\a\b.txt` donnent la même clé).
- [ ] **Step 2: Lancer** `cargo test -p winflow-core` → échec de compilation (`IoFailure`, `is_transient`, `fingerprint` absents).
- [ ] **Step 3: Implémenter.** Les codes OS passagers vont dans une constante `TRANSIENT_OS_CODES: [i32; 7] = [32, 33, 21, 53, 64, 112, 39]`. Adapter les autres usages de `ActionError::Io` dans `core`.
- [ ] **Step 4: Lancer** `cargo test --workspace --exclude winflow-desktop` → vert, tests existants compris.
- [ ] **Step 5: Commit** `feat(core): classify transient action errors, file fingerprint`

### Task 2: Journal d'étapes et pose via `.partial` (`core`)

**Files:**
- Create: `crates/core/src/journal.rs`
- Modify: `crates/core/src/actions.rs`, `crates/core/src/lib.rs`, `crates/core/src/testing.rs`
- Test: `crates/core/tests/actions.rs`

**Interfaces:**
- Consumes: `ActionError::Journal` (tâche 1).
- Produces (`journal.rs`, réexporté depuis `lib.rs`) :
  - `#[serde(rename_all = "camelCase")] pub enum IntentPhase { Planned, Placed }`.
  - `pub struct StepIntent { pub index: usize, pub action: Action, pub input: PathBuf, pub target: PathBuf, pub partial: Option<PathBuf>, pub phase: IntentPhase }`. Serde camelCase, `Debug, Clone, PartialEq`. Pas d'export ts.
  - `pub trait Journal { fn intent(&self, i: &StepIntent) -> Result<(), String>; fn placed(&self, i: &StepIntent) -> Result<(), String>; fn step_done(&self, index: usize, record: &StepRecord, produced: &[PathBuf], next: &Path) -> Result<(), String>; }`.
  - `pub struct NoJournal;`, dont toutes les méthodes renvoient `Ok`.
  - `pub fn partial_path(dir: &Path, token: &str, index: usize) -> PathBuf` → `dir/.winflow-{token}-{index}.partial`.
  - `pub fn unique_token() -> String` → `p{pid}-{compteur atomique}`, pour les appels hors file.
- Produces (`actions.rs`) :
  - `pub struct StepEnv<'a> { pub index: usize, pub token: &'a str, pub journal: &'a dyn Journal, pub on_target: &'a dyn Fn(&Path) }`.
  - `pub fn apply_step(action: &Action, current: &Path, ctx: &ActionContext, env: &StepEnv) -> Result<StepOutcome, ActionError>`.
  - `apply_with(action, current, ctx, on_target)` garde sa signature et appelle `apply_step` avec `NoJournal`, l'index 0 et `unique_token()`.
- Produces (`testing.rs`) : `pub struct RecordingJournal`, qui garde dans l'ordre chaque appel (`JournalCall::{Intent(StepIntent), Placed(StepIntent), StepDone { index, next }}`) et expose `calls()`.

Comportement de `apply_step`. Une erreur de `journal.*` devient `ActionError::Journal`, et rien d'autre n'est fait sur le disque.
- Avant de créer un nom candidat : `on_target(dst)`, puis `journal.intent` avec `phase: Planned`, `target: dst`, et `partial` = le chemin de travail de l'étape s'il y en a un. Cela vaut pour chaque candidat de `place`, et aussi **avant** de créer le `.partial`.
- `Rename` et `Move` sur le même volume : lien physique `input → dst`, puis suppression de `input`. Pas de `.partial`.
- Copie d'octets : `Copy`, `Move` quand le lien physique échoue autrement que par `AlreadyExists`, et la pose du PDF. On copie la source dans `partial_path(dossier de dst, token, index)` (création exclusive ; un `.partial` resté là est supprimé d'abord), puis on pose `partial → dst` par lien physique (repli : copie en création exclusive), puis on supprime le `.partial`. Toute erreur supprime le `.partial`.
- `ConvertToPdf` : conversion dans un dossier temporaire, copie vers le `.partial` du dossier de la source, pose, `journal.placed` (`phase: Placed`), suppression du `.partial`, puis de la source si `keep_source == false`. Un `.pdf` déjà en PDF ne fait toujours rien (§7) et n'écrit aucune intention.
- `Notify` n'écrit aucune intention.

- [ ] **Step 1: Écrire les tests en échec** (dans `tests/actions.rs`, avec `RecordingJournal`) :
  - `copy_goes_through_partial_and_leaves_none` : après `Copy`, aucun fichier `*.partial` dans la destination ; le contenu de la copie est identique ; il y a un seul `Intent` et sa cible est la copie.
  - `intent_is_journaled_before_target_exists` : le `Journal` de test vérifie dans `intent()` que `i.target` n'existe pas encore (`assert!(!i.target.exists())`), pour `Rename`, `Move`, `Copy` et `ConvertToPdf` (`FakeConverter`).
  - `convert_journals_placed_before_deleting_source` : avec `keep_source: false`, l'appel `Placed` arrive pendant que la source existe encore (vérifié dans `placed()`), puis la source disparaît.
  - `journal_failure_stops_before_touching_disk` : un journal dont `intent` renvoie `Err("disque")` → `Err(ActionError::Journal(_))`, et la source est intacte à sa place, sans cible ni `.partial`.
  - `failed_copy_removes_partial` : destination dont le nom candidat est un **dossier** existant, pour forcer l'erreur de pose → aucun `*.partial` ne reste.
- [ ] **Step 2: Lancer** `cargo test -p winflow-core --test actions` → échec.
- [ ] **Step 3: Implémenter** `journal.rs`, `StepEnv`, `apply_step` et `RecordingJournal`.
- [ ] **Step 4: Lancer** `cargo test --workspace --exclude winflow-desktop` → vert (les tests v1 de `actions` et `engine` passent sans modification).
- [ ] **Step 5: Commit** `feat(core): step journal hooks and .partial placement`

### Task 3: Réconciliation d'une étape interrompue (`core`)

**Files:**
- Create: `crates/core/src/reconcile.rs`
- Test: `crates/core/tests/reconcile.rs`

**Interfaces:**
- Consumes: `StepIntent`, `IntentPhase`, `StepOutcome` (tâche 2).
- Produces:
  - `pub enum Reconciled { Redo, Done(StepOutcome), SourceMissing(PathBuf) }`.
  - `pub fn reconcile(intent: &StepIntent) -> Result<Reconciled, ActionError>` : applique le tableau du §6.6.5, y compris les nettoyages (supprimer `P`, supprimer `I` quand `I` et `T` sont identiques pour `Rename`/`Move`, finir un `ConvertToPdf` posé). Pour `Done`, `output` vaut `T`, sauf pour `Copy` où il vaut `I`, et `produced` vaut `[T]`.
  - `pub fn identical(a: &Path, b: &Path) -> io::Result<bool>` : même taille, puis comparaison par blocs de 64 Kio.

- [ ] **Step 1: Écrire les tests en échec.** Un test par ligne du tableau §6.6.5. Chacun prépare l'état sur le disque (`I`, `T`, `P` présents ou non, identiques ou non) et vérifie la décision et l'état final :
  - `move_not_started_redo` : I seul → `Redo`, I intact.
  - `move_done_but_not_journaled` : T seul (+ P) → `Done(T)`, P supprimé.
  - `move_interrupted_after_link_removes_source` : I et T identiques → `Done(T)`, I supprimé. C'est le cas d'un `Move` dont le lien est fait mais dont la suppression a été interrompue ou refusée.
  - `move_target_taken_by_someone_else_redo` : I et T différents → `Redo`, I **et** T intacts.
  - `move_both_missing_keeps_partial` : seulement P → `SourceMissing(I)`, P **conservé**.
  - `copy_done_keeps_source` : I et T identiques → `Done`, `output == I`, I intact.
  - `copy_truncated_partial_redo` : I et un P tronqué → `Redo`, P supprimé, I intact.
  - `convert_placed_finishes_and_deletes_source` : `phase: Placed`, `keep_source: false`, I, T et P présents → `Done(T)`, I et P supprimés.
  - `convert_placed_keep_source` : `keep_source: true` → I intact.
  - `convert_planned_partial_identical_to_target_counts_as_placed` : P et T identiques → `Done(T)`, I supprimé si `keep_source: false`.
  - `convert_planned_otherwise_redo` : I seul, ou I et un T étranger → `Redo`, I intact, T étranger intact.
  - `missing_input_otherwise_is_source_missing`.
- [ ] **Step 2: Lancer** `cargo test -p winflow-core --test reconcile` → échec.
- [ ] **Step 3: Implémenter** `reconcile` et `identical`, et exporter le module.
- [ ] **Step 4: Lancer** `cargo test -p winflow-core` → vert.
- [ ] **Step 5: Commit** `feat(core): reconcile an interrupted step from disk state`

### Task 4: Chaîne durable et harnais « point de crash » (`core`)

**Files:**
- Modify: `crates/core/src/engine.rs`, `crates/core/src/testing.rs`
- Test: `crates/core/tests/crash_points.rs`

**Interfaces:**
- Consumes: `apply_step`, `StepEnv` (tâche 2) ; `reconcile`, `Reconciled` (tâche 3).
- Produces:
  - `pub struct ChainState { pub next_index: usize, pub current: PathBuf, pub intent: Option<StepIntent> }`.
  - `pub fn run_chain_durable(actions: &[Action], state: ChainState, ctx: &ActionContext, journal: &dyn Journal, token: &str, on_target: &dyn Fn(&Path)) -> ChainOutcome`.
  - `ChainOutcome` gagne `pub transient: bool`, qui vaut `error.is_transient()` de l'erreur d'arrêt. `steps` ne contient que les étapes exécutées ou constatées pendant **cet** appel.
  - `run_chain_with` devient `run_chain_durable(actions, ChainState { next_index: 0, current: start, intent: None }, ctx, &NoJournal, &unique_token(), on_target)`.
  - `testing.rs` : `pub struct CrashingJournal`, qui enregistre comme `RecordingJournal` mais renvoie `Err("crash")` au `crash_at`-ième appel (compté à partir de 1, **après** l'avoir enregistré, comme un commit suivi d'un kill). Il expose `resume_state(&self, start: &Path) -> ChainState`, qui reconstruit l'état en base au moment du crash : `next_index` et `current` d'après le dernier `StepDone`, et `intent` = la dernière intention non suivie d'un `StepDone`.

Algorithme. Si `state.intent` est présente, on commence par `reconcile`. `Done` : on écrit le `StepRecord` correspondant, on appelle `journal.step_done`, et on continue à `index + 1`. `Redo` : on exécute l'étape normalement. `SourceMissing` : on s'arrête sur l'erreur `ActionError::SourceMissing`. Ensuite, chaque étape suit `apply_step`, puis `journal.step_done(index, record, produced, next)`. Un `step_done` en erreur arrête la chaîne avec `ActionError::Journal`.

- [ ] **Step 1: Écrire les tests en échec** (`tests/crash_points.rs`) :
  - `every_crash_point_resumes_to_the_same_result`. Chaîne `[Rename "{name}_x", Copy out2, Move out, ConvertToPdf { keep_source: false }, Notify]` sur `a.docx` (`FakeConverter`). D'abord une exécution de référence sans crash : on note le nom final et les fichiers de `out` et `out2`. Puis, pour chaque `crash_at` de 1 au nombre d'appels de la référence : dossier neuf, exécution avec `CrashingJournal { crash_at }`, puis reprise avec `run_chain_durable(…, journal.resume_state(start), …)` et un `RecordingJournal`. On vérifie que l'exécution reprise se termine sans erreur ; qu'il existe exactement un `a_x.pdf` dans `out` ; qu'aucun `.docx` ne reste dans `in` ni dans `out` ; que `out2` contient exactement 1 copie (aux frontières du journal, la réconciliation reconnaît toujours une copie déjà posée ; le doublon du §6.6.1 ne concerne que les cas ambigus testés à la tâche 3) ; et qu'aucun `*.partial` ne reste nulle part.
  - `resume_skips_completed_steps` : `ChainState { next_index: 2, … }` → les étapes 0 et 1 ne sont pas rejouées (le `FakeConverter.calls()` et les notifications le montrent).
  - `transient_flag_reflects_error` : `ConvertToPdf` avec un convertisseur qui renvoie `Timeout` → `transient == true` ; avec `Unsupported` (extension `.txt`) → `false`.
- [ ] **Step 2: Lancer** `cargo test -p winflow-core --test crash_points` → échec.
- [ ] **Step 3: Implémenter** `run_chain_durable`, `ChainState`, `CrashingJournal` et `ChainOutcome.transient`.
- [ ] **Step 4: Lancer** `cargo test -p winflow-core` → vert.
- [ ] **Step 5: Commit** `feat(core): resumable chain runner with crash-point tests`

### Task 5: Migration 2 et cycle de vie des jobs (`store`)

**Files:**
- Modify: `crates/store/src/migrations.rs`, `crates/store/src/lib.rs`
- Create: `crates/store/src/jobs.rs`
- Test: `crates/store/tests/jobs.rs`

**Interfaces:**
- Consumes: `path_key`, `StepIntent`, `Rule`, `StepRecord` (`core`).
- Produces:
  - Migration 2 = le SQL du §5.3, mot pour mot. À l'ouverture : `PRAGMA synchronous=FULL`.
  - `pub enum JobState { Queued, Running, Done, Ignored, Failed, Dead }`, avec `as_str()` (`"queued"`…) et `FromStr`.
  - `pub struct Job { pub id: i64, pub source_path: PathBuf, pub path_key: String, pub fingerprint: String, pub state: JobState, pub attempts: u32, pub next_attempt_at: DateTime<Utc>, pub owner: Option<String>, pub rule_id: Option<i64>, pub rule_snapshot: Option<Rule>, pub current_path: PathBuf, pub step_index: usize, pub step_intent: Option<StepIntent>, pub steps: Vec<StepRecord>, pub produced: Vec<PathBuf>, pub last_error: Option<String>, pub first_started_at: Option<DateTime<Utc>> }`.
  - `pub enum Enqueued { New(i64), AlreadyActive, AlreadyProcessed }`.
  - `pub const MAX_ATTEMPTS: u32 = 5`.
  - `impl Store` :
    - `enqueue_job(&self, path: &Path, fingerprint: &str, now: DateTime<Utc>) -> Result<Enqueued, StoreError>` (§6.6.3) ;
    - `claim_due_jobs(&self, owner: &str, now: DateTime<Utc>, limit: usize) -> Result<Vec<Job>, StoreError>` ;
    - `claim_job(&self, id: i64, owner: &str, now: DateTime<Utc>) -> Result<Option<Job>, StoreError>` : réclame ce job seulement s'il est `queued` et échu ;
    - `requeue_orphans(&self, now: DateTime<Utc>) -> Result<usize, StoreError>` ;
    - `release_job(&self, id: i64, owner: &str) -> Result<(), StoreError>` : `queued`, `attempts − 1`, `owner = NULL` ;
    - `get_job(&self, id: i64) -> Result<Option<Job>, StoreError>` ;
    - `last_alive(&self) -> Result<Option<DateTime<Utc>>, StoreError>` et `set_last_alive(&self, at: DateTime<Utc>) -> Result<(), StoreError>`.
  - Une réclamation fait `state = running`, `owner`, `attempts + 1` et `first_started_at = COALESCE(first_started_at, now)`. L'ordre est `next_attempt_at, id`.
  - `StoreError::LostJob(i64)` : écriture d'un worker qui ne touche aucune ligne (job pas `running`, ou `owner` différent). Message : `Travail introuvable ou repris par une autre instance (n° {id}).`

- [ ] **Step 1: Écrire les tests en échec** (`tests/jobs.rs`, store en mémoire et heures fixes) :
  - `migrates_a_v1_database` : base créée avec seulement la migration 1 (SQL v1 et `user_version = 1`, plus un `run` existant) → `Store::open` passe en version 2 ; le run existant est relu avec `job_id == None`.
  - `enqueue_absorbs_active_duplicate` : deux `enqueue_job` du même chemin → `New(_)`, puis `AlreadyActive`. Avec une casse différente sous Windows (`#[cfg(windows)]`) → `AlreadyActive`.
  - `enqueue_absorbs_processed_fingerprint` : job amené à `done` (via la tâche 6, ou en SQL direct dans ce test) → même chemin et même empreinte → `AlreadyProcessed` ; empreinte différente → `New`.
  - `same_path_new_creation_time_is_a_new_job` : empreintes `"10:1000:2000"`, puis `"10:1000:9000"`, la première terminée → `New` (Review Focus 1).
  - `claim_respects_due_time_and_limit` : 3 jobs, dont un avec `next_attempt_at` dans le futur → `claim_due_jobs(…, limit 1)` renvoie le plus ancien échu ; au second appel, l'autre ; au troisième, rien ; `attempts == 1` et `owner` est renseigné.
  - `requeue_orphans_keeps_attempts` : job réclamé → `requeue_orphans` → 1 ; `queued`, `attempts == 1`, `owner == None`.
  - `release_gives_back_the_attempt` : réclamer puis `release_job` → `attempts == 0`. Avec un mauvais `owner` → `Err(LostJob)`.
  - `last_alive_roundtrip` : `None`, puis la valeur écrite.
- [ ] **Step 2: Lancer** `cargo test -p winflow-store --test jobs` → échec.
- [ ] **Step 3: Implémenter** la migration et `jobs.rs`. Le JSON de `rule_snapshot` est `serde_json` de `Rule` ; ceux de `steps`, `produced` et `step_intent` sont `serde_json`.
- [ ] **Step 4: Lancer** `cargo test --workspace --exclude winflow-desktop` → vert.
- [ ] **Step 5: Commit** `feat(store): jobs table (migration 2), enqueue and claim`

### Task 6: Journal persistant, issues, purge, réessai manuel (`store`)

**Files:**
- Modify: `crates/store/src/jobs.rs`, `crates/store/src/runs.rs`, `crates/store/src/lib.rs`
- Test: `crates/store/tests/jobs.rs`, `crates/store/tests/store.rs`

**Interfaces:**
- Consumes: `Job`, `JobState`, `LostJob` (tâche 5) ; `RunReport` (`core`).
- Produces : toutes les écritures « worker » filtrent sur `id`, `owner` et `state = 'running'`, et renvoient `LostJob` si aucune ligne n'est touchée. Méthodes de `impl Store` :
  - `freeze_rule(&self, id, owner, rule: &Rule, now) -> Result<(), StoreError>` : `rule_snapshot` et `rule_id`.
  - `record_intent(&self, id, owner, intent: &StepIntent, now)`.
  - `record_step(&self, id, owner, record: &StepRecord, produced: &[PathBuf], next: &Path, now)` : une transaction (`steps += record`, `produced += …`, `current_path = next`, `step_index += 1`, `step_intent = NULL`).
  - `schedule_retry(&self, id, owner, error: &str, at: DateTime<Utc>, now)` : `queued`, `next_attempt_at = at`, `last_error`, `owner = NULL`. `step_intent` est conservée.
  - `pub enum JobEnd<'a> { Done(&'a RunReport), Ignored, Failed(&'a RunReport), Dead(&'a RunReport) }`.
  - `finish_job(&self, id, owner, end: JobEnd, now) -> Result<Option<i64>, StoreError>` : change l'état et insère le `run` (avec `job_id`) dans **une** transaction, et renvoie l'id du run (`None` pour `Ignored`). `Done` et `Ignored` remettent `step_intent` à `NULL` ; `Failed` et `Dead` la gardent.
  - `insert_run` garde sa signature (`job_id = NULL`) et partage son code d'insertion et d'élagage avec `finish_job`.
  - `purge_jobs(&self, finished_before: DateTime<Utc>) -> Result<usize, StoreError>` : seulement les jobs terminaux dont `updated_at < finished_before`.
  - `engine_outputs(&self) -> Result<HashSet<String>, StoreError>` : `path_key` de tous les `produced` et `current_path` des jobs dont au moins une étape est faite.
  - `retry_job(&self, id: i64, now) -> Result<(), StoreError>` : le §6.6.8 mot pour mot, y compris le choix de la version de la règle. `StoreError::AlreadyQueued` → « Ce fichier est déjà en file d'attente. ». `StoreError::NotRetryable(i64)` → « Ce travail ne peut pas être relancé. » (job absent, ou ni `failed` ni `dead`).
  - `#[ts(export)] pub struct JobRow { id, source_path, current_path, rule_name: Option<String>, state: String, attempts: u32, max_attempts: u32, next_attempt_at: String, last_error: Option<String>, step_index: u32, step_count: Option<u32>, frozen: bool }` (camelCase, `i64` en `number` comme `RunRow`). `max_attempts = MAX_ATTEMPTS` ; `rule_name` et `step_count` viennent de `rule_snapshot` (sinon `None`) ; `frozen = rule_snapshot.is_some()`.
  - `list_active_jobs(&self) -> Result<Vec<JobRow>, StoreError>` : `queued` et `running`, triés par `created_at, id`.
  - `RunRow` gagne `job_id: Option<i64>` et `can_retry: bool` (le job existe, il est `failed` ou `dead`, et ce run est son plus récent).

- [ ] **Step 1: Écrire les tests en échec :**
  - `record_step_advances_atomically` : après `record_intent` puis `record_step` → `step_index == 1`, `current_path == next`, `step_intent == None`, et `steps.len() == 1`.
  - `worker_writes_require_ownership` : `record_step` avec un autre `owner` → `Err(LostJob)`.
  - `retry_keeps_intent` : `record_intent` puis `schedule_retry` → `queued`, `step_intent` présente, `last_error` renseignée.
  - `finish_writes_run_with_job_id` : `finish_job(Done(&report))` → `list_runs` montre `job_id == Some(id)` et `can_retry == false`. `Dead` → `can_retry == true`, et l'erreur du run est celle du rapport.
  - `ignored_writes_no_run`.
  - `purge_only_old_terminal_jobs` : un job `done` vieux de 31 jours, un `done` récent et un `queued` vieux → `purge_jobs(now − 30 j)` → 1 ; le run du job purgé garde ses données, avec `job_id == None`.
  - `retry_refused_when_file_already_queued` : job `dead` sur `a.txt`, plus un nouveau job actif sur `a.txt` → `Err(AlreadyQueued)` ; le job `dead` n'a pas bougé (Review Focus 4).
  - `retry_without_progress_reselects_rule` : `step_index == 0` et `step_intent == None` → `rule_snapshot == None`, `attempts == 0`, `queued`, échu tout de suite.
  - `retry_mid_chain_uses_current_rule_when_prefix_unchanged` : version figée `[Rename A, Move X]`, `step_index = 1` ; la règle en base devient `[Rename A, Move Y]` → la version figée devient la règle en base. Si la règle devient `[Rename B, Move Y]` → l'ancienne version figée est gardée. Si la règle est supprimée → elle est gardée aussi.
  - `retry_refused_for_done_job` → `NotRetryable`.
  - `engine_outputs_lists_produced_and_current` : après un `record_step` avec `produced = [T]` → l'ensemble contient `path_key(T)`.
  - `list_active_jobs_shows_frozen_progress` : un job `running` avec une version figée de 3 actions et `step_index` 1 → `frozen`, `step_count == Some(3)`, `step_index == 1`.
- [ ] **Step 2: Lancer** `cargo test -p winflow-store` → échec.
- [ ] **Step 3: Implémenter.** Comparer les préfixes d'actions avec `PartialEq` sur `Action`.
- [ ] **Step 4: Lancer** `cargo test --workspace --exclude winflow-desktop` → vert, et `apps/desktop/src/bindings/JobRow.ts` et `RunRow.ts` régénérés.
- [ ] **Step 5: Commit** `feat(store): durable step journal, job outcomes, purge and manual retry`

### Task 7: Dispatcher sur la file (`agent`)

**Files:**
- Create: `crates/agent/src/queue.rs`
- Modify: `crates/agent/src/dispatcher.rs` (réécriture), `crates/agent/src/lib.rs`, `crates/core/src/testing.rs`
- Test: `crates/agent/tests/dispatcher.rs` (adapté), `crates/agent/tests/queue.rs`

**Interfaces:**
- Consumes: tâches 1 à 6.
- Produces (`queue.rs`) :
  - `pub struct QueueOpts { pub poll: Duration, pub max_in_flight: usize, pub max_runs: usize, pub max_attempts: u32, pub retry_base: Duration, pub retry_factor: u32, pub heartbeat: Duration, pub catchup_margin: Duration, pub catchup_max_gap: Duration, pub retention: Duration }`, avec un `Default` aux valeurs du §6.6.9 (`max_attempts = winflow_store::MAX_ATTEMPTS`).
  - `pub fn retry_delay(opts: &QueueOpts, attempts: u32) -> Duration` = `retry_base × retry_factor^(attempts−1)`.
  - `pub fn instance_id() -> String` = `{pid}-{horodatage ms}`.
- Produces (`dispatcher.rs`) :
  - `Dispatcher::new(store, converter, notifier, stability: StabilityOpts, queue: QueueOpts) -> Arc<Dispatcher>`. Mettre à jour tous les appelants : `app.rs` et les tests `dispatcher.rs`, `watch_e2e.rs`, `app.rs`. `in_flight` disparaît (l'index unique joue ce rôle) ; le sémaphore prend `queue.max_runs` places.
  - `pub fn enqueue_path(&self, path: &Path) -> Option<i64>`. On écarte les chemins filtrés (§6.1-2), ceux de l'anti-boucle (§6.1-3) et ceux qu'aucune règle active ne couvre ; on calcule l'empreinte, on appelle `store.enqueue_job`, on réveille la boucle, et on renvoie l'id seulement pour un `New`. Les lignes de journal `tracing` existantes (« ignoré : … ») restent.
  - `pub enum JobResult { Done(RunReport), Ignored, Retry { at: DateTime<Utc>, error: String }, Failed(RunReport), Dead(RunReport), Released, Lost }`.
  - `pub async fn run_job(self: &Arc<Self>, job: Job) -> JobResult` : le §6.6.4, du point « un job pris en charge » à l'issue. Classement de l'issue d'après §6.6.6, avec `opts.max_attempts`. Pour `Dead`, l'erreur devient `"{erreur} (abandonné après {max_attempts} tentatives)"`. Une panique dans `spawn_blocking` est passagère, avec le message `Erreur interne du moteur`. La notification d'échec n'est envoyée qu'à `Failed` et `Dead`.
  - Le journal concret est un `StoreJournal` privé sur `Arc<Mutex<Store>>`, avec `id` et `owner`, qui alimente aussi `RecentWrites`. `token` vaut l'id du job.
  - `pub async fn handle_path(self: &Arc<Self>, path: PathBuf) -> Option<RunReport>` : `enqueue_path`, puis `claim_job`, puis `run_job`. Renvoie `Some` pour `Done`, `Failed` et `Dead`. C'est la porte d'entrée des tests v1, gardée telle quelle.
  - `pub async fn drain(self: &Arc<Self>) -> Vec<JobResult>` (tests) : réclame et exécute tous les jobs échus, en boucle, jusqu'à ce qu'il n'y en ait plus d'échu.
  - `pub fn wake(&self)` (`tokio::sync::Notify`).
- Produces (`core/testing.rs`) : `pub struct FlakyConverter { failures: AtomicUsize, error: ConvertError }`, qui renvoie `error` les `failures` premières fois puis se comporte comme `FakeConverter`, et `FlakyConverter::new(failures: usize, error: ConvertError)`.

- [ ] **Step 1: Adapter les tests v1 de `tests/dispatcher.rs`** au nouveau `Dispatcher::new(…, QueueOpts { retry_base: 50 ms, retry_factor: 2, ..Default })`. Deux tests v1 changent de résultat, comme l'exige la spec :
  - la stabilité expirée donne maintenant `None` côté `handle_path`, un job `queued` avec `last_error == "Le fichier est resté en cours d'écriture"` et aucun run ;
  - un double événement est absorbé par la file au lieu de `in_flight`.
- [ ] **Step 2: Écrire les nouveaux tests en échec** (`tests/queue.rs`) :
  - `retry_delay_follows_spec` : avec les valeurs par défaut → 30 s, 120 s, 480 s, 1920 s pour `attempts` 1 à 4.
  - `transient_failure_is_retried_then_succeeds` : `ConvertToPdf` avec `FlakyConverter::new(2, ConvertError::Timeout)`, `retry_base` 50 ms. On fait `drain` et on attend, en boucle, jusqu'au `Done` (délai max 5 s) → un seul run « success » ; job `attempts == 3` ; aucune notification d'échec.
  - `poison_job_goes_dead_after_max_attempts` : `FlakyConverter::new(usize::MAX, ConvertError::Failed("COM".into()))` → `Dead` après 5 prises en charge ; **une** notification `Winflow — échec` dont le corps se termine par `(abandonné après 5 tentatives)` ; un seul run « failed ».
  - `definitive_failure_is_not_retried` : extension non convertible → `Failed` dès la 1ʳᵉ prise en charge, `attempts == 1`.
  - `kill_mid_chain_then_restart_resumes`. Règle `[Rename "{name}_r", ConvertToPdf { keep_source: false }]`. Le dispatcher A utilise un `BlockingConverter` (local au test : il signale qu'il a démarré sur un `std::sync::mpsc`, puis bloque pour toujours). On lance `handle_path` sur A dans une tâche et on attend le signal : le renommage est fait et l'intention de conversion est enregistrée. On « tue » A en abandonnant sa tâche ; son thread bloqué ne réécrira jamais. Le dispatcher B est créé sur le **même fichier** de base (`Store::open` d'un tempfile), avec un `FakeConverter`. Puis `requeue_orphans` et `drain` côté B. On vérifie un seul `x_r.pdf`, plus aucun `x_r.docx` ni `x.docx`, `FakeConverter.calls() == 1`, un run « success » dont `steps.len() == 2`, et un job `attempts == 2`.
  - `rule_deleted_while_queued_is_ignored` : `enqueue_path`, puis `set_rules(vec![])`, puis `drain` → `Ignored`, aucun run (Review Focus 2).
  - `rule_edited_mid_chain_finishes_with_frozen_rule` : job réclamé, règle figée `[Rename, Move out]`, `record_step` de l'étape 0 fait à la main ; la règle en base devient `[Rename, Move other]` ; `requeue_orphans` puis `drain` → le fichier est dans `out` (Review Focus 2).
- [ ] **Step 3: Lancer** `cargo test -p winflow-agent` → échec.
- [ ] **Step 4: Implémenter** `queue.rs`, le dispatcher et `FlakyConverter`.
- [ ] **Step 5: Lancer** `cargo test --workspace --exclude winflow-desktop` et `cargo clippy …` → vert.
- [ ] **Step 6: Commit** `feat(agent): queue-backed dispatcher with retries and resumable runs`

### Task 8: Boucle, démarrage, battement, arrêt et rattrapage (`agent`)

**Files:**
- Create: `crates/agent/src/catchup.rs`
- Modify: `crates/agent/src/app.rs`, `crates/agent/src/dispatcher.rs` (boucle), `crates/agent/src/lib.rs`
- Test: `crates/agent/tests/app.rs`, `crates/agent/tests/catchup.rs`

**Interfaces:**
- Consumes: `Dispatcher`, `QueueOpts` (tâche 7) ; `requeue_orphans`, `purge_jobs`, `engine_outputs`, `last_alive`, `set_last_alive` (tâches 5 et 6) ; `watched_folders`.
- Produces :
  - `pub fn spawn_scheduler(self: &Arc<Self>, shutdown: CancellationToken) -> JoinHandle<()>` (dans `dispatcher.rs`). Elle réclame jusqu'à `max_in_flight − en cours` jobs à chaque `poll` ou `wake`, et lance un `run_job` par job. À l'annulation, elle ne réclame plus rien et appelle `release_job` pour chaque job encore en attente de stabilité ou de place d'exécution (le dispatcher tient cet ensemble).
  - `catchup.rs` :
    - `pub fn scan_since(folders: &[(PathBuf, bool)], since: SystemTime) -> Vec<PathBuf>` : fichiers seulement, filtre §6.1-2 appliqué, `max(création, modification) > since`.
    - `pub enum CatchUp { Skipped, Enqueued(usize), TooOld(usize) }`.
    - `pub fn catch_up(d: &Dispatcher, folders: &[(PathBuf, bool)], last_alive: Option<DateTime<Utc>>, now: DateTime<Utc>, opts: &QueueOpts) -> CatchUp` : le §6.6.7, notifications comprises. `pub const CATCHUP_TITLE: &str = "Winflow — rattrapage"`. Corps : `{N} fichier(s) arrivé(s) pendant l'arrêt de l'agent en cours de traitement.` et `{N} fichier(s) arrivé(s) pendant un arrêt de plus de 7 jours : non traité(s).`
  - `AgentConfig` gagne `pub queue: QueueOpts`. `run()` suit l'ordre de démarrage du §6.6.4. Le battement est une tâche qui écrit `last_alive_at` tout de suite, puis toutes les `heartbeat` secondes, avec une purge (`now − retention`) au démarrage et toutes les 24 h. À l'arrêt : boucle annulée, jobs relâchés, dernier `set_last_alive`.
  - Dans `app.rs`, la pompe des événements appelle `enqueue_path` au lieu de `handle_path`.

- [ ] **Step 1: Écrire les tests en échec.**

  `tests/catchup.rs`, sur le `Dispatcher` et des fichiers aux dates fixées avec `File::set_modified` :
  - `catchup_ignores_files_older_than_checkpoint` : 500 fichiers anciens (mtime = `last_alive − 1 h`) et 2 récents → `Enqueued(2)` (Review Focus 3).
  - `catchup_skips_engine_outputs_and_known_fingerprints` : un fichier produit par un job (`engine_outputs`) et un fichier dont l'empreinte est déjà `done` → non mis en file.
  - `catchup_beyond_max_gap_enqueues_nothing` : `last_alive = now − 8 j`, 3 fichiers récents → `TooOld(3)`, aucun job, et une notification `Winflow — rattrapage` dont le corps commence par `3 fichier(s) arrivé(s) pendant un arrêt de plus de 7 jours`.
  - `catchup_skipped_without_or_with_future_checkpoint` : `last_alive` vaut `None`, puis `now + 1 h` → `Skipped`.
  - `catchup_notifies_count` : `Enqueued(2)` → corps `2 fichier(s) arrivé(s) pendant l'arrêt de l'agent en cours de traitement.`

  `tests/app.rs`, avec `run()` et des `QueueOpts` courts (poll 50 ms, heartbeat 200 ms) :
  - `files_created_while_agent_down_are_processed_at_startup` : agent démarré puis arrêté (annulation, attente de la fin de `run`), 2 fichiers créés dans `in`, agent redémarré → les 2 fichiers sont dans `out` sous 5 s, et il y a 2 runs « success ».
  - `orphan_running_job_is_resumed_at_startup` : avant le démarrage, la base contient un job réclamé par une autre instance (`claim_due_jobs("ancienne", …)`) → après démarrage, le fichier est traité.
  - `graceful_shutdown_releases_waiting_jobs_without_consuming_attempt` : un fichier gardé en croissance (ajout d'un octet toutes les 30 ms, donc jamais stable), agent arrêté → job `queued` avec `attempts == 0` ; on arrête d'écrire et on redémarre → fichier traité (Review Focus 5).
  - `heartbeat_writes_last_alive` : après 300 ms, `last_alive` est renseigné et proche de maintenant.
- [ ] **Step 2: Lancer** `cargo test -p winflow-agent` → échec.
- [ ] **Step 3: Implémenter** `catchup.rs`, `spawn_scheduler` et la séquence de `run()`.
- [ ] **Step 4: Lancer** `cargo test --workspace --exclude winflow-desktop` et `cargo clippy …` → vert.
- [ ] **Step 5: Commit** `feat(agent): scheduler, startup recovery, heartbeat and capped catch-up`

### Task 9: Bout en bout sur le binaire : kill réel (`agent`)

**Files:**
- Modify: `crates/agent/src/main.rs`
- Create: `crates/agent/tests/binary_e2e.rs`
- Modify: `docs/ARCHITECTURE.md` §8 (une ligne sur `WINFLOW_SOCKET`)

**Interfaces:**
- Produces : `main.rs` lit `WINFLOW_SOCKET` (nom du socket, défaut `winflow_ipc::SOCKET_NAME`). Les tests s'en servent pour ne pas rencontrer l'agent réel de la machine.
- Consumes : `env!("CARGO_BIN_EXE_winflow-agent")`, `Store::open`, `request_on`.

Un helper du test lance le binaire avec `WINFLOW_DATA_DIR=<tempdir>`, `WINFLOW_SOCKET=winflow-test-<uuid>` et `WINFLOW_CONVERTER=none`, et attend le `Pong`. Les règles sont écrites dans `<tempdir>/winflow.db` avant le lancement. `Child::kill()` correspond à `TerminateProcess` sous Windows et à `SIGKILL` ailleurs.

- [ ] **Step 1: Écrire les tests en échec :**
  - `killed_agent_resumes_job_after_restart` : règle Move `in → out`. On lance l'agent, puis on écrit un fichier qu'on fait grossir d'un octet toutes les 100 ms, pour garder le job en attente de stabilité. Après 1 s : `kill()`, puis on arrête d'écrire. On relance → le fichier est dans `out` sous 10 s ; un run « success » ; job `attempts == 2`.
  - `files_created_while_binary_down_are_processed` : on lance l'agent, puis `kill()` après le `Pong` (le battement a écrit `last_alive_at` au démarrage). On crée 2 fichiers et on relance → les 2 fichiers sont dans `out` sous 10 s.
- [ ] **Step 2: Lancer** `cargo test -p winflow-agent --test binary_e2e` → échec (`WINFLOW_SOCKET` ignoré : le binaire voit l'agent réel ou un autre test).
- [ ] **Step 3: Implémenter** la lecture de `WINFLOW_SOCKET` et la ligne de spec au §8.
- [ ] **Step 4: Lancer** `cargo test --workspace --exclude winflow-desktop` → vert.
- [ ] **Step 5: Commit** `test(agent): real-process kill and downtime end-to-end tests`

### Task 10: Historique : file d'attente et « Réessayer » (desktop)

**Files:**
- Modify: `apps/desktop/src-tauri/src/commands.rs`, `apps/desktop/src-tauri/src/lib.rs`
- Modify: `apps/desktop/src/api.ts`, `apps/desktop/src/features/history/HistoryPage.tsx`
- Create: `apps/desktop/src/features/history/QueueSection.tsx`, `apps/desktop/src/lib/jobs.ts`
- Test: `apps/desktop/src/lib/jobs.test.ts`, `apps/desktop/src/features/history/HistoryPage.test.tsx`, tests Rust de `commands.rs`

**Interfaces:**
- Consumes: `list_active_jobs`, `retry_job`, `JobRow`, `RunRow.jobId` et `RunRow.canRetry` (tâche 6).
- Produces :
  - Commandes Tauri `list_jobs() -> Result<Vec<JobRow>, String>` et `retry_job(job_id: i64) -> Result<(), String>`, sur le modèle `*_impl(&Store, …)` des commandes existantes, et enregistrées dans `lib.rs`.
  - `api.ts` : `listJobs = () => invoke<JobRow[]>("list_jobs")` et `retryJob = (jobId: number) => invoke<void>("retry_job", { jobId })`.
  - `lib/jobs.ts` : `jobStatusLabel(job: JobRow): string`, selon le §6.6.8 :
    - `queued` sans tentative → « En attente » ;
    - `queued` avec tentatives → « Nouvel essai à HH:MM (n/max) », où `n = attempts + 1` et l'heure est en `fr-FR` ;
    - `running` sans règle figée → « Attente de fin d'écriture » ;
    - `running` avec règle figée → « En cours (étape k/n) », où `k = stepIndex + 1`.
  - `QueueSection` : section « En file d'attente » avec, par job, le nom du fichier, la règle (« — » sinon), le libellé et la dernière erreur. Elle n'apparaît pas quand la liste est vide. Rafraîchie par le même `usePolling` (2 s) que l'Historique.
  - Ligne d'exécution : bouton « Réessayer » quand `canRetry`. Un clic appelle `retryJob(run.jobId)` puis rafraîchit. Une erreur s'affiche telle quelle, par exemple « Ce fichier est déjà en file d'attente. ».

- [ ] **Step 1: Écrire les tests en échec :**
  - Rust `retry_job_reports_already_queued` : `retry_job_impl` sur un store où le fichier a un job actif → `Err("Ce fichier est déjà en file d'attente.")`.
  - `jobs.test.ts` : un cas par libellé, avec les valeurs exactes. Exemple : `{state: "queued", attempts: 1, maxAttempts: 5, nextAttemptAt: "2026-11-09T13:32:00.000Z"}` → `/^Nouvel essai à \d{2}:\d{2} \(2\/5\)$/`.
  - `HistoryPage.test.tsx` :
    - `shows queue section when jobs are pending` : « En file d'attente », le nom du fichier et « En cours (étape 2/3) » sont visibles ;
    - `hides queue section when empty` ;
    - `retry button calls retryJob and refreshes` : `canRetry: true` → clic sur « Réessayer » → `retryJob` appelé avec le `jobId`, puis `listRuns` appelé une fois de plus ;
    - `retry error is shown` : `retryJob` rejette avec « Ce fichier est déjà en file d'attente. » → le texte est visible ;
    - `no retry button when canRetry is false`.
- [ ] **Step 2: Lancer** `pnpm vitest run` et `cargo test -p winflow-desktop` → échec.
- [ ] **Step 3: Implémenter.**
- [ ] **Step 4: Lancer** `pnpm vitest run`, `pnpm tsc --noEmit` et `cargo test -p winflow-desktop` → vert.
- [ ] **Step 5: Commit** `feat(ui): queue section and retry in Historique`

### Task 11: Recette, rebase, vérification complète, PR

**Files:**
- Modify: `docs/ACCEPTANCE.md`

- [ ] **Step 1: Ajouter à `docs/ACCEPTANCE.md`** les scénarios manuels Windows, au format des scénarios existants :
  1. tuer `winflow-agent.exe` (Gestionnaire des tâches) pendant la copie d'un gros fichier, puis le relancer → fichier traité ;
  2. agent arrêté, enregistrer 3 fichiers depuis Telegram dans le dossier surveillé, démarrer l'agent → 3 fichiers traités et notification « rattrapage » ;
  3. fichier `.docx` ouvert dans Word et règle `Move` → « Nouvel essai à … » dans l'Historique, puis traitement après fermeture de Word ;
  4. « Réessayer » sur un échec après correction de la règle ;
  5. redémarrer Windows pendant une file non vide → reprise à l'ouverture de session.
- [ ] **Step 2: Rebaser** sur `feat/v1` (`git fetch` puis `git rebase feat/v1`) et résoudre les conflits dans `dispatcher.rs`, `actions.rs` et `app.rs` en gardant le comportement de `feat/v1` (journaux `tracing`, PDF laissé tel quel, icône).
- [ ] **Step 3: Lancer** toute la CI locale : `cargo fmt --all --check` ; `cargo clippy --workspace --exclude winflow-desktop --all-targets -- -D warnings` ; `cargo test --workspace` ; `pnpm vitest run` ; `pnpm tsc --noEmit` ; et `git diff --exit-code -- apps/desktop/src/bindings` après les tests → tout vert.
- [ ] **Step 4: Commit** `docs: acceptance scenarios for the durable queue`, push de `feat/durable-queue`, puis PR vers `feat/v1` : résumé, lien vers §6.6, liste des tests et limites connues (FAT/exFAT, `Notify` rejouée).
