# « Changer l'extension » Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add an action that replaces a file's extension in place (`nom.zip` → `nom.cbz`), without touching any existing behaviour.

**Architecture:** New variant `Action::ChangeExtension { extension }` in `winflow-core`; it plans like `Rename` (same folder, same stem, new extension) and applies through the existing `place_moving`, so journaling, crash reconciliation, no-clobber and simulation come for free. The UI only gains a registry entry.

**Tech Stack:** Rust (serde, ts-rs), React 18 + TypeScript, Vitest.

**Spec:** `docs/superpowers/specs/2026-11-13-change-extension-design.md` (and `docs/ARCHITECTURE.md`, which it amends).

## Global Constraints

- Additive only: `schemaVersion` stays 1; existing rules and actions behave exactly as before.
- JSON: `{"type":"changeExtension","extension":"cbz"}`; TS types come only from ts-rs.
- Messages, verbatim: `Indiquez la nouvelle extension.` · `Extension invalide : {valeur}` · note `Extension inchangée`.
- UI texts, verbatim: label `Changer l'extension`, step verb `Changer l'extension`, field `Nouvelle extension`, summary `Changer l'extension en .{ext}`.
- Never overwrite; the original is moved, never copied.

## Review Focus

1. Target name already taken (`nom.cbz` exists) → `nom (1).cbz`, nothing overwritten. → Task 1 `change_extension_never_overwrites`.
2. Same extension, any case (`a.CBZ` → `cbz`) → no-op, chain continues. → Task 1 `change_extension_same_ext_is_noop`.
3. User types `.CBZ` → stored `cbz`. → Task 1 `normalized_cleans_target_extension`.
4. Crash between link and unlink → reconciled like Rename. → Task 1 `reconcile_change_extension_like_rename`.
5. File without extension (`Makefile`) → `Makefile.cbz`. → Task 1 `change_extension_adds_missing_ext`.

---

### Task 1: Core action, validation, reconciliation

**Files:**
- Modify: `crates/core/src/model.rs` (variant + `kind()` → `"changeExtension"`), `crates/core/src/validate.rs`, `crates/core/src/actions.rs` (`plan_action`, `apply_step`), `crates/core/src/reconcile.rs` (same arm as `Rename | Move`)
- Test: `crates/core/tests/actions.rs`, `crates/core/tests/model.rs`, `crates/core/tests/simulate.rs`, reconcile tests where `Rename` is tested
- Docs: `docs/ARCHITECTURE.md` §2, §5.1, §5.2, §6.2

**Interfaces:**
- Produces: `Action::ChangeExtension { extension: String }`; `pub const ERR_EXTENSION_REQUIRED`, `pub const NOTE_UNCHANGED_EXTENSION = "Extension inchangée"`; validation message `format!("Extension invalide : {ext}")`.

- [ ] **Step 1: failing tests** — `change_extension_renames_in_place` (`scan.pdf` + `cbz` → output `dir/scan.cbz`, `scan.pdf` gone, produced == [output]); `change_extension_never_overwrites` (`scan.cbz` exists → `scan (1).cbz`, old content intact); `change_extension_same_ext_is_noop` (`a.CBZ`, `cbz` → output == input, produced empty); `change_extension_adds_missing_ext` (`Makefile` → `Makefile.cbz`); `normalized_cleans_target_extension` (`" .CBZ "` → `"cbz"`); `validate_rejects_empty_extension` (`""` → `Indiquez la nouvelle extension.`); `validate_rejects_bad_extension` (`"c/z"` → `Extension invalide : c/z`); `simulation_of_change_extension_matches_run`; `reconcile_change_extension_like_rename` (input gone, target present → done at target); `action_kind` → `"changeExtension"`; JSON tag `"type":"changeExtension"`.
- [ ] **Step 2:** `cargo test -p winflow-core` → FAIL (unknown variant).
- [ ] **Step 3:** implement. Normalisation: trim, strip leading `.`, lowercase. Validation runs on the raw value after trimming; forbidden: `< > : " / \ | ? *`, control chars, space, `.`. Plan: same-ext (case-insensitive) → note `Extension inchangée`; else `unique_destination(dir, stem, Some(ext))`. Apply: `place_moving(current, dir, stem, Some(ext), …)`.
- [ ] **Step 4:** `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check` → all green.
- [ ] **Step 5:** commit `feat(core): « Changer l'extension » action`.

### Task 2: UI registry entry

**Files:**
- Modify: `apps/desktop/src/lib/defaults.ts` (`changeExtension: () => ({ type: "changeExtension", extension: "cbz" })`), `apps/desktop/src/lib/kinds.tsx` (entry with the verbatim texts), `apps/desktop/src/lib/validate.ts` (empty → `Indiquez la nouvelle extension.`)
- Test: `apps/desktop/src/lib/ruleDraft.test.ts` (registry keys now include `changeExtension`), `apps/desktop/src/features/rules/RuleEditor.test.tsx` (`ajouter « Changer l'extension » affiche le champ Nouvelle extension`)
- Docs: `docs/ACCEPTANCE.md` new scenario « zip → cbz »

- [ ] **Step 1:** update/add the tests; `pnpm vitest run` → FAIL.
- [ ] **Step 2:** implement; `pnpm vitest run` and `pnpm tsc --noEmit` → PASS.
- [ ] **Step 3:** commit `feat(ui): « Changer l'extension » in the rule editor`.
