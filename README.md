<p align="center">
  <img src="crates/app/icons/icon.png" alt="Cryptonaute" width="112">
</p>

<h1 align="center">Cryptonaute</h1>

<p align="center">
  Client <a href="https://www.wireguard.com/">WireGuard</a> moderne écrit en Rust, pour <b>Windows</b>, <b>Linux</b> et <b>macOS</b>.<br>
  Après une installation unique, <b>aucun droit administrateur</b> n'est nécessaire pour gérer ses tunnels et s'y connecter.
</p>

---

## Sommaire

- [Fonctionnalités](#fonctionnalités)
- [Plateformes prises en charge](#plateformes-prises-en-charge)
- [Installation](#installation)
- [Utilisation](#utilisation)
- [Architecture](#architecture)
- [Sécurité](#sécurité)
- [Compiler depuis les sources](#compiler-depuis-les-sources)
- [Développement](#développement)
- [Structure du dépôt](#structure-du-dépôt)
- [Limites connues et pistes](#limites-connues-et-pistes)
- [Licences](#licences)

## Fonctionnalités

- **Sans droits administrateur au quotidien** : ajouter, modifier, supprimer des
  configurations, se connecter et se déconnecter se font avec un compte standard.
- **Import simple** : glisser-déposer d'un ou plusieurs fichiers `.conf`, sélection de
  fichier, ou création d'un tunnel avec génération d'une paire de clés.
- **Éditeur intégré** avec coloration syntaxique et validation en direct (adresses,
  clés, endpoint, avertissements sur les directives ignorées).
- **Interface native, moderne et animée** (Rust + [egui](https://github.com/emilk/egui),
  sans navigateur intégré ni JavaScript) : thème sombre « verre dépoli » dont les
  couleurs suivent l'état de connexion, bouton de connexion animé, graphique du trafic
  en temps réel, statistiques (octets reçus/envoyés, débits, dernière poignée de main,
  durée de connexion).
- **Icône dans la zone de notification** (ou la barre des menus sous macOS) : verte
  lorsqu'un tunnel est actif, menu pour (dé)connecter chaque tunnel en un clic.
- **Options** : affichage de l'icône de notification, lancement à l'ouverture de session,
  mises à jour automatiques, **Patch notes** (historique des versions).
- **Mises à jour** : les nouvelles versions publiées sur GitHub sont recherchées au
  démarrage puis plusieurs fois par jour, proposées dès leur sortie, puis installées en un clic après vérification de leur signature (voir [Mises à jour](#mises-à-jour)).
- **Plusieurs tunnels simultanés** : un tunnel complet (ex. une sortie aux États-Unis)
  et des tunnels partiels (ex. votre infrastructure) peuvent être actifs ensemble ; les
  réseaux des tunnels partiels restent prioritaires (voir [Tunnels simultanés](#tunnels-simultanés)).
- **Choix de l'interface réseau** par tunnel : toutes les interfaces (le système choisit)
  ou une interface précise, Ethernet ou Wi-Fi par exemple (voir [Interface réseau d'un tunnel](#interface-réseau-dun-tunnel)).
- **Routage par application** (onglet *Applications*) : chaque application, chaque
  profil de navigateur et sa navigation privée peuvent sortir par le tunnel ou
  l'interface réseau de votre choix, et un tunnel peut être réservé aux applications
  sans toucher au trafic du système (voir [Routage par application](#routage-par-application)).
- **Tunnel complet ou partiel**, DNS du tunnel, MTU, clé pré-partagée, keepalive.
- **Configurations protégées** dans le profil de l'utilisateur (voir [Sécurité](#sécurité)).

## Plateformes prises en charge

| | Windows 10 (2004+) / 11 | Linux | macOS 11+ |
|---|---|---|---|
| Moteur WireGuard | [WireGuardNT](https://git.zx2c4.com/wireguard-nt/about/) (pilote noyau officiel) | module noyau WireGuard, repli sur [boringtun](https://github.com/cloudflare/boringtun) | boringtun (espace utilisateur) |
| Service privilégié | service Windows (SYSTEM) | démon systemd (root) | LaunchDaemon (root) |
| Canal IPC | named pipe | socket Unix | socket Unix |
| Stockage des configurations | chiffrées avec DPAPI | fichiers privés (0600) | fichiers privés (0600) |
| Lancement au démarrage | registre `HKCU\…\Run` | `~/.config/autostart` (XDG) | `~/Library/LaunchAgents` |
| Installeur | `.exe` (NSIS) | `.deb`, `.rpm` | `.pkg` |

Sous Linux, le DNS du tunnel est configuré via **systemd-resolved** ou **resolvconf**,
et le tunnel complet utilise **nftables** (dépendance des paquets), comme `wg-quick`.

## Installation

L'installation est la **seule** étape qui demande des droits administrateur : elle
installe et démarre le service privilégié.

Les installeurs de chaque version sont disponibles sur la page
[Releases](https://github.com/W3liseth/Cryptonaute/releases/latest).

### Windows

Lancez `Cryptonaute_<version>_x64-setup.exe` et acceptez l'invite UAC. L'application est
installée pour tous les utilisateurs dans `C:\Program Files\Cryptonaute`, avec le service
« Cryptonaute VPN ». La désinstallation se fait depuis *Paramètres › Applications installées*.

### Linux (Debian, Ubuntu, Fedora, openSUSE…)

```bash
sudo apt install ./Cryptonaute_<version>_amd64.deb      # Debian, Ubuntu
sudo dnf install ./Cryptonaute-<version>-1.x86_64.rpm   # Fedora, RHEL
```

Le paquet installe l'application (`/usr/bin/cryptonaute`), le démon
(`/usr/bin/cryptonaute-service`) et active le service systemd `cryptonaute`.
Désinstallation : `sudo apt remove cryptonaute` ou `sudo dnf remove Cryptonaute`.

### macOS

Ouvrez `Cryptonaute_<version>_arm64.pkg`. Le paquet installe `Cryptonaute.app` dans
`/Applications` et le démon dans `/Library/PrivilegedHelperTools`, enregistré comme
LaunchDaemon. Désinstallation : `sudo sh Cryptonaute_<version>_macos-uninstall.sh`
(fourni avec le paquet dans la release, ou `uninstall.sh` après un build local).

> Les paquets ne sont pas signés : Windows SmartScreen et macOS Gatekeeper afficheront
> un avertissement. Voir [Limites connues](#limites-connues-et-pistes).

Dans tous les cas, les configurations des utilisateurs sont conservées à la désinstallation.

### Mise à jour depuis RustGuard

Cryptonaute s'appelait **RustGuard** jusqu'à la version 0.2.1. Installer Cryptonaute
par-dessus suffit, sans désinstaller l'ancienne version au préalable :

- **l'installeur** retire l'ancienne version et son service (installeur Windows,
  `Conflicts`/`Replaces` du `.deb`, `Obsoletes` du `.rpm`, pré-installation du `.pkg`) ;
- **l'application**, à son premier lancement, reprend les tunnels et les options de
  chaque utilisateur (dossier de données, configurations chiffrées DPAPI rechiffrées au
  nouveau format, lancement à l'ouverture de session).

## Utilisation

| Action | Comment |
|---|---|
| Importer une configuration | bouton *Importer*, `Ctrl+O` (`⌘O`), ou glisser-déposer de fichiers `.conf` |
| Créer un tunnel | *Nouveau* (`Ctrl+N`) : une paire de clés est générée, il reste à compléter le pair |
| Se connecter / se déconnecter | bouton central, `Entrée`, double-clic dans la liste, ou menu de l'icône de notification |
| Modifier / supprimer | boutons en haut à droite du tunnel, `Suppr` pour supprimer |
| Options | bouton ⚙ en bas de la barre latérale, `Ctrl+,` (`⌘,`), ou *Options…* dans le menu de l'icône |
| Onglets *Tunnels* / *Applications* | en haut de la fenêtre, `Ctrl+1` / `Ctrl+2` (`⌘1` / `⌘2`) |
| Créer une sortie (onglet *Applications*) | *Nouvelle sortie* (`Ctrl+N`), `Suppr` pour la supprimer |

Fermer la fenêtre la masque dans la zone de notification (si l'icône est activée) et
les tunnels restent actifs. **Quitter Cryptonaute déconnecte les tunnels** (menu de
l'icône › *Quitter et déconnecter*, ou fermeture de la fenêtre sans icône de
notification). Le service, lui, reste démarré : il est nécessaire pour se connecter
sans droits administrateur et ne fait rien tant qu'aucun tunnel n'est actif.

Si l'application s'arrête brutalement (plantage, fermeture de session), le service
déconnecte les tunnels au bout de 15 secondes, sauf si elle est relancée entre-temps.
Avec plusieurs sessions ouvertes sur le poste, les tunnels sont déconnectés quand la
dernière application est quittée.

### Tunnels simultanés

Plusieurs tunnels peuvent être actifs en même temps, chacun sur sa propre interface.
Le système choisit la route la plus précise : par exemple, avec

- « usa » : `AllowedIPs = 0.0.0.0/0, ::/0` (tunnel complet),
- « infra » : `AllowedIPs = 10.8.0.0/24, 192.168.10.0/24` (tunnel partiel),

le trafic vers `10.8.0.0/24` et `192.168.10.0/24` passe par « infra », et tout le reste
par « usa ». Le serveur d'« infra » est joint directement, sans transiter par « usa ».
L'interface indique, pour chaque tunnel, comment le trafic est réparti.

Règles appliquées par le service :

- **un seul tunnel complet à la fois** : en activer un second remplace le premier ;
- **pas de réseaux qui se chevauchent** entre deux tunnels (ni d'adresse commune) :
  l'activation est refusée avec un message indiquant le tunnel en conflit ;
- **8 tunnels actifs** au plus.

DNS : celui du tunnel complet répond à toutes les requêtes. Sous Linux avec
systemd-resolved, les domaines de recherche (`DNS = 10.8.0.1, infra.lan`) d'un tunnel
partiel sont résolus par ses propres serveurs. Sous Windows, le DNS du tunnel complet
est prioritaire ; sous macOS, où le DNS est global, c'est celui du tunnel complet, ou à
défaut celui du dernier tunnel activé.

### Interface réseau d'un tunnel

Dans l'en-tête d'un tunnel, à côté de *Tout le trafic* et du nombre de pairs, la puce
déroulante de l'interface réseau choisit l'interface par laquelle le tunnel joint ses
serveurs :

- **Toutes les interfaces** (par défaut) : le système choisit, comme avant, et change
  d'interface si celle-ci se déconnecte ;
- **une interface précise** (Ethernet, Wi-Fi, autre VPN…) : le service pose une route
  d'hôte vers chaque serveur du tunnel par cette interface (sa passerelle, ou
  directement si le serveur est sur son réseau), pour un tunnel complet comme partiel.
  Le serveur n'est alors **jamais** joint par une autre interface : si celle-ci se
  déconnecte (perte du Wi-Fi, câble débranché), le tunnel est suspendu au lieu de
  basculer, puis reprend seul à son retour, y compris sur un autre réseau.

Ce verrou repose sur :

| Système | Blocage des autres interfaces | Retour de l'interface |
|---|---|---|
| Windows | filtres du pare-feu Windows (WFP) sur l'adresse du serveur, retirés à la déconnexion ou à l'arrêt du service | route reposée dans les 2 s |
| Linux | route `blackhole` de métrique maximale vers le serveur, qui prend le relais de la route d'hôte | route reposée dans les 2 s |
| macOS | route d'hôte remplacée par une route `blackhole` par la surveillance (toutes les 2 s) | route reposée dans les 2 s |

Tout le trafic vers l'adresse du serveur est concerné, pas seulement celui de WireGuard.

Le choix est propre à chaque utilisateur et à chaque tunnel (il suit un renommage). Sur
un tunnel connecté, il s'applique aussitôt : le tunnel est reconnecté par la nouvelle
interface (si elle ne permet pas de joindre le serveur, il reste déconnecté avec un
message d'erreur). La liste ne propose que les interfaces actives qui
ont une route par défaut ; une interface choisie mais absente reste affichée comme
« indisponible ». Si elle ne permet pas de joindre le serveur, la connexion échoue avec
un message explicite plutôt que de passer par une autre interface. Un même serveur ne
peut pas être joint par deux interfaces différentes par deux tunnels actifs.

Les directives `PreUp`, `PostUp`, `PreDown`, `PostDown`, `Table`, `FwMark` et `SaveConfig`
sont ignorées (et signalées à l'import) ; voir [Sécurité](#sécurité).

### Routage par application

L'onglet *Applications* fait passer des applications précises par un tunnel ou par une
interface réseau (Ethernet, Wi-Fi…), quel que soit le routage du système. Exemple :
Brave (profil *Perso*) par le VPN des États-Unis, sa navigation privée par un autre
tunnel, et le profil *Travail* directement par la box.

**Sorties.** Une sortie est un proxy local (SOCKS5 et HTTP sur le même port) lié à
une interface : celle d'un tunnel Cryptonaute connecté, ou une interface du système.
Elle porte le nom de ce tunnel ou de cette interface (et le suit si le tunnel est
renommé). Son port est choisi automatiquement parmi les ports libres à partir de
41080, et change si un autre programme le prend ; la case *Port manuel* permet de le
fixer soi-même. Chaque connexion relayée est liée à cette
interface (`IP_UNICAST_IF` sous Windows, `SO_BINDTODEVICE` sous Linux, `IP_BOUND_IF`
sous macOS), puis vérifiée : si elle n'est pas partie par l'interface prévue, elle est
fermée. Une sortie dont l'interface est indisponible (tunnel déconnecté, câble
débranché) **refuse les connexions** : rien ne part jamais par une autre interface. Les
noms sont résolus par les serveurs DNS du tunnel, à travers lui (DNS du système pour une
interface). Les sorties tournent dans l'application, sans privilèges : elles s'arrêtent
quand on la quitte.

**Applications.** Dans une sortie, *Ajouter une application…* liste les applications
ouvertes (Windows : programmes ayant une fenêtre ; Linux : programmes de la session
graphique ; macOS : applications `.app` lancées) : cochez-en plusieurs pour les ajouter
ensemble. *Parcourir…* choisit d'autres programmes, plusieurs à la fois si besoin. Les
listes affichent l'icône de chaque application (Windows : icône de l'exécutable ;
Linux : icône de son lanceur `.desktop` ; macOS : icône du paquet `.app`). *Navigateurs détectés* propose chaque profil des navigateurs Chromium installés (Brave,
Chrome, Edge, Vivaldi, Chromium) ainsi que leur navigation privée. *Lancer* démarre
l'application à travers la sortie :

- navigateurs Chromium et applications Electron : options `--proxy-server` (SOCKS5,
  noms résolus par la sortie) et `--force-webrtc-ip-handling-policy=disable_non_proxied_udp` ;
- autres programmes : variables `HTTP_PROXY`, `HTTPS_PROXY` et `ALL_PROXY`, respectées
  par beaucoup d'outils et de bibliothèques, mais pas par toutes.

Une application déjà ouverte garde ses connexions : fermez-la avant de la lancer ici.
Les profils d'un navigateur partagent un même processus : si le navigateur est déjà
ouvert, une nouvelle fenêtre lancée par Cryptonaute rejoint ce processus et ne change
pas de sortie.

**Profils et navigation privée : l'extension.** Pour choisir la sortie de chaque
profil d'un navigateur Chromium, et séparément celle de sa navigation privée, sans
relancer le navigateur, installez l'extension Cryptonaute : *Installer l'extension*
l'écrit dans le dossier de données (`extension-navigateur`), l'ouvre et copie son
chemin. Dans le navigateur, `brave://extensions` (ou `chrome://extensions`…) › *Mode
développeur* › *Charger l'extension non empaquetée*, puis autorisez-la en navigation
privée. Son icône propose, dans chaque profil, la sortie des fenêtres normales et celle
de la navigation privée, parmi les sorties de Cryptonaute ; elle suit la sortie choisie
si son port change. Elle règle le proxy du profil
(API `chrome.proxy`) et bloque le trafic WebRTC hors du proxy. Firefox n'est pas pris
en charge.

**Autres applications.** Toute application qui accepte un proxy SOCKS5 ou HTTP peut
utiliser une sortie : indiquez-lui l'adresse affichée dans la carte *Autres applications*.

**Tunnel réservé aux applications.** Dans l'en-tête d'un tunnel, la puce *Système et
applications* / *Applications uniquement* choisit son rôle. Réservé aux applications, un
tunnel ne pose ni routes ni DNS pour le système : seules les sorties qui le ciblent
l'utilisent. On peut ainsi garder un tunnel complet pour le système et en réserver
d'autres, même configurés en `0.0.0.0/0`, à quelques applications. Le service lui donne
une route par défaut qui ne sert qu'aux connexions liées à son interface :

| Système | Route du tunnel réservé aux applications |
|---|---|
| Windows | route par défaut sur l'interface du tunnel, métrique 9000 (jamais choisie par le système) |
| Linux | table de routage dédiée (52000 + n) et règle `oif` : seules les connexions liées à l'interface la consultent |
| macOS | route par défaut liée à l'interface (`-ifscope`) |

Un tunnel partiel (sans `0.0.0.0/0`) ciblé par une sortie ne laisse joindre que ses
propres réseaux. Le choix est propre à chaque utilisateur et suit un renommage ; il
demande un service à jour (protocole 5).

### Mises à jour

Cryptonaute recherche les nouvelles versions au démarrage puis toutes les 6 heures
(option désactivable, bouton *Rechercher une mise à jour* dans les options). L'échéance
suit l'heure réelle : une mise en veille ne la repousse pas, et une recherche échouée
(hors ligne) est retentée 30 minutes plus tard.

Lorsqu'une version est disponible, Cryptonaute **propose de l'installer** : la fenêtre
de mise à jour s'ouvre, y compris si l'application était réduite dans la zone de
notification. Elle attend la fermeture d'une fenêtre en cours (édition d'un tunnel…).
Si vous choisissez *Plus tard*, la proposition revient le lendemain, ou au prochain
démarrage. Entre-temps, un bandeau reste affiché dans la barre latérale, ainsi qu'une
entrée dans le menu de l'icône de notification. Rien n'est installé sans votre accord.

L'installation réutilise l'installeur complet de la release, qui met à jour
l'application **et** le service en même temps :

| Système | Installeur | Autorisation |
|---|---|---|
| Windows | `…_x64-setup.exe`, en mode passif ; Cryptonaute redémarre ensuite | invite UAC |
| Linux | `.deb` (apt) ou `.rpm` (dnf, zypper), selon le paquet installé | fenêtre polkit (`pkexec`) |
| macOS | `.pkg`, ouvert dans le programme d'installation | mot de passe administrateur |

Les tunnels actifs sont déconnectés pendant l'installation (le service est redémarré).

## Architecture

```
┌───────────────────────────────┐        IPC local         ┌──────────────────────────────────┐
│ cryptonaute (application egui)│   JSON, une requête      │ cryptonaute-service              │
│ compte utilisateur standard   │   par ligne              │ SYSTEM (Windows) / root (Unix)   │
│                               │ ───────────────────────▶ │                                  │
│ • interface native (egui)     │  named pipe (Windows)    │ • revalide la configuration      │
│ • stockage des configurations │  socket Unix (Linux/mac) │ • crée l'interface WireGuard     │
│ • icône de notification       │ ◀─────────────────────── │ • adresses, routes, DNS, MTU     │
│ • lancement au démarrage      │        statut            │ • statistiques du tunnel         │
│ • sorties (proxys locaux)     │                          │                                  │
└───────────────────────────────┘                          └──────────────────────────────────┘
```

Créer une interface réseau et modifier la table de routage exige des privilèges élevés
sur tous les systèmes. Comme le client officiel WireGuard, Cryptonaute sépare donc
l'interface (non privilégiée) d'un service installé une seule fois, qui n'expose que
trois opérations : *connecter* (nom + configuration), *déconnecter* et *statut*.

| Crate | Rôle |
|---|---|
| [`crates/common`](crates/common) | Parseur et validateur `wg-quick`, protocole IPC — partagé et testé |
| [`crates/service`](crates/service) | Service privilégié : `windows/` (SCM, WireGuardNT, IP Helper, named pipe) et `unix/` (systemd/launchd, [`defguard_wireguard_rs`](https://github.com/DefGuard/wireguard-rs), socket Unix, nftables) |
| [`crates/app`](crates/app) | Application : stockage, client IPC, zone de notification ([`tray-icon`](https://github.com/tauri-apps/tray-icon)), options, mises à jour |
| [`crates/app/src/routing`](crates/app/src/routing) | Routage par application : proxys SOCKS5/HTTP liés à une interface, DNS par l'interface, lancement des applications, détection des navigateurs |
| [`crates/app/browser-extension`](crates/app/browser-extension) | Extension Chromium (Manifest V3) : sortie par profil et pour la navigation privée |
| [`crates/app/src/ui`](crates/app/src/ui) | Interface native [egui](https://github.com/emilk/egui) (rendu OpenGL ; wgpu sous macOS et en repli : DirectX 12, Metal, Vulkan) |

## Sécurité

- **Le client ne parle qu'au vrai service.** Le named pipe est créé avec SYSTEM comme
  propriétaire, et le client le vérifie. Le socket Unix est placé dans un dossier
  appartenant à root, et le client vérifie que le processus à l'autre bout est root
  (`SO_PEERCRED` sous Linux, `getpeereid` sous macOS). Un processus non privilégié ne
  peut donc pas se faire passer pour le service et intercepter une clé privée.
- **Accès au service** : utilisateurs connectés localement uniquement (`IU` sous
  Windows, socket local sous Unix), connexions distantes refusées, taille des messages
  bornée, délai d'inactivité.
- **Aucune exécution de script.** Le service s'exécute avec les plus hauts privilèges :
  exécuter les commandes `PostUp`/`PreUp` fournies par un utilisateur permettrait à
  n'importe qui de prendre le contrôle de la machine. Elles sont donc ignorées.
- **Revalidation côté service** de chaque configuration reçue ; les copies des clés
  secrètes sont effacées de la mémoire dès leur transmission au pilote (Windows).
- **Configurations protégées** : chiffrées avec DPAPI sous Windows (seul le compte
  propriétaire peut les déchiffrer) ; fichiers `0600` dans un dossier `0700` sous
  Linux et macOS, comme `/etc/wireguard` pour `wg-quick`.
- **Binaire du service de confiance** : sous Linux et macOS, `cryptonaute-service install`
  refuse de s'enregistrer si son exécutable (ou un dossier parent) est modifiable par
  un autre utilisateur que root. Sous Windows, l'installeur place toujours Cryptonaute
  dans *Program Files* et réserve la modification de son dossier à SYSTEM et aux
  administrateurs (propriétaire et droits réinitialisés à chaque installation).
- **`wireguard.dll`** est le pilote officiel signé par WireGuard LLC ; le script de mise
  à jour vérifie sa signature Authenticode.
- **Mises à jour signées.** Chaque installeur de la release est signé (minisign, Ed25519)
  par la CI ; l'application vérifie la signature avec la clé publique qu'elle embarque
  ([`crates/app/updater.pub`](crates/app/updater.pub)) avant de lancer l'installeur. Le
  nom du fichier fait partie du message signé : un ancien installeur ne peut pas être
  présenté comme une version plus récente. Le téléchargement se fait uniquement en HTTPS,
  dans le dossier de données de l'utilisateur (jamais dans un dossier temporaire partagé).
- **Sorties du routage par application** : elles écoutent uniquement sur `127.0.0.1`,
  refusent les destinations locales (bouclage, adresses non spécifiées, multicast), ne
  partent que par l'interface choisie (vérifiée sur chaque connexion) et refusent tout
  plutôt que de basculer. Comme tout proxy local, un autre programme de l'ordinateur
  peut s'en servir. L'annuaire des sorties lu par l'extension n'est servi qu'aux
  requêtes adressées à `127.0.0.1` ou `localhost` (protection contre le DNS rebinding).
  Elles tournent dans l'application, sans privilèges.

## Compiler depuis les sources

Prérequis communs : [Rust](https://rustup.rs/) stable.

### Windows

Prérequis : toolchain MSVC (Visual Studio Build Tools) et [NSIS](https://nsis.sourceforge.io/) 3
(`winget install NSIS.NSIS`).

```powershell
pwsh scripts/build.ps1          # → dist\Cryptonaute_<version>_x64-setup.exe
```

`third_party/wireguard-nt/wireguard.dll` (v0.10.1, amd64) est fourni avec sa licence.
Pour changer de version ou d'architecture : `pwsh scripts/fetch-wireguard-nt.ps1 -Version x.y.z`.

### Linux

```bash
sudo apt install build-essential pkg-config rpm
bash scripts/build-linux.sh     # → dist/*.deb et dist/*.rpm
```

L'interface n'a besoin ni de WebKitGTK ni de GTK : à l'exécution, les paquets ne
dépendent que de nftables et des bibliothèques graphiques de base (`libxkbcommon`,
EGL ou Vulkan). L'icône de notification passe par le protocole StatusNotifierItem
(D-Bus), pris en charge par KDE, Xfce, Cinnamon… et GNOME avec l'extension
*AppIndicator*.

### macOS

Prérequis : Xcode Command Line Tools (`xcode-select --install`).

```bash
bash scripts/build-macos.sh     # → dist/Cryptonaute_<version>_<arch>.pkg
```

Le script assemble `Cryptonaute.app` (icône, `Info.plist`, signature ad hoc) puis le
paquet d'installation.

Le paquet est produit pour l'architecture de la machine (`arm64` ou `x86_64`).

### Intégration continue

Le workflow [`.github/workflows/build.yml`](.github/workflows/build.yml) exécute clippy
et les tests sur les trois plateformes, puis produit l'installeur Windows, les paquets
Linux et le paquet macOS (Apple Silicon).

Sur `main`, si la release correspondant à la version de `Cargo.toml` n'existe pas encore,
le workflow crée le tag `vX.Y.Z` et publie la release avec les installeurs en
téléchargement direct (sans archive zip). Pour publier une nouvelle version, il suffit
donc d'incrémenter `version` et de pousser sur `main` ; tant que la version ne change
pas, les builds suivants ne republient rien.

Chaque installeur publié est accompagné de sa signature (`.sig`), utilisée par les
mises à jour automatiques. La CI signe avec la clé privée enregistrée dans le secret
`TAURI_SIGNING_PRIVATE_KEY` du dépôt ; sans ce secret, la publication échoue. La clé
privée n'est pas dans le dépôt : la perdre empêcherait de signer les versions suivantes,
et les installations existantes ne pourraient plus se mettre à jour automatiquement.

### Version

La version est définie à un seul endroit, dans [`Cargo.toml`](Cargo.toml)
(`[workspace.package]`) ; l'application, le service et les installeurs la reprennent.

Les évolutions de chaque version sont décrites dans [`CHANGELOG.md`](CHANGELOG.md),
sous un titre `## X.Y.Z — date`. Ce fichier est intégré à l'application (*Options ›
Patch notes*) et la section de la version publiée sert de notes à la release GitHub,
affichées aussi dans la fenêtre de mise à jour. Pensez à le compléter avant d'incrémenter
la version.

## Développement

### Lancer l'application

**Mode démo** : le plus simple pour travailler sur l'interface. Sans service ni droits
administrateur, avec des tunnels et un trafic simulés (voir plus bas).

```powershell
$env:CRYPTONAUTE_DEMO = "1"; cargo run -p cryptonaute      # Windows (PowerShell)
Remove-Item Env:CRYPTONAUTE_DEMO                            # quitter le mode démo dans ce terminal
```

```bash
CRYPTONAUTE_DEMO=1 cargo run -p cryptonaute                 # Linux, macOS
```

**Avec de vrais tunnels** : `cargo run -p cryptonaute` lance l'application de
développement, qui pilote le service **installé** (Cryptonaute doit l'être). Pour tester
une modification du service, arrêtez le service installé puis lancez celui de
développement au premier plan, dans un terminal à part :

```powershell
# Windows : PowerShell administrateur
Stop-Service Cryptonaute
cargo build -p cryptonaute-service
Copy-Item third_party\wireguard-nt\wireguard.dll target\debug\
.\target\debug\cryptonaute-service.exe console     # Ctrl+C pour arrêter
Start-Service Cryptonaute                           # ensuite, pour revenir au service installé
```

```bash
# Linux
sudo systemctl stop cryptonaute
cargo build -p cryptonaute-service && sudo ./target/debug/cryptonaute-service run
sudo systemctl start cryptonaute

# macOS
sudo launchctl bootout system/fr.cryptonaute.service
cargo build -p cryptonaute-service && sudo ./target/debug/cryptonaute-service run
sudo launchctl bootstrap system /Library/LaunchDaemons/fr.cryptonaute.service.plist
```

Puis, dans un autre terminal (sans droits administrateur) : `cargo run -p cryptonaute`.

L'application de développement peut tourner à côté de l'application installée et du
mode démo (chacun a sa propre instance unique), mais elle partage les tunnels et les options de l'utilisateur. Comme
toute application, elle ouvre une session auprès du service : si c'est la dernière à se
fermer, le service déconnecte tous les tunnels.

> Ne fermez pas l'application installée en arrêtant tous les processus `cryptonaute` :
> elle maintient vos tunnels. Arrêtez l'application de développement par sa fenêtre ou
> par son PID.

### Tests et vérifications

```bash
cargo test --workspace          # parseur, stockage (chiffrement / permissions), interface
cargo clippy --workspace --all-targets
```

### Mode démo et captures

Le **mode démo** (versions de développement uniquement) simule le service, les tunnels
et le trafic : rien ne touche aux vrais tunnels ni au stockage. Il tourne à côté de
l'application installée et de l'application de développement.

| | Windows (PowerShell) | Linux, macOS |
|---|---|---|
| Démo avec deux tunnels | `$env:CRYPTONAUTE_DEMO = "1"; cargo run -p cryptonaute` | `CRYPTONAUTE_DEMO=1 cargo run -p cryptonaute` |
| Démo sans tunnel (écran d'accueil) | `$env:CRYPTONAUTE_DEMO = "empty"; cargo run -p cryptonaute` | `CRYPTONAUTE_DEMO=empty cargo run -p cryptonaute` |

En PowerShell, la variable reste définie pour tout le terminal :
`Remove-Item Env:CRYPTONAUTE_DEMO` revient au fonctionnement normal.

Pour vérifier le rendu sans manipulation, une scène s'ouvre puis s'enregistre en image
avant de quitter :

```powershell
$env:CRYPTONAUTE_DEMO = "1"; $env:CRYPTONAUTE_SCENE = "connected"; $env:CRYPTONAUTE_SCREENSHOT = "capture.png"
cargo run -p cryptonaute
Remove-Item Env:CRYPTONAUTE_DEMO, Env:CRYPTONAUTE_SCENE, Env:CRYPTONAUTE_SCREENSHOT
```

```bash
CRYPTONAUTE_DEMO=1 CRYPTONAUTE_SCENE=connected CRYPTONAUTE_SCREENSHOT=capture.png cargo run -p cryptonaute
```

Scènes : `main`, `connected`, `multi` (deux tunnels), `scrolled`, `network` (interface
réseau imposée), `network-menu` (sa liste ouverte), `network-switch` (changement d'interface d'un tunnel
connecté), `editor`, `new`, `confirm`, `options`, `notes`, `update`,
`update-auto` (proposition automatique, après fermeture de l'éditeur), `toasts`,
`hide-show`, `apps` (onglet *Applications*, sortie prête), `apps-add` (applications ouvertes), `apps-waiting` (tunnel cible
déconnecté), `apps-bottom` (extension et adresses), `apps-browsers` (navigateurs
détectés), `apps-empty` (aucune sortie), `apps-exit` (création d'une sortie),
`apps-only` (tunnel réservé aux applications).

L'interface est rendue en OpenGL (Metal via wgpu sous macOS) ; si OpenGL ne démarre pas,
l'application se relance d'elle-même avec wgpu (DirectX 12, Vulkan). `CRYPTONAUTE_RENDERER=wgpu`
ou `glow` force le moteur de rendu (dépannage, y compris sur une version installée).

Exécuter le service au premier plan, avec les journaux dans la console :

| Plateforme | Commande | Journaux du service installé |
|---|---|---|
| Windows | `cryptonaute-service console` (administrateur) | `C:\Program Files\Cryptonaute\logs\service.log` |
| Linux | `sudo cryptonaute-service run` | `journalctl -u cryptonaute` |
| macOS | `sudo cryptonaute-service run` | `/var/log/cryptonaute.log` |

`pwsh scripts/gen-icons.ps1` régénère les icônes (application, zone de notification et extension de navigateur).

## Structure du dépôt

```
cryptonaute/
├── crates/
│   ├── common/          parseur wg-quick, protocole IPC
│   ├── service/         service privilégié (windows/ et unix/)
│   └── app/             application (src/ui : interface egui), icônes, clé de mise à jour
├── packaging/
│   ├── windows/         installeur NSIS
│   ├── linux/           scripts des paquets .deb/.rpm
│   └── macos/           scripts du .pkg et désinstallation
├── scripts/             build.ps1, build-linux.sh, build-macos.sh, icônes
├── third_party/         wireguard.dll (WireGuardNT) et sa licence
├── .github/workflows/   intégration continue
└── CLAUDE.md            règles du projet pour les assistants IA
```

## Limites connues et pistes

- **Pas de kill-switch** ni de blocage des fuites DNS hors tunnel (pare-feu WFP sous
  Windows, nftables/pf ailleurs).
- **MTU fixe** (1420 par défaut) sans détection automatique.
- **Tunnels simultanés** : la route directe vers le serveur d'un tunnel partiel est
  fixée à la connexion ; après un changement de réseau (Wi-Fi → Ethernet), reconnecter
  ce tunnel. Pas de résolution DNS par domaine (NRPT) sous Windows ni macOS.
- **Interface imposée** : pas de bascule si elle se déconnecte (le tunnel est suspendu
  jusqu'à son retour), et une seule interface à la fois par tunnel (pas d'agrégation).
  Elle doit être connectée au moment de la connexion. Sous macOS, le blocage est posé
  par la surveillance : jusqu'à 2 s de trafic peuvent encore emprunter une autre
  interface juste après la perte de celle choisie.
- **Routage par application** : TCP seulement (pas d'UDP, donc pas de QUIC ni de jeux en
  ligne par une sortie) ; une application qui ignore le proxy sort par le routage du
  système. Pas de routage par processus au niveau du système (filtre WFP, cgroups) :
  il faut lancer l'application par Cryptonaute, l'extension, ou lui indiquer le proxy.
  Les sorties s'arrêtent quand Cryptonaute est quitté. L'extension n'est pas publiée
  sur une boutique : elle se charge en mode développeur.
- **Poste partagé** : tout utilisateur connecté peut désactiver le tunnel d'un autre.
- **Paquets non signés** : signature Authenticode (Windows) et signature + notarisation
  Apple (macOS) à mettre en place pour une diffusion publique.
- **macOS** : compilé et vérifié par l'intégration continue, mais pas encore testé sur
  une machine réelle ; seul Apple Silicon est produit par la CI.
- **Linux** : le DNS du tunnel nécessite systemd-resolved ou resolvconf (la connexion
  échoue avec un message explicite sinon).

## Licences

- Cryptonaute : MIT.
- [WireGuardNT](https://git.zx2c4.com/wireguard-nt/about/) (`wireguard.dll`) : licence
  « Prebuilt Binaries » de WireGuard LLC (voir `third_party/wireguard-nt/LICENSE.txt`),
  qui en autorise la redistribution avec un logiciel l'utilisant via son API.
- [defguard_wireguard_rs](https://github.com/DefGuard/wireguard-rs) : Apache-2.0.

WireGuard est une marque déposée de Jason A. Donenfeld.
