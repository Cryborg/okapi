# Okapi

Nettoyeur et outil d'entretien système de bureau, natif en Rust (Linux d'abord, puis Windows et macOS), inspiré de Kudu (Electron, licence MIT).

Ce fichier ne porte que ce qui change le code qu'on écrit. Le « pourquoi » vit dans `docs/regles/`, les décisions dans `docs/TODO.md` § Décisions actées. Il est chargé à chaque session et par chaque sous-agent : chaque ligne se paie, garde-le court.

## Stack

- Rust 1.99, édition 2024, workspace Cargo. Interface en Slint. Textes affichés en français (source) et anglais.
- Conventions et pièges de la stack : skill `socle-rust:rust`. Ce fichier l'emporte en cas de conflit.

## Commandes

- Build : `cargo build --workspace`
- Tests : `cargo test --workspace` (gate finale) ; une crate : `cargo test -p <crate>` ; un test : `cargo test -p <crate> <mot du nom>`
- Lint : `cargo clippy --workspace --all-targets -- -D warnings` et `cargo fmt --all --check`
- Lancer en local : `cargo run -p okapi-app` (interface), `cargo run -p okapi -- <args>` (CLI)
- Notices des crates embarquées : `scripts/notices.sh` (son en-tête dit quand et comment)

## Architecture

- `crates/rules` (`okapi-rules`) : types serde des règles de nettoyage, résolution des variables (`${CACHE}`...), validation, textes affichés des règles et langue de la session (`texts`). Pas d'E/S hors lecture.
- `crates/platform` (`okapi-platform`) : ce que l'OS fournit, un module par domaine (dossiers, corbeille, élévation, relevés du système...), sans trait ; le code propre à un OS est sous `#[cfg(target_os)]`.
- `crates/engine` (`okapi-engine`) : scan, cache des résultats par ID, nettoyage sûr, reçus. Progression par channel, annulation par jeton.
- `crates/store` (`okapi-store`) : réglages, disposition du tableau de bord, historique (journal des suppressions compris), résumé de la dernière analyse, relevés de l'espace disque, état de l'interface (repli de la barre latérale, ses groupes fermés, alertes de disque masquées), cases décochées mémorisées, accord du nettoyage automatique, journal des traces de chaque binaire (`journal`, crochet de panique). Écriture atomique commune (`file.rs`) : un fichier n'est jamais réécrit à travers un lien.
- `crates/tools` (`okapi-tools`) : un module par outil (doublons, gros fichiers, espace disque, applications...).
- `crates/helper` (`okapi-helper`) : binaire privilégié lancé via pkexec (`packaging/linux/`), liste fermée d'opérations ; sa bibliothèque porte le protocole. Il n'écrit aucun fichier à lui (pas de fichier de traces) : ses traces partent en JSON sur sa sortie d'erreur, que l'interface (`crates/app/src/elevation.rs`, le seul lanceur) lit au fil de l'eau et verse à son journal.
- `crates/cli` (`okapi`) et `crates/app` (`okapi-app`, Slint) : coquilles fines, le CLI au-dessus d'`engine`, l'interface au-dessus d'`engine` et `tools`.
- `engine`, `tools`, `store` et `rules` ne dépendent jamais de Slint ni de `app`.

## Conventions

