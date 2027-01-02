# Banc d'essai en machine virtuelle

Des VM jetables (QEMU + KVM, sans sudo sur l'hôte) où Okapi tourne comme chez un utilisateur : session GNOME, Plasma ou Cinnamon, pkexec et polkit, PackageKit, snapd, flatpak, Docker, Orca, deux comptes humains. Cinq systèmes, nommés par `--system` : `ubuntu-26.04` (par défaut), `ubuntu-24.04` et `debian-13` (sans snapd) sous GNOME, `kubuntu-26.04` sous KDE Plasma, ces quatre-là sous Wayland, et `mint-27` (Linux Mint, sans snapd) sous Cinnamon et X11. Claude les pilote seul : commandes par SSH, interface par le bus d'accessibilité (AT-SPI, qu'AccessKit remplit pour Slint), écrans par la QMP de QEMU. Jusqu'à trois tournent en même temps, une par emplacement.

## Mise en route (une fois)

```bash
tools/vm/okapi-vm fetch
```

```bash
tools/vm/okapi-vm prepare
```

`fetch` télécharge l'image cloud (moins de 1 Go ; l'ISO de Mint, 3,3 Go) et vérifie sa somme. Les deux commandes prennent `--system <nom>` pour un autre système, qui a sa propre image de base ; un système de plus s'ajoute à `SYSTEMS` (`okapivm/config.py`), avec son bureau et ce qui lui manque (`lacks` : les scénarios qui portent un de ces tags n'y sont pas joués, et `run` les nomme). `prepare` en fait l'image de base par cloud-init (quelques minutes, environ 2 Go tirés par la VM) : le bureau minimal en connexion automatique de `tester`, accessibilité active, ni veille, ni verrouillage, ni bannière de notification, timers d'apt coupés. Elle porte aussi ce dont les scénarios ont besoin sans réseau : wl-clipboard (xclip sous X11), auditd, bindfs, dosfstools, exfatprogs, dpkg-dev et apt-utils, gnupg, le serveur NFS, libpam-tmpdir (installé mais coupé), et côté Flathub l'appli `io.mpv.Mpv` avec son runtime plus un second `org.freedesktop.Platform` que rien n'utilise. `prepare --force` la refait (refusé tant qu'un emplacement sert) ; ce qu'on y ajoute va dans `guest/provision.sh`. Les comptes et leurs mots de passe de test sont dans `test-accounts.env` : `tester` (administrateur, celui de la session) et `autre` (sans droits). Tout ce qui est lourd vit dans `~/.cache/okapi-vm/` (`OKAPI_VM_HOME` pour ailleurs), jamais dans le dépôt.

Linux Mint ne publie pas d'image cloud, seulement des ISO live (`is_live` dans `SYSTEMS`) : `prepare --system mint-27` (environ sept minutes) l'installe d'abord, sans personne au clavier et sans sudo, dans la VM elle-même. `okapivm/live.py` démarre la session live par son noyau, tiré de l'ISO par `7z` (paquet `7zip`), avec une ligne de commande qui lance `guest/mint_install.py` au lieu du bureau (`systemd.run=`). Ce script appelle le moteur de l'installeur de Mint, `live-installer`, avec les réponses que sa fenêtre aurait recueillies : le système est donc celui de l'installeur (le manifeste de l'ISO, moins ses paquets de session live, plus le français et GRUB signé), et pas une Ubuntu déguisée. Il ajoute le second compte, la clé du banc et un service qui joue `provision.sh` au premier démarrage, avant l'écran de connexion, puis s'efface. Les deux consoles sont gardées : `install-mint-27-serial.log` et `prepare-mint-27-serial.log`.

Pour la couverture, une fois aussi (sans sudo : `llvm-tools` de rustup et `rustfilt`) :

```bash
tools/vm/install-coverage-tools.sh
```

Un bureau est une classe d'`okapivm/desktop.py` (`GNOME`, `PLASMA`, `CINNAMON`) : son gestionnaire de connexion, l'application qui dit sur AT-SPI qu'il est prêt, celle qui demande le mot de passe de polkit, ce qu'une session ouverte demande encore, les variables qui mènent à son écran (`display` : `WAYLAND_DISPLAY` ou `DISPLAY`), la commande qui lit le presse-papiers (`paste`, derrière `bench.clipboard()`), la place d'une fenêtre à l'écran, son gestionnaire de fichiers (`file_manager`), le début de ses schémas GSettings (`settings` : `org.gnome.desktop` ou `org.cinnamon.desktop`) et le nom du scope où il lance une appli (`scope_unit`). Un scénario les prend par `bench.desktop`, sans jamais demander quel bureau c'est. Ses paquets et ses réglages dans la machine sont dans `guest/provision.sh`. Un bureau de plus s'ajoute à ces deux endroits, et nulle part ailleurs.

## Lancer des scénarios

```bash
tools/vm/okapi-vm run cleaner_admin
```

```bash
tools/vm/okapi-vm run 'cleaner_*' --tag admin
```

`run` prend des noms ou des motifs du shell (entre apostrophes, sinon bash les développe), et `--tag` (répétable) ne garde que les scénarios qui portent tous ces tags ; sans nom ni tag, il les passe tous. Un motif qui ne nomme aucun scénario est une erreur. `okapi-vm list` affiche chaque scénario avec ses tags et sa docstring. `--repeat N` passe la sélection N fois de suite (chaque passage sur une VM neuve), pour traquer un échec au hasard des délais.

Chaque scénario démarre sur une surcouche neuve de l'image de base, avec l'Okapi de cette copie (compilé sur l'hôte en debug une fois pour la série, copié à part pour qu'un autre build n'y touche pas, installé dans la VM aux chemins du paquet), puis la surcouche est jetée : rien ne passe d'un essai à l'autre. `--keep` laisse la dernière VM allumée.

`run` et `start` prennent aussi `--deb <paquet>` : la VM installe ce paquet par apt au lieu du build de l'hôte, et les scénarios s'y jouent tels quels (sur 24.04, seuls `package_install`, qui rejoue `cleaner_admin`, et `package_automatic` ont été essayés). Ubuntu 24.04 et Debian 13 l'exigent, parce que le build de l'hôte demande une glibc plus récente. Les scénarios du tag `package` ne se jouent qu'avec lui :

```bash
tools/vm/okapi-vm run --system ubuntu-24.04 --deb target/deb/okapi_0.1.0_amd64.deb package_install
```

Ce qui reste sur l'hôte, dans `~/.cache/okapi-vm/runs/<date>-<emplacement>-<scénario>/` :

- `steps.log` : chaque étape, horodatée ;
- `NN-<étape>.png` : les captures, dans l'ordre ;
- `okapi-state/` : le `~/.local/state/okapi/` de `tester` (journaux de l'interface et du helper, historique) ;
- `journal.txt` : le journal systemd du démarrage (polkit, pkexec, démons) ;
- à l'échec : `NN-echec.png`, `tree.txt` (l'arbre d'accessibilité à ce moment), `error.txt` pour une exception imprévue ;
- `result.json`.

## Emplacements

Un emplacement (1 à 3) porte une VM : son dossier `~/.cache/okapi-vm/slots/<N>/` (surcouche, QMP, journal série, binaires installés) et son port SSH fixe, `52200 + N`. L'image de base et la clé sont communes. `run` et `start` prennent le premier emplacement libre, ou celui de `--slot N` (à défaut, `OKAPI_VM_SLOT`), et refusent net quand il n'y en a plus : trois VM à 4 Go, c'est ce que l'hôte (30 Go) tient à côté des builds cargo. Un emplacement est occupé tant qu'un `run` le tient (verrou sur `slots/<N>/lock`, relâché quand le processus finit, même tué) ou que sa VM tourne (laissée par `start` ou `--keep`).

`ssh`, `ui`, `shot` et `stop` visent la seule VM allumée, ou celle de `--slot N` quand il y en a plusieurs. `stop` refuse de jeter la VM d'un `run` en cours.

## Couverture

```bash
tools/vm/okapi-vm run --coverage cleaner_admin
```

```bash
tools/vm/okapi-vm coverage report
```

`--coverage` compile une version instrumentée (`-C instrument-coverage`, dans `target/coverage/` pour ne pas invalider le build normal), garde ses binaires dans `~/.cache/okapi-vm/coverage/builds/<empreinte>/`, et à la fin de chaque scénario rapatrie tous les profils `.profraw` de la VM à côté. `coverage report` les fusionne tous et écrit, dans `~/.cache/okapi-vm/coverage/report/` : `files.txt` (par fichier), `functions.txt` (par fonction) et `html/index.html`. Le rapport se fait contre le build instrumenté le plus récent : une fonction inchangée depuis un build plus ancien garde ses comptes, une fonction modifiée ne compte que les runs du nouveau code. `coverage reset` repart de zéro.

Ce qui est mesuré : l'interface, le CLI lancé par `common.cli` et le helper lancé par pkexec. Un `okapi` lancé à la main par `bench.user(...)` écrit aussi son profil (dans le dossier courant, retrouvé quand même), mais au milieu des fichiers de l'utilisateur : passer par `common.cli`.

## Explorer à la main

```bash
tools/vm/okapi-vm start
```

Puis `okapi-vm ui -- tree` (l'arbre de la fenêtre d'Okapi), `okapi-vm ui -- click --name Analyser --role button`, `okapi-vm ui -- wait --pattern '^Nettoyage' --timeout 120`, `okapi-vm ui -- applications`, `okapi-vm shot /chemin/ecran.png`, `okapi-vm ssh -- <commande>` (en `tester`, `--root` pour root), et `okapi-vm stop` pour tout jeter. Le pilote (`guest/atspi_driver.py`) attend dans la VM : un `click` attend que le nœud s'affiche, refuse un nœud désactivé et demande `--index` quand plusieurs correspondent.

## La machine Windows

Un Windows 11 jetable, à part des emplacements d'Ubuntu (port SSH 52200), sans scénario pour l'instant : Okapi n'a pas encore de version Windows. Il faut `swtpm` (le TPM 2.0 que Windows 11 exige) et l'ISO d'évaluation de Windows 11 Entreprise, en français, téléchargée chez Microsoft.

```bash
tools/vm/okapi-vm windows prepare --iso <fichier>
```

`prepare` installe Windows sans personne au clavier (`guest/windows/autounattend.xml`), puis règle la machine à la première session (`guest/windows/provision.ps1`) : serveur OpenSSH (tiré du réseau), ni veille ni mise à jour automatique, les deux comptes de `test-accounts.env`, évaluation activée en ligne. Compter une vingtaine de minutes et 12 Go. L'évaluation dure 90 jours à partir de là : `--force` refait l'image. L'image est `~/.cache/okapi-vm/windows/base.qcow2` ; `windows` peut être un lien vers un autre disque, mais pas `slots/` : AppArmor ne laisse `swtpm` écrire que sous le dossier personnel.

Ensuite, `okapi-vm windows start`, `windows ssh -- <commande PowerShell>` (en administrateur), `windows shot /chemin/ecran.png` et `windows stop`, qui jette tout.

## Écrire un scénario

Un fichier `scenarios/<nom>.py` (le nom est celui de `run`), dont la première ligne de docstring dit ce qu'il essaie, une ligne `TAGS = [...]` (le domaine, `admin` s'il passe par le helper...) et une fonction `run(bench)`. `scenarios/cleaner_admin.py` sert de modèle. Chaque scénario part d'une VM neuve : il pose lui-même tout ce dont il a besoin.

`bench` offre :

- `bench.ui.click(nom, role=..., pattern=..., index=...)`, `bench.ui.wait(nom, role=..., state=..., gone=..., timeout=...)`, `bench.ui.find(...)`, `bench.ui.tree()` : les noms sont les textes accessibles affichés, en français (la VM est en `fr_FR`), les rôles ceux d'AT-SPI (`button`, `check-box`, `label`, `frame`, `text`...) ;
- `bench.ui.node(...)` : un nœud, avec ses états, sa description, sa valeur, son texte et sa place dans sa fenêtre (`extents`, `[x, y, largeur, hauteur]`) ; `bench.ui.center(nœud)` : le pixel de l'écran au milieu de ce nœud ; `bench.ui.set_text(..., text="...")` remplace le contenu d'un champ au clavier et attend que le champ le lise ;
- `bench.ui.reveal(nom, role=..., within="Éléments trouvés")` : une liste virtualisée ne montre à AT-SPI que ses lignes visibles ; remonte la liste nommée `within` puis la fait défiler à la molette jusqu'à ce que le nœud paraisse ; `bench.scroll_at(x, y, crans)` : la molette à un pixel de l'écran (vers le haut si négatif) ;
- `bench.shell` : la même chose dans l'arbre de l'application qui demande le mot de passe de polkit (GNOME Shell, Cinnamon, ou l'agent de KDE) ;
- `bench.key("Escape", "Ctrl+a", "Alt+F4")` : des touches au clavier de la VM (noms dans `KEY_QCODES` de `bench.py`, ou une lettre) ; `bench.type_text("Texte 2.0")` tape du texte là où est le focus (lettres et chiffres ASCII, et la ponctuation de `AZERTY_CHARACTERS`) ; `bench.click_at(x, y)` : un clic de souris à un pixel de l'écran ;
- `bench.screenshot("etape")` ;
- `bench.user("commande")` (en `tester`), `bench.other("commande")` (en `autre`), `bench.root("commande")`, `bench.run_as(compte, "commande")` : la sortie, et un code non nul fait échouer ; `bench.execute(compte, "commande")` rend un `Outcome` (`code`, `stdout`, `stderr` à part) quel que soit le code ;
- `bench.set_elevation(Elevation.WITHOUT_PASSWORD | REFUSED | PASSWORD)` : une règle polkit propre à la VM dit ce que pkexec répond au helper (`PASSWORD` : la fenêtre du bureau, à remplir ou annuler par `bench.shell`) ; `bench.allow_elevation_without_password()` en est le raccourci ; `bench.elevation_by_policy()` retire cette règle : la politique d'Okapi répond seule (`auth_admin_keep`, mot de passe demandé une fois puis gardé quelques minutes) ;
- `bench.advance_clock(secondes)` : avance l'horloge de la VM (NTP coupé), ce qui vieillit d'un coup tout ce qui existe ;
- `bench.launch_app(environnement, window=...)` : l'interface avec des variables en plus (`LANG`, `TMPDIR`...), sans attendre sa fenêtre si `window=False` ; `bench.app_exit_code()` attend qu'elle se termine seule et rend son code ; `bench.stop_app()` ;
- `bench.restart_session()` : redémarre gdm ou sddm, qui ferme la session de `tester` et le reconnecte ; ce qui ne vaut qu'à l'ouverture de session (un groupe, un module PAM) s'applique ; `manager=True` arrête aussi le systemd de `tester`, qui sinon survit (la connexion SSH du banc le retient) avec les unités déjà chargées ;
- `bench.check(condition, "ce qui doit être vrai")`, `bench.log("...")`.

Et `okapivm.common`, pour ce qui revient partout :

- `Files(compte, chemins, size=...)` : des fichiers d'un compte (`bench.accounts.admin.name`, `bench.accounts.other.name` ou `common.ROOT`), chemins absolus ou en `~/` ;
- `plant(bench, *fichiers, age_seconds=...)` : les écrit (dossiers créés, contenu aléatoire, au compte qui les possède), puis avance l'horloge pour les vieillir ;
- `present(bench, fichiers)`, `check_gone(bench, *fichiers)`, `check_kept(bench, *fichiers)` ;
- `open_screen(bench, "Doublons")` : va sur une page de la barre latérale, en ouvrant son groupe s'il est fermé, et attend qu'elle soit la page affichée ;
- `read_store(bench, "settings.json", compte)`, `write_store(bench, nom, valeur, compte)`, `store_path(nom)` : les fichiers du magasin d'Okapi (`STORE_FILES` dit où vit chacun ; `history.jsonl` en liste de lignes), `None` quand il n'existe pas ; `last_receipt(bench, compte=...)` : la dernière entrée de l'historique ; `last_deletions(bench, compte=...)` : le journal des suppressions du dernier nettoyage (`path`, `result`, `reason` de chaque entrée), écrit quand `deletionLog` est allumé ; `write_settings(bench, {"minAgeMinutes": 120, ...})` : les réglages remplacés, au format que lit cet Okapi ;
- `expand_home(bench, "~/x", compte)` : le chemin absolu (une exclusion ou un dossier à nettoyer des réglages, le chemin d'une remarque) ; `journal(bench, "okapi-app.log", compte)` (et `journal_text`, le texte brut) : les événements JSON du journal d'un binaire, lignes DEBUG comprises ; celui de l'interface reçoit aussi les traces du helper ; `traced(bench, message, since=N)` : les champs des événements de l'interface qui portent ce message, les N premiers événements du journal laissés de côté ;
- `cli(bench, "--clean", account=..., environment={...})` (un `Outcome` ; `environment` ajoute des variables, `HOME`, `TMPDIR`...) et `cli_json(bench, ..., code=0)` (le document de `--json`) : le CLI dans la VM, mesuré quand la couverture l'est ;
- `helper(bench, requête, account=ROOT)` (un `Outcome`) : une ligne de requête (texte ou dict) écrite au helper installé, son entrée tenue ouverte jusqu'à sa fin (la fin de l'entrée l'annule) ; `helper_answer(outcome)` : sa réponse JSON ;
- `write_user_dirs(bench, {"DOCUMENTS": "$HOME/Documents", "MUSIC": "/media/cle"})` : les dossiers personnels qu'Okapi propose (lus à son démarrage) ; `trashed(bench)` : la corbeille selon `gio trash --list`, chemin d'origine vers nom `trash:///` ;
- `has_snapd(bench)` : si le système a snapd, pour sauter la partie snap d'un scénario ; `provide(bench, "docker", "docker-cli")` : un programme que le système n'a pas d'office, tiré de son archive (réseau) ; `open_crash_folder(bench)` : `/var/crash` ouvert à tous, absent de Debian ;
- `enable_pam_tmpdir(bench)` : allume pam_tmpdir et refait la session, `TMPDIR` devient `/tmp/user/<uid>` ;
- `mount_fat(bench, point)`, `mount_disk(bench, point, filesystem="btrfs")` (ext4 par défaut), `mount_image(bench, point, option, made_for=autre_point)` (l'image d'un de ces disques, démonté depuis, remontée là ou à la place d'un autre), `bind_mount(bench, source, point, fuse=...)` (noyau, ou bindfs par FUSE), `unmount(bench, point)` ;
- `Package(nom, version, application=..., program=..., hidden_launchers=(...), fields=(("Depends", "x"), ...), scripts=(("prerm", "#!/bin/sh..."), ...), payload=octets)`, `build_deb(bench, paquet)`, `install_deb(bench, *paquets)` (une seule transaction : l'un peut dépendre de l'autre), `deb_installed(bench, nom)`, `deb_version(bench, nom)`, `deb_status(bench, nom)` (l'état que dit dpkg, `install ok half-configured`...), `hold_lock(bench, chemin, unité, secondes)` (le verrou d'apt ou de dpkg, tenu) : des paquets Debian faits dans la VM (un programme qui attend, un lanceur, des lanceurs cachés comme le second de Chromium, des champs de contrôle en plus : dépendance, `Conflicts`, `Section: metapackages`, `Priority: required` ; `scripts` : ceux que lance dpkg ; `files=((chemin, texte), ...)` : des fichiers de plus ; `conffile=True` : des réglages dans `/etc`, que dpkg garde après un `dpkg --remove` ; `payload` : autant d'octets aléatoires non compressés, à télécharger et à déballer) ;
- `publish_apt_repository(bench, *paquets, suite="okapi-vm", signed=True)` : une suite d'un dépôt APT local (`copy:`, ses paquets seuls, republiée à neuf), qu'APT et PackageKit voient ; signée par une clé de la VM, ou non signée (`allow-insecure`, paquets non sûrs) ; une suite `<x>-security` (`APT_SECURITY_SUITE`) donne des mises à jour de sécurité ; `set_ubuntu_sources_aside(bench)` : les dépôts d'Ubuntu sortis des sources, seules les suites du banc proposent des mises à jour ; `hide_packagekit(bench)` : PackageKit arrêté et introuvable sur le bus ; `stall_apt_downloads(bench)` : la suite du banc servie en HTTP par un serveur qui envoie chaque `.deb` sauf son dernier octet puis attend (un téléchargement suspendu), jusqu'à ce qu'on la republie ;
- `Snap(nom, version, application=..., program=...)`, `build_snap(bench, snap)`, `install_snap(bench, snap)` (chaque installation est une révision locale de plus, `x1`, `x2`...), `snap_installed(bench, nom)` : un snap strict fait par `snap pack` et installé `--dangerous`, sans la boutique, sur une base vide du banc (`okapi-vm-base`, posée au premier snap) ; `pack_snap` pour un `snap.yaml` à soi ; `snapd_get(bench, "/v2/...")` : le `result` que rend l'API de snapd ;
- `Runtime(id, branch)`, `install_runtime(bench, runtime, user=..., pinned=...)` : un environnement flatpak fait dans la VM, sans Flathub, qu'aucune appli n'utilise ; `flatpak install` l'épingle, et un épinglé n'est jamais inutilisé : l'épingle est ôtée sauf avec `pinned=True` ;
- `bench.set_elevation(réponse, config.UNINSTALL_ACTIONS)` : la même règle polkit pour les désinstallations (PackageKit, snapd, flatpak) au lieu de l'action du helper ; `config.UPDATE_ACTIONS` pour les mises à jour (PackageKit et snapd) ;
- `bench.desktop.scope_unit(id_du_lanceur, number=N)` (le nom d'un scope comme le bureau nomme les siens), `scope_unit(id_du_lanceur, kind=FLATPAK_SCOPE | OWN_SCOPE, number=N)` (comme flatpak ou Chromium nomment les leurs), `open_in_scope(bench, scope, commande, environment)`, `scope_running(bench, scope)` : une appli lancée dans un scope systemd de la session ;
- `watch_bus(bench, règle, system=...)` puis `bus_calls(bench, system=...)` (des `BusCall` : expéditeur, interface, méthode, arguments) : dbus-monitor écoute le bus de la session ou du système dès l'appel ; `bus_names(bench, app_pid(bench))` : les noms uniques de l'interface sur le bus (sans processus, ceux de tous), pour reconnaître les appels d'Okapi ;
- `open_fake_browser(bench, firefox_profile=..., chromium_profile=...)`, `close_fake_browser(bench)` : un processus qui tient un profil comme un navigateur ouvert (`.parentlock` verrouillé, le nom sous Linux, visible dans `/proc/locks` ; `SingletonLock` qui le nomme) ; `stubborn=True`, il ignore SIGTERM (et `close_fake_browser` le tue par SIGKILL).
- `bench.machine.plug_key(nom, octets)` : branche une clé USB vide et rend son `/dev/disk/by-id/...` (sans `octets`, la clé de ce nom arrachée plus tôt, avec ce qu'elle porte) ; `bench.machine.pull_key(nom)` : l'arrache d'un coup, ce que la VM n'y avait pas encore écrit est perdu.

Et `okapivm.disk_health`, pour la santé des disques. La machine a trois disques : le principal, virtio, qui ne donne pas son état, un SATA (`config.SATA_MODEL`) et un NVMe (`config.NVME_MODEL`), sains et vides :

- `wait_said(bench, modèle, FINE | WATCH | FAILING | UNKNOWN)` : attend l'état d'un disque sur l'écran et rend sa carte entière ; `reopen(bench)` : l'écran rouvert, donc relu ; `alert(modèle)` : le bandeau de l'Accueil ;
- `read_sata_as_a_desktop(bench)` : à appeler avant `simulate_sata`, l'image de serveur du banc cachant à udisks2 le SMART d'un disque SATA ;
- `simulate_sata(bench, healthy=..., reallocated=..., pending=...)` : udisks2 lit ce relevé à la place du disque SATA ; `warn_of_nvme(bench, SPARE | TEMPERATURE)` : l'avertissement du disque NVMe, posé dans QEMU puis lu par udisks2.

Et `okapivm.cleaner`, pour la page Nettoyeur (ses textes et les noms des groupes, `CRASH_REPORTS`, `JOURNAL_LOGS`... y sont des constantes) :

- `open_page`, `choose(bench, "Jeux")` (les autres cartes décochées), `is_checked` et `set_checked`, `fold(bench, "Système", folded=...)` (la liste des résultats ne montre que les lignes à l'écran), `show(bench, "Navigateurs", "Chrome")` (cette catégorie seule dépliée, avec ces navigateurs) ;
- `analyze` (rend le titre de fin) ; `scan(bench)` : l'interface lancée, la page ouverte, une analyse qui doit finir sur « Résultats » ;
- `obtain_rights(bench)` (jusqu'à « Droits obtenus »), `row(bench, groupe)` (la case d'un groupe, la liste défilée jusqu'à elle), `rows(bench)` (toutes les cases, la liste parcourue de haut en bas), `check_groups(bench, cleaner.CRASH_REPORTS, ...)` (ces groupes cochés, ceux de root sont proposés décochés), `press_for(bench, cleaner.WHAT_GOES, groupe)` (le bouton d'un groupe que sa description nomme, la liste défilée jusqu'à lui : `SAFE` ou `WHAT_GOES` déplient ce que disent ses règles, `COPY` met la commande d'une maintenance à faire soi-même dans le presse-papiers) ;
- `confirm` (la confirmation acceptée, sans attendre la fin) et `clean(bench, recorded=...)` (jusqu'à « Nettoyage terminé », puis le reçu enregistré dans l'historique, sauf `recorded=False`) ;
- `last_scan(bench)` : les champs de la trace « scan finished » (`entries`, `bytes`, `issues`), écrite aussi pour une analyse partielle, quand `last-analysis.json` ne l'est que pour une analyse d'au moins les catégories par défaut.

Et `okapivm.apps`, pour la page Applications (ses textes, boutons et titres d'étapes y sont des constantes) :

- `open_page`, `wait_read`, `refresh`, `rows`, `choose_source`, `search`, `open_detail(bench, nom, source, query=...)` (`query` : ce qui se tape dans la recherche, en ASCII, quand le nom a un accent), `labels` ;
- `ask_uninstall(bench, nom, source, query=..., step=...)`, `wait_step`, `confirm(bench, bouton)` (le bouton de la modale, pas celui du détail), `uninstall(...)` et `wait_done` (jusqu'au bandeau « {} désinstallée ») ;
- `last_uninstall(bench)` : la dernière ligne `uninstall` de l'historique ; `uninstalls(bench)` : toutes ;
- pour l'onglet « Anciennes versions » : `checked_rows(bench)`, `ask_retire(bench, titre)` (« Retirer la sélection », jusqu'à la modale de ce titre ; rend ses lignes), `confirm_retire(bench)` (jusqu'à la liste relue), `dismiss(bench, titre, bouton)` ; `watch_packagekit(bench)` puis `asked_of_packagekit(bench)` et `removals(bench, FOR_REAL | SIMULATED)` ; `mark_automatic(bench, *noms)`, `simulated_autoremove(bench)` ; `fill_boot(bench, octets)` : `/boot` rempli, sauf ces octets-là que root peut encore écrire ;
- `open_tab(bench, LEFTOVERS_TAB, LEFTOVERS_SHOWN)` ou `(bench, OLD_VERSIONS_TAB, OLD_VERSIONS_SHOWN)` (la page ouverte sur un de ses onglets, sa recherche finie), `look_again(bench, ..._SHOWN)` (« Actualiser », jusqu'à la nouvelle recherche ; elle attend tant qu'une case est cochée), `leftover(bench, "~/snap/x")`, `check_leftovers`, `trash_leftovers(bench)` (le sort de chaque dossier coché, `TRASHED` ou la raison qui l'a gardé).

`scenarios/_admin.py` garde ce qui n'est qu'aux scénarios des droits : le bandeau des droits (`banner`, `wait_banner`, `waiting`) et l'âge qui dépasse le plancher du helper (`AGING_SECONDS`).

`scenarios/_kernels.py` monte de vrais noyaux, tirés de l'archive du système (réseau) : deux plus anciens que celui en cours, et une mise à jour qu'un `/boot` plein interrompt.

`scenarios/bench_system.py` et `scenarios/bench_interface.py` (tag `bench`) essaient chacune de ces primitives : à relancer quand on touche au banc.

Un échec est une `ScenarioFailure` (ce que lèvent `check` et les attentes du pilote) : le scénario s'arrête, la capture et l'arbre du moment sont gardés. Pour trouver les noms, `okapi-vm start` puis `okapi-vm ui -- tree`.

## Pièges

- L'âge minimal se mesure sur la date de changement d'inode, que `touch -d` ne recule pas : un fichier posé par un scénario est neuf. Et le helper refuse tout âge minimal sous une heure (`HELPER_MIN_AGE_FLOOR`), quels que soient les réglages : pour les cibles administrateur, avancer l'horloge est le seul moyen.
- L'interface ignore exprès un clic qui suit un changement d'écran de moins de `SECOND_CLICK` (le second clic d'un double clic, `crates/app/src/cleaner.rs`) : un pilote qui clique dès qu'un nœud apparaît perd ce clic, au hasard des délais (vu sur une case cochée 383 ms après « Droits obtenus »). `bench.ui.click` laisse donc le nœud en place `SECOND_CLICK` plus 200 ms avant de cliquer (valeur lue dans le source, jamais recopiée), et une case qui ne change pas d'état après son action fait échouer le clic. `okapi-vm ui -- click` à la main ne patiente pas, sauf `--settle`.
- Le pilote relit un nœud dès qu'il le trouve : une page remplacée pendant la lecture fait relire l'arbre, pas échouer.
- AccessKit ne s'inscrit sur AT-SPI que si `org.a11y.Status.IsEnabled` est vrai (la clé dconf `toolkit-accessibility`), quand GTK et GNOME Shell s'inscrivent toujours : la clé à faux, Okapi seul manque, sans erreur nulle part (« no node with role='frame' »). gnome-settings-daemon la remet à faux quand il croit à un changement des réglages d'accessibilité, ce qu'une écriture dconf pendant son démarrage suffit à provoquer : l'image de base la verrouille (`DCONF_LOCKS`, `prepare.py`). Une image préparée avant ce verrou se refait par `okapi-vm prepare --force`.
- Okapi est lancé par `systemd-run --user`, comme GNOME lance une appli : il n'appartient pas à la session SSH, et pkexec juge la session graphique.
- L'interface s'arrête sur SIGTERM, qui saute l'écriture du profil à la sortie : la couverture tourne en mode continu (`%c` dans `LLVM_PROFILE_FILE`), qui sous Linux exige `-C llvm-args=-runtime-counter-relocation`. Sans lui, le profil d'un processus tué est vide.
- pkexec vide l'environnement : le helper ne voit pas `LLVM_PROFILE_FILE` et écrit `default_<signature>_<pid>.profraw` dans son dossier courant. Le banc cherche les profils dans toute la VM plutôt que de l'élever autrement.
- Les noms de fonctions Rust sont manglés (v0) : sans `rustfilt`, `functions.txt` est illisible.
- Le rapport HTML lit les sources à leur chemin de compilation : un worktree supprimé depuis ne s'affiche plus.
- La VM a un clavier AZERTY : `bench.key` et `type_text` envoient des codes de touche physiques (qcodes), traduits (`a` est la touche `q` du QWERTY, les chiffres demandent Maj). QEMU répond avant que les touches soient tapées : relire ce qu'elles ont fait en l'attendant, comme `set_text`.
- AccessKit dit `enabled sensitive` de tout bouton, même désactivé (seuls les rôles qui ont une lecture seule, comme les cases, la perdent) : un bouton désactivé se prouve en cliquant dessus et en constatant que rien ne se passe.
- Une case à trois états (une catégorie des résultats) ne dit « partielle » que dans sa description : `bench.ui.click` attend donc que l'état coché ou la description change.
- La corbeille demande ses 30 jours deux fois : par la date du `.trashinfo`, et par la date de changement de l'entrée elle-même. Avancer l'horloge de plus de 30 jours.
- AccessKit n'offre pas l'interface EditableText à AT-SPI : un champ ne se remplit qu'au clavier, après un clic dedans.
- Wayland ne dit à personne où est une fenêtre : AT-SPI donne la place d'un nœud dans sa fenêtre, même demandée à l'écran. Sous GNOME, `ui.center` tient la fenêtre d'Okapi pour maximisée (ce que GNOME fait d'elle sur l'écran de 1280×800 de la VM), son contenu finissant au coin bas droit de l'écran ; GNOME Shell, lui, est l'écran. Sous Plasma, KWin dit la place d'une fenêtre sur le bus de la session : `Match` de `/WindowsRunner` trouve la fenêtre par son titre, `getWindowInfo` donne son cadre, barre de titre comprise. Sous X11, AT-SPI donne la vraie place : `on_screen`, à côté d'`extents`, dans ce que rend `ui.node` (sous Wayland, les deux se valent).
- Une modale d'Okapi est un cadre sans nom dans le cadre « Okapi » : `ui.center` cherche la fenêtre par son nom. Une boucle du pilote prend environ une seconde, plus que `SECOND_CLICK` : un geste plus rapide (le double clic de CLN-024) se joue en clics de souris.
- Les boutons de GNOME Shell (la fenêtre de mot de passe) n'ont pas d'action AT-SPI : `bench.click_at(*bench.shell.center(...))`. Les rôles sont ceux d'AT-SPI récent : `button`, plus `push-button`.
- `click_at` passe par une tablette virtuelle (`virtio-tablet-pci`) en coordonnées absolues : une souris relative tomberait n'importe où.
- gdm et sddm ne connectent `tester` automatiquement qu'à leur démarrage : après une simple déconnexion (`loginctl terminate-user`), ils attendent sur leur écran de connexion. D'où leur redémarrage.
- Les commandes du banc passent par une connexion SSH maîtresse ouverte au démarrage : son environnement ne voit pas un module PAM allumé depuis. Ce que l'interface reçoit se lit dans `systemctl --user show-environment`.
- Le `SingletonLock` de Chromium est un lien vers rien (`<hôte>-<pid>`) : `[ -e ]` le suit et ne trouve rien, `[ -L ]` le voit.
- `RUSTFLAGS` instrumente aussi les scripts de build et les macros procédurales, qui écriraient leurs profils dans la copie de travail : le build instrumenté les envoie dans `target/coverage/build-profiles/`.
- Un `SLINT_BACKEND` inconnu ne fait pas échouer l'interface (Slint prend son défaut) ; sans affichage (`WAYLAND_DISPLAY` et `DISPLAY` qui ne mènent nulle part), elle sort en 1.
- `flatpak remote-ls` ne montre que la branche courante de chaque runtime, et préfixe chaque ref de son genre (`runtime/...`) : les anciennes branches demandent `--all`.
- Okapi ne propose l'ancienne révision que d'un snap du store : celles d'un fichier (`x1`, `x2`) ne le sont jamais. Un scénario prend donc `hello` ou `test-snapd-tools` sur un canal plus ancien, puis les rafraîchit (réseau). `SNAPD_DEBUG=1` fait dire à snapd, dans son journal, chaque requête et l'uid qui l'a faite.
- Le GNOME de Debian ouvre la session sur sa vue d'ensemble, où une fenêtre n'est qu'une vignette qu'aucun clic n'atteint (celui d'Ubuntu ne le fait pas, par son dock) : `wait_for_desktop` la ferme par le bus de GNOME Shell (`OverviewActive`).
- L'image cloud de Debian n'a que la locale `C` et pas le paquet `locales` : cloud-init ne peut pas poser celle qu'on lui demande, `provision.sh` la fabrique. Sans elle, Okapi s'affiche en anglais et aucun scénario ne trouve ses boutons.
- Sur Debian, Logiciels (`gnome-software`, que `gnome-core` installe) rafraîchit les listes d'APT par PackageKit à l'ouverture de la session et tient leur verrou : `provision.sh` retire son démarrage automatique.
- Un fichier fait d'un trou (`truncate`) ne prend pas de place, et Okapi ne lit pas un groupe de doublons dont toutes les copies en prennent moins que la taille minimale : `fallocate` en remplit une.
- Un scénario joué avec `--deb` se joue contre ce paquet-là : un paquet plus vieux que la copie échoue sur tout ce qui a changé depuis (notices de `package_install`, boutons ajoutés). Comparer deux systèmes demande le même paquet, bâti de la copie.
- pkexec lancé par SSH n'a pas d'agent d'authentification : seul un refus ou un « sans mot de passe » de polkit y répond. La fenêtre de mot de passe ne s'ouvre que pour l'interface, lancée dans la session graphique.
- Sous Plasma, la fenêtre d'Okapi n'est pas maximisée : elle s'ouvre à 1280×708, barre de titre comprise, pour tenir au-dessus de la barre des tâches (48 px) sur un écran de 1366×768. Une fenêtre trop haute n'y est pas réduite, et AT-SPI y montre des nœuds qu'un clic de souris n'atteint pas (`bench.ui.click`, lui, passe par leur action).
- Les réglages de Plasma se posent dans `/etc/xdg`, qui passe avant ceux de Kubuntu (`/usr/share/kubuntu-default-settings/kf5-settings`, où le verrouillage est à 15 minutes), et par `kwriteconfig6` une fois les paquets installés : `/etc/xdg/plasmanotifyrc` est un conffile de `plasma-workspace`, sur lequel dpkg s'arrêterait s'il était écrit avant. Les notifications se taisent par « Ne pas déranger », daté de 2099.
- Kubuntu n'installe pas gvfs (le manifeste de son ISO non plus) : `gio trash --list` y échoue (`Operation not supported`), et les dossiers personnels d'une session française gardent leurs noms anglais (`Downloads`...), parce que leur traduction vient de `language-pack-gnome-fr`, qu'Ubuntu n'ajoute qu'avec gvfs.
- Plasma lance une appli dans un service (`app-<id>@<uuid>.service`), pas dans un scope comme GNOME (`app-gnome-<id>-<n>.scope`) : sous lui, `bench.desktop` garde le scope, le gestionnaire de fichiers et les réglages de GNOME, et les scénarios qui s'en servent n'y ont pas été joués.
- Cinnamon est deux fois sur le bus d'accessibilité, `cinnamon-launcher` puis `cinnamon` : le pilote prend d'abord l'application de ce nom exact, puis seulement celle dont le nom le contient.
- Cinnamon lance une appli dans `app-cinnamon-<id>-<pid>.scope`, sans échapper les tirets de l'identifiant (`gnome_start_systemd_scope` de cinnamon-desktop), quand GNOME les écrit `\x2d`.
- Sous Mint, le sélecteur de dossier est dessiné par `xdg-desktop-portal-gtk`, pas par Nemo (`portal_chooser` dans `SYSTEMS`) : un chemin tapé puis Entrée est pris d'un coup, comme sous Ubuntu 24.04.
- La fenêtre d'Okapi a 9 pixels de moins en hauteur sous Cinnamon que sous GNOME : la dernière ligne d'une liste peut montrer sa case sans ses boutons. `cleaner.press_for` défile jusqu'au bouton ; un clic par rang (`index=`) se trompe.
- Nemo ouvre une fenêtre à chaque disque monté, par-dessus Okapi, et prend ses clics : `automount-open` est coupé par dconf (`okapivm/prepare.py`). Une image de base faite avant ce réglage se refait par `prepare --system mint-27 --force`.
- L'installeur de Mint ne fait pas de partition `/boot` : les scénarios `boot-partition` n'y sont pas joués.
- Mint n'a pas de service qui date les listes d'APT (`update-notifier-common`, `apt_stamp=None` dans `SYSTEMS`) : ce sont les fichiers `*Release` de `/var/lib/apt/lists` qui disent leur date (`_updates.lists_date`). Son dépôt est décrit par un seul fichier, `official-package-repositories.sources`. `mintupdate` rafraîchit ces listes dix minutes après l'ouverture de la session : sa recherche est coupée par dconf (`refresh-schedule-enabled`), son icône reste dans la barre.
- Le moteur de `live-installer` n'est pas une interface publique : une réponse que sa fenêtre pose et que `mint_install.py` ne pose pas arrête l'installation sur une `AttributeError`, lisible dans la console (vu : `oem_config`). À la fin, la session live éjecte le disque : les erreurs de lecture de `sr0` qui suivent ne disent rien.
- Sur un système installé depuis moins d'une heure, `okapi --json` peut sortir en 5, « rien à nettoyer » : tout y est plus jeune que l'âge minimal.
