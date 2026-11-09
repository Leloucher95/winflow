# Winflow — recette manuelle Windows (v1)

À dérouler sur un vrai Windows 11 (machine ou VM) avec l'installateur `Winflow_*_x64-setup.exe` produit par la CI (artefact `winflow-installer`) ou par `pnpm tauri build`. Cocher chaque scénario une fois le résultat obtenu **exactement** comme décrit.

Préparation : créer `%USERPROFILE%\Winflow\Entrée` et `%USERPROFILE%\Winflow\Classés`, et repérer le dossier « Google Drive pour ordinateur » (ou OneDrive) local.

| # | Scénario | Résultat attendu | OK |
|---|---|---|---|
| 1 | **Scénario de référence.** Règle « Documents Word » sur `Entrée` ; si extension `docx` ; alors Convertir en PDF (sans conserver l'original), Renommer `{date}_{name}`, Déplacer vers `Classés`, Copier vers le dossier Drive, Notifier `Document traité` / `{name}.{ext}`. Déposer `Compte rendu.docx` dans `Entrée`. | `Classés\AAAA-MM-JJ_Compte rendu.pdf` existe ; une copie identique est dans le dossier Drive ; `Entrée` est vide ; un toast « Document traité » s'affiche ; l'historique montre une ligne `Réussi` avec cinq étapes. | ☐ |
| 2 | Ouvrir un `.docx` avec Word **directement** dans `Entrée` (règle 1 active), le modifier, l'enregistrer, le fermer. | Le fichier `~$…` créé par Word n'est jamais traité ; seul le document, une fois fermé et stable, l'est. | ☐ |
| 3 | Télécharger un fichier avec Chrome dans un dossier surveillé par une règle « Déplacer vers ». | Le `.crdownload` n'est jamais traité ; le fichier final est déplacé **une seule fois**, après la fin du téléchargement. | ☐ |
| 4 | Copier un fichier de 2 Go (depuis une clé USB ou un autre disque) dans un dossier surveillé. | Traité une seule fois, après la fin de la copie ; une seule ligne dans l'historique. | ☐ |
| 5 | Règle `Renommer {date}_{name}` sur son propre dossier ; y déposer `a.txt`. | Un seul renommage (`AAAA-MM-JJ_a.txt`), pas de `AAAA-MM-JJ_AAAA-MM-JJ_a.txt`. | ☐ |
| 6 | Règle « Déplacer vers » une clé USB (autre lecteur). | Le fichier arrive sur la clé ; la source est supprimée seulement après la copie. | ☐ |
| 7 | Fermer la fenêtre Winflow, puis déposer un fichier concerné par une règle. | La règle s'applique quand même (l'agent tourne seul). | ☐ |
| 8 | Redémarrer Windows (case « Lancer l'agent au démarrage de Windows » cochée). | Après ouverture de session, l'agent tourne (Gestionnaire des tâches : `winflow-agent.exe`) et applique les règles sans ouvrir l'interface. | ☐ |
| 9 | Tuer `winflow-agent.exe` dans le Gestionnaire des tâches, l'interface ouverte. | En moins de 5 s, la bannière affiche `Agent arrêté` et une notification Windows « Winflow — agent arrêté » apparaît ; `Démarrer` relance l'agent et la bannière repasse à `Agent actif · …`. | ☐ |
| 10 | Machine **sans** Word ni LibreOffice — ou, sur une machine qui a Word : définir la variable utilisateur `WINFLOW_CONVERTER=none`, puis quitter l'agent (icône de notification) et rouvrir Winflow. Ajouter l'action « Convertir en PDF » dans l'éditeur, puis déposer un `.docx`. | L'éditeur affiche `Aucun convertisseur trouvé : installez Word ou LibreOffice` ; l'exécution produit `Échec` avec ce message, et un toast `Winflow — échec`. | ☐ |
| 11 | **Simulation.** Dans l'éditeur de la règle 1, « Tester sur un fichier… » sur `Compte rendu.docx`. | Les cinq étapes s'affichent avec les chemins prévus, `Simulation : aucun fichier n'a été modifié.` ; rien ne bouge sur le disque ; l'exécution réelle qui suit aboutit exactement au chemin annoncé. | ☐ |
| 12 | **Icône de notification.** Avec l'agent démarré, regarder la zone de notification ; double-cliquer l'icône, puis « Quitter l'agent » dans son menu. | Icône Winflow présente (info-bulle « Winflow — agent actif ») ; le double-clic ouvre Winflow ; « Quitter l'agent » fait disparaître l'icône et la bannière passe à `Agent arrêté`. | ☐ |
| 13 | **PDF déjà en PDF.** Règle « si extension `docx` ou `pdf`, alors Convertir en PDF puis Déplacer » ; déposer un `.pdf`. | Pas d'échec : le PDF est simplement déplacé. Penser à supprimer ensuite la variable `WINFLOW_CONVERTER` du scénario 10. | ☐ |

## Limites connues (à ne pas considérer comme des échecs)

- **Lecteurs réseau** : la surveillance (`ReadDirectoryChangesW`) y est peu fiable.
- **Word** : si une conversion dépasse 120 s, le processus PowerShell est arrêté mais `WINWORD.EXE` peut rester ouvert.
- **Binaire non signé** : SmartScreen ou Defender peuvent avertir à l'installation ou au premier lancement.
- **Nouvelle règle** : elle ne traite que les fichiers qui arrivent **après** sa création, pas ceux déjà présents.