- Exigence : du Rust idiomatique et irréprochable. Ce qui suit n'est pas négociable, une revue le fait respecter.
- Code et identifiants en anglais, sans abréviation (sauf acronymes usuels et `i`, `j`, `k`).
- Aucune chaîne affichée en dur, aucun nombre magique : traductions (`@tr()` côté Slint) et constantes nommées.
- KISS : la solution la plus simple qui marche, pas d'abstraction spéculative, imiter l'existant plutôt que créer un mécanisme parallèle.
- DRY : chaque connaissance (règle métier, constante, chemin, format) a une seule source. Deux codes qui se ressemblent par hasard ne sont pas une duplication.
- SOLID : une responsabilité par module et par type ; `engine` et `tools` prennent à `okapi-platform` ce qui dépend de l'OS (sauf les modules Linux de `tools`, D-14), et ce qu'un test remplace par une doublure se passe en paramètre (fonction, racine, trait de l'outil).
- Erreurs typées (`thiserror`) dans les bibliothèques, `anyhow` seulement dans les binaires. Pas d'`unwrap`/`expect` hors tests, pas d'erreur avalée.
- Observabilité soignée : Franck teste, Claude étudie les traces. `tracing` dans les bibliothèques (une portée par opération, des champs structurés : chemin, raison, code d'erreur système, comptes, durées), jamais une erreur ou un refus sans trace ; les binaires écrivent le journal dans un fichier sous `~/.local/state/okapi/` (`tracing-subscriber`).
- Les lints de `[workspace.lints]` (clippy pedantic, `unsafe_code` interdit...) sont la norme : on ne les affaiblit jamais globalement. Une exception est locale et justifiée : `#[expect(lint, reason = "...")]`.
- Toute bibliothèque a sa doc de module (`//!`) et ses tests unitaires à côté du code.
- Un commentaire n'existe que pour faire comprendre le code, expliquer une correction contre-intuitive, ou retenir une erreur qu'on referait. Jamais de récit, jamais de compte recopié.
- Aucun tiret cadratin dans un texte affiché, sauf un texte légal affiché tel quel (licences, notices).
- Une modale ne se ferme jamais par un clic en dehors : seulement par ses boutons, Échap ou retour.

## Invariants stricts

Numérotés, jamais renumérotés (des agents et des tests les citent par numéro). Un invariant retiré garde son numéro, marqué MORT. Où chacun est tenu dans le code et quel test le garde : `docs/regles/INVARIANTS.md` § Où chaque invariant est tenu dans le code, à lire avant d'en toucher le code.

1. L'interface et le CLI ne transmettent jamais un chemin à supprimer : seulement des identifiants issus du dernier scan, résolus par la bibliothèque qui l'a fait (`engine`, ou l'outil d'`okapi-tools`). `okapi-helper` ne reçoit que les chemins modèles, sans variable, de cibles `needsAdmin` qui suppriment ou qu'il entretient (le vacuum du journal), dans ses propres règles (aucune autre cible qui supprime ou demande l'administrateur n'a le même chemin, `okapi-rules`), refait l'analyse (ou le plan du vacuum) en root et ne nettoie que les groupes dont toutes les règles sont demandées ; en root, un dossier qui n'est ni à root ni au propriétaire de la racine n'est jamais parcouru par l'analyse ni vidé par le nettoyage.
2. L'âge minimal d'un élément est revérifié juste avant sa suppression, descendants compris. Sur FAT et exFAT, qui ne gardent pas de date de changement, la date revérifiée d'un fichier n'est que sa date de modification ; une entrée de la corbeille d'un volume y est jugée par la date de suppression de son `.trashinfo`, elle aussi revérifiée.
3. Le scan et la suppression ne suivent jamais un lien symbolique ; les exclusions se comparent après résolution du chemin réel, que `okapi-helper` ne fait jamais en root : il compare celles que l'interface lui envoie, déjà résolues (`Exclusions::as_written`). Une redescente depuis `/` passe par `reach_path` (ou `reach_with`, `reach`) d'`okapi-platform`, qui ne fait que traverser (`O_PATH`) les dossiers sur son chemin, une entrée dans un sous-dossier déjà ouvert par `enter` ; `Directory::open_child` et `Passage::pass` sont réservés à la plateforme, refusés par `clippy.toml` hors exception locale (`#[expect]`).
4. Une règle est de la donnée : elle ne fournit jamais de commande, d'exécutable ni d'argument. `okapi-helper` n'exécute que des opérations figées dans son code ; l'interface ne lance qu'une commande, pkexec sur le helper, programme et arguments fixes (`crates/app/src/elevation.rs`) ; un démon ne reçoit que des requêtes figées dans `okapi-tools`, leurs limites dans son code (détail : `docs/regles/INVARIANTS.md` § Ce que reçoit chaque démon) : Docker, l'élagage de son cache de construction ; snapd, des lectures et quatre demandes (mettre à jour des snaps, en retirer un, en retirer une révision, oublier une copie de ses données) ; PackageKit, des lectures, le téléchargement des listes de paquets, `UpdatePackages` (paquets signés seulement) et `RemovePackages` (`autoremove` faux ; `allow_deps` faux, sauf dans la simulation, qui ne retire rien) ; le helper de flatpak, `Uninstall`, `PruneLocalRepo` et `RunTriggers` sur l'installation du système ; polkit, une lecture, `CheckAuthorization` de la seule action d'`okapi-helper`, pour la connexion d'Okapi et sans interaction ; le portail du bureau ne reçoit que des demandes figées dans `crates/app/src/portal.rs` : `OpenURI` (`OpenFile`, `OpenDirectory`) pour montrer un dossier ou un fichier dans le gestionnaire de fichiers, par un descripteur, `FileChooser.OpenFile` pour choisir un dossier, et `Settings.ReadOne` pour lire si le bureau est en sombre ; udisks2 ne reçoit que deux lectures, `GetManagedObjects` et `SmartGetAttributes`, cette dernière pour un objet qu'il vient de nommer sous `/org/freedesktop/UDisks2/drives/` ; le systemd de la session ne reçoit que la liste de ses scopes vivants (`ListUnitsByPatterns`) et `KillUnit(scope, "all", SIGTERM | SIGKILL)` d'un scope dont le nom désigne l'appli que l'utilisateur a demandé de fermer pour la désinstaller (`okapi_tools::apps::open`), `SIGKILL` sur un second consentement aux scopes de l'appli encore ouverts, jamais un scope où tournent Okapi ou un de ses ancêtres (inconnu : rien n'est fermé) ; le systemd du système ne reçoit qu'une lecture, `ListUnitsByNames`, de noms figés dans le code, d'unités lues sous `/system.slice` et du service de même nom qu'une socket lue là ; une commande que l'utilisateur lance lui-même (uv, pnpm, et `sudo systemctl disable` ou `enable` d'un service listé par l'écran Démarrage, et de sa socket du même nom quand il en a une, dont seul le nom vient du système, réduit aux lettres sans accent, chiffres, `_`, `.` et `-`, jamais en tête, et celles de l'écran Protection, `ufw`, `nft` et `sshd -T`, figées en entier, et, pour une installation restée inachevée, `sudo apt --fix-broken install`, figée en entier, précédée de `sudo dpkg --remove` des paquets des anciens noyaux cochés, dont seuls les noms viennent du système, réduits aux caractères d'un nom de paquet Debian (minuscules sans accent, chiffres, `+`, `-`, `.`, une lettre ou un chiffre en tête)) n'est que montrée à copier, prise dans le code de l'interface (`by_hand_command`, `startup::command`, `protection::commands`, `protection::ssh_command` et `old_versions::repair_command`), jamais dans une règle. `clippy.toml` interdit partout `std::process::Command`, l'envoi de signaux de std, rustix, signal-hook et `okapi-platform`, et `Session::kill` d'`okapi-tools` (exceptions locales par `#[expect]`) ; `libc` ne s'appelle qu'en `unsafe`, interdit.
5. Les réinitialisations de cache de performance, les maintenances natives, les dossiers à nettoyer choisis par l'utilisateur, les corbeilles (celle du dossier personnel et celles des volumes montés), les anciennes versions des snaps, les environnements flatpak inutilisés, les anciens noyaux et les paquets devenus inutiles sont décochés par défaut.
6. Une racine de suppression résolue et canonisée n'est jamais égale à la valeur d'une variable (`HOME`, `CONFIG`, `SYSTEMDRIVE`..., et `XDG_RUNTIME_DIR`, qu'aucune règle ne nomme et qui n'est que protégé) ni un de ses ancêtres, `TMPDIR` excepté, que l'on ne vide qu'une fois vérifié qu'il ne contient aucune autre variable, et ses ancêtres (`/tmp` quand `pam_tmpdir` met `TMPDIR` sous `/tmp/user/<uid>`), qu'une règle parcourt sans jamais entrer, sous sa racine, dans le dossier de `TMPDIR` ni dans un de ses ancêtres, tant qu'ils ne contiennent aucune autre variable. `okapi-rules` n'en fait qu'un contrôle lexical sur les règles (sauf pour `XDG_RUNTIME_DIR`, laissé au moteur : un `TMPDIR` qui le contient n'écarte que ses propres règles) ; le moteur le refait par identité de fichier (périphérique et inode) des valeurs et de leurs ancêtres. Un dossier à nettoyer choisi par l'utilisateur est jugé par identité (et par le nom pour la corbeille d'un volume), à l'ajout et à chaque analyse (`CustomFolder::locate`, testé), et jamais non plus un ancêtre de `TMPDIR`, un dossier personnel XDG ni un de leurs ancêtres, ni la corbeille du dossier personnel, ce qui la contient ou ce qu'elle contient, ni un dossier dont le chemin réel passe par un nom de corbeille de volume (`.Trash…`, `$RECYCLE.BIN`), où aucun parcours du moteur n'entre depuis au-dessus (à l'ajout comme à l'analyse, testé). La corbeille freedesktop d'un volume n'est vidée que par sa propre ligne, ou par celle de la corbeille personnelle quand un lien y mène.
7. Un outil d'`okapi-tools` qui retire un fichier de l'utilisateur le met à la corbeille, jamais ne le supprime ; il revérifie juste avant que c'est le fichier de l'analyse (identité, date de changement d'inode), rejoint depuis `/` sans lien ; un doublon ne part que si une autre copie de son groupe, non demandée, à l'utilisateur, hors d'une corbeille (freedesktop ou `$RECYCLE.BIN`) et sûre (pas un alias FUSE, réseau ou empilé, ni sur FAT, où une date remise en arrière cache une écriture), est toujours là et inchangée (taille, date de modification et propriétaire compris) ; un doublon que l'analyse a trouvé dans un dossier de référence (choisi par l'utilisateur, porté par le rapport), ou que son chemin ou l'identité d'un de ses dossiers y place juste avant, ne part pas, quoi qu'on demande ; une référence n'assouplit aucune condition de la copie qui garde ; un reste d'appli ne part que si son appli est toujours absente (sources relues en entier : une source non lue le garde), si rien de ce que l'utilisateur exclut (relu) ne le touche, ne le contient ni ne s'y trouve, et si le dossier, rejoint depuis `/` sans lien, a la même identité et la même empreinte (entrées, inode, changement d'inode et taille de chacune) qu'à l'analyse ; un dossier de Téléchargements ne part que si rien de ce que l'utilisateur exclut (relu) ne le touche, ne le contient ni ne s'y trouve, et si, rejoint depuis `/` sans lien, il a la même identité et la même empreinte qu'à l'analyse. Une seule mise à la corbeille à la fois, tous outils confondus.

## Git

- Conventional Commits `type(scope): description`, en anglais (depuis le 2026-11-16, l'emporte sur la consigne globale), un commit par sujet.
- Jamais d'attribution à l'IA (ni Co-Authored-By, ni « Generated with »).
- Commit et push via la skill `socle:push-own`. Jamais `stash`, `reset`, `restore`, `checkout -- <fichier>`, `clean`, `add -A`, `commit -a`, `commit --amend` : d'autres sessions travaillent peut-être sur la même copie.
- Une entrée de `docs/TODO.md` livrée est supprimée dans le commit qui la livre.

## Flux

- Avant la spec ou le plan de tout chantier : regarder ce qui existe en ligne (outils open source qui font la même chose, Kudu, leurs retours d'utilisateurs) et en tirer le meilleur. Le plan dit ce qui a été regardé, ce qu'on reprend et pourquoi.
- Un changement de contrat ou un sujet sensible : skill `socle:livrer` (plan, revue du plan proportionnée au risque, code, revue).
- Clôture d'une feature : skill `socle:review-and-fix`.
- Une correction de Franck ou un piège découvert : skill `socle:lessons`.

## Carte des docs

| Quand | Lire |
|---|---|
| avant de toucher un invariant | `docs/regles/INVARIANTS.md` |
| avant de toucher le scan | `docs/designs/TODO-3.md` |
| avant de toucher le nettoyage | `docs/designs/TODO-4.md` |
| avant de rouvrir un choix | `docs/TODO.md` § Décisions actées |
| avant de toucher l'interface | `docs/design/maquette/project/` (jetons : `okapi.css`, à refléter dans `crates/app/ui/theme.slint`), puis `docs/design/brief-claude-design.md` |
