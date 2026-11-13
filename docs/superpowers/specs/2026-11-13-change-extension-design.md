# Action « Changer l'extension » — design court

**Date :** 2026-11-13 · **Taille :** petit changement · **Base :** `main` (v0.1.0, file durable incluse)

## Intention

L'auteur veut transformer automatiquement les `.zip` déposés dans un dossier surveillé en `.cbz` (archives de bande dessinée), sans garder l'original. Un `.cbz` est une archive zip sous une autre extension : il suffit de changer l'extension, rien n'est recompressé. Aujourd'hui aucune action ne le permet : « Renommer » conserve toujours l'extension d'origine, et c'est voulu.

## Objectifs / non-objectifs

- **Objectif :** une nouvelle action, ajoutée sans modifier le comportement des actions existantes ni le format des règles déjà enregistrées.
- **Objectif :** servir aussi à d'autres cas du même genre (`.rar` → `.cbr`).
- **Non-objectif :** vérifier le contenu du fichier ou convertir un format en un autre.
- **Anti-objectif :** écraser un fichier, ou laisser l'original en plus de la copie renommée.

## Approches envisagées

| Approche | Pour | Contre |
|---|---|---|
| **« Changer l'extension » (retenue par l'auteur)** | Générique, couvre `.cbz` et `.cbr` | Rien n'empêche un changement absurde (`.docx` → `.pdf`) |
| « Convertir en CBZ » dédiée | Vérifie que c'est bien un zip | Ne sert qu'à ce cas |

## Comportement

- **Modèle :** `Action::ChangeExtension { extension: String }`, JSON `{"type":"changeExtension","extension":"cbz"}`. Ajout pur : `schemaVersion` reste 1, une ancienne règle se lit à l'identique.
- **Normalisation** (`Rule::normalized`, comme les conditions d'extension) : espaces et points en tête retirés, minuscules. `.CBZ` → `cbz`.
- **Validation** (§5.2), messages en français :
  - extension vide → `Indiquez la nouvelle extension.`
  - caractère interdit (`< > : " / \ | ? *`, contrôle, espace, point) → `Extension invalide : {valeur}`.
- **Effet :** dans le même dossier, `nom.zip` devient `nom.cbz`. Le nom sans extension ne change pas. Le fichier est déplacé exactement comme pour « Renommer » (lien physique puis suppression), donc l'original disparaît et rien n'est copié.
- **Collisions :** `unique_destination` comme partout, donc `nom (1).cbz` si `nom.cbz` existe déjà. Jamais d'écrasement.
- **Fichier sans extension :** l'extension est ajoutée (`Makefile` → `Makefile.cbz`).
- **Extension déjà correcte** (comparaison insensible à la casse) : aucune opération, note `Extension inchangée`, la chaîne continue.
- **Chaîne :** le chemin transmis à l'étape suivante est le nouveau fichier, comme pour `Rename`.
- **Simulation :** même `plan_action`, donc la même cible que l'exécution réelle.
- **Reprise après plantage (§6.6) :** même traitement que `Rename` / `Move` dans `reconcile`.
- **Interface :** libellé `Changer l'extension`, verbe d'étape `Changer l'extension`, champ `Nouvelle extension` (exemple `cbz`), résumé `Changer l'extension en .cbz`. L'entrée est ajoutée au registre `kinds` ; le contrôle d'exhaustivité de `tsc` garantit qu'elle n'est pas oubliée.

## Laissé à l'implémenteur

Noms internes, emplacement des tests, ordre des commits. Spec à mettre à jour : §2 (liste des actions), §5.1, §5.2, §6.2 ; `ACCEPTANCE.md` gagne un scénario « zip → cbz ».

## Exemple de règle (le cas de l'auteur)

Quand un fichier apparaît dans `D:\BD\À trier` · Si l'extension est `zip` · Alors **Changer l'extension** → `cbz` (puis, au choix, Déplacer vers `D:\BD`).
