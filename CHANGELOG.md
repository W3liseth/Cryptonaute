# Patch notes

Toutes les évolutions notables de Cryptonaute, de la plus récente à la plus ancienne.
Chaque section `## X.Y.Z` est aussi utilisée comme notes de la release GitHub et
affichée dans l'application (*Options › Patch notes*).

## 0.7.1 — 2026-12-13

### Améliorations
- **Les applications s'affichent avec leur icône**, dans les sorties comme dans la liste des applications ouvertes.
- **Ajout de plusieurs applications à la fois** : cochez-les dans la liste des applications ouvertes, puis *Ajouter*. *Parcourir…* accepte aussi plusieurs programmes.
- L'extension de navigateur porte l'icône de Cryptonaute, et se met à jour avec l'application : rechargez-la dans le navigateur après une mise à jour.

## 0.7.0 — 2026-12-12

### Nouveautés
- **Routage par application**, dans le nouvel onglet *Applications* (`Ctrl+2`) : créez des *sorties*, chacune liée à un tunnel ou à une interface réseau (Ethernet, Wi-Fi…), puis lancez-y vos applications. Brave peut ainsi passer par un VPN pendant que le reste de l'ordinateur passe par un autre, ou directement par votre box.
- **Ajout d'une application en un clic** depuis la liste des applications ouvertes, ou avec *Parcourir…* pour en choisir une autre.
- **Sorties prêtes sans réglage** : une sortie prend le nom de son tunnel ou de son interface, et un port libre est choisi automatiquement (case *Port manuel* pour le fixer).
- **Un profil de navigateur par sortie** : les profils des navigateurs Chromium installés (Brave, Chrome, Edge, Vivaldi) et leur navigation privée s'ajoutent en un clic.
- **Extension de navigateur** : elle choisit la sortie de chaque profil, et séparément celle de la navigation privée, sans relancer le navigateur. Elle bloque aussi les fuites d'adresse par WebRTC.
- **Tunnel réservé aux applications** : une nouvelle puce dans l'en-tête d'un tunnel le réserve à ses sorties. Il ne modifie alors ni les routes ni le DNS du système, même s'il est configuré pour tout le trafic.
- Toute application qui accepte un proxy SOCKS5 ou HTTP peut utiliser une sortie : son adresse est affichée et se copie en un clic.

### Sécurité
- Une sortie ne laisse jamais partir une connexion par une autre interface que la sienne : si son tunnel est déconnecté ou son interface indisponible, les connexions sont refusées. Les noms sont résolus par le DNS du tunnel, à travers lui.

### Limites connues
- Seul le trafic TCP passe par les sorties. Une application qui ignore le proxy suit le routage du système.
- Un navigateur déjà ouvert garde sa sortie : fermez-le avant de le lancer depuis Cryptonaute, ou utilisez l'extension.
- Le tunnel réservé aux applications demande la mise à jour du service, faite par l'installeur.

## 0.6.5 — 2026-12-12

### Améliorations
- **Le choix de l'interface réseau passe dans l'en-tête du tunnel**, à côté de *Tout le trafic* et du nombre de pairs : une puce déroulante indique l'interface utilisée et permet d'en changer.
- **Changer d'interface sur un tunnel connecté le reconnecte aussitôt** par la nouvelle interface : plus besoin de le déconnecter puis de le reconnecter.

## 0.6.4 — 2026-12-12

### Corrections
- **Un tunnel lié à une interface n'en utilise plus jamais une autre.** Si l'interface choisie se déconnecte (perte du Wi-Fi, câble débranché), le trafic vers le serveur est bloqué au lieu de basculer sur une autre connexion, comme l'Ethernet.
- Le tunnel reprend tout seul dans les secondes qui suivent le retour de l'interface, y compris sur un autre réseau : plus besoin de le reconnecter.

### Limites connues
- Tout le trafic vers l'adresse du serveur passe par l'interface choisie, pas seulement celui du tunnel.
- Sous macOS, jusqu'à 2 secondes de trafic peuvent encore emprunter une autre interface juste après la perte de celle choisie.

## 0.6.3 — 2026-12-12

### Nouveautés
- **Mises à jour proposées automatiquement** : dès qu'une nouvelle version est trouvée, Cryptonaute ouvre la fenêtre de mise à jour, même s'il était réduit dans la zone de notification. Elle attend la fermeture d'une fenêtre en cours (édition d'un tunnel…).
- Si vous choisissez *Plus tard*, la proposition revient le lendemain, ou au prochain démarrage.

### Corrections
- La recherche de mises à jour (au démarrage puis toutes les 6 heures) n'est plus retardée par la mise en veille de l'ordinateur.
- Une recherche échouée (hors ligne, réseau pas encore prêt au démarrage) est retentée au bout de 30 minutes au lieu de 6 heures.

## 0.6.2 — 2026-12-12

### Nouveautés
- **Choix de l'interface réseau par tunnel** : dans le détail d'un tunnel, la liste *Réseau* permet de le faire passer par une interface précise (Ethernet, Wi-Fi…) ou de laisser le système choisir parmi toutes les interfaces, avec bascule automatique. Le choix est mémorisé et s'applique à la connexion suivante.
- L'état d'un tunnel connecté indique l'interface utilisée.

### Améliorations
- La liste déroulante *Réseau* suit les couleurs et les animations de l'application.
- Si le service installé est trop ancien pour choisir l'interface, l'application l'indique clairement au lieu d'afficher « requête invalide ».

### Limites connues
- Deux tunnels qui joignent le même serveur doivent passer par la même interface : la connexion du second est refusée sinon, avec un message explicatif.

## 0.6.1 — 2026-11-10

### Corrections
- **Déplacement de la fenêtre plus fluide** sous Windows : l'interface n'est plus redessinée à chaque position pendant le déplacement, ce qui provoquait des saccades.
- La fenêtre suit la souris dès le début du glisser-déposer par la barre de titre, sans que le curseur prenne d'avance.

## 0.6.0 — 2026-10-12

### Nouveautés
- **Nouvelle interface native**, écrite en Rust avec egui : même design, mêmes animations, mais plus aucun navigateur intégré ni JavaScript. L'application démarre plus vite et ne dépend plus de WebView2 (Windows) ni de WebKitGTK/GTK (Linux).
- Rendu accéléré par la carte graphique (OpenGL, ou Metal sous macOS) : environ 100 Mo de mémoire, et la fenêtre suit la souris sans à-coups quand on la déplace. Si OpenGL est indisponible (machine virtuelle, bureau à distance), l'application bascule d'elle-même sur DirectX 12 ou Vulkan.
- Animations économes : 30 images/s au repos, arrêt complet quand la fenêtre est masquée.
- Sous Linux, l'icône de notification passe par le protocole StatusNotifierItem (KDE, Xfce, Cinnamon… et GNOME avec l'extension *AppIndicator*), sans GTK.

### Améliorations
- Le bouton de connexion n'affiche plus d'infobulle.
- Paquets Linux plus légers : ils ne dépendent plus que de nftables et des bibliothèques graphiques de base.

### Sécurité
- Windows : Cryptonaute s'installe toujours dans *Program Files*, et seuls les administrateurs peuvent modifier son dossier, y compris pour une installation existante placée ailleurs. Le service, exécuté en tant que SYSTEM, ne peut plus être remplacé par un utilisateur standard.
- Mises à jour : l'installeur téléchargé est conservé dans le dossier personnel de l'utilisateur et non plus dans le dossier temporaire, partagé entre utilisateurs sous Linux. Son nom doit en outre correspondre à la version annoncée.

## 0.5.1 — 2026-10-09

### Nouveautés
- Bouton **Patch notes** dans les options : l'historique des versions, consultable hors ligne.
- Les notes des releases GitHub (et de la fenêtre de mise à jour) reprennent ce journal, en français.

### Corrections
- **Quitter Cryptonaute déconnecte désormais les tunnels.** Le service reste démarré (il est nécessaire pour se connecter sans droits administrateur), mais plus aucun tunnel ne reste actif une fois l'application quittée.
- Si l'application s'arrête brutalement (plantage, fermeture de session), le service déconnecte les tunnels au bout de 15 secondes, sauf si elle est relancée entre-temps.
- Avec plusieurs sessions ouvertes sur le poste, les tunnels sont déconnectés quand la dernière application est quittée.
- Le menu de l'icône de notification affiche « Quitter et déconnecter » lorsqu'un tunnel est actif.

## 0.5.0 — 2026-10-09

### Nouveautés
- **Mises à jour automatiques** : recherche des nouvelles versions au démarrage puis toutes les 6 heures (désactivable), bandeau dans la barre latérale et entrée dans le menu de l'icône de notification.
- Installation en un clic : l'installeur complet est téléchargé, sa signature vérifiée, puis lancé ; l'application **et** le service sont mis à jour ensemble.
- Bouton « Rechercher une mise à jour » dans les options.

### Sécurité
- Installeurs signés (minisign, Ed25519) par la CI ; l'application refuse tout installeur dont la signature ou le nom ne correspondent pas.

## 0.4.0 — 2026-10-09

### Nouveautés
- **Plusieurs tunnels simultanés** : un tunnel complet (ex. une sortie aux États-Unis) et des tunnels partiels (ex. votre infrastructure) peuvent être actifs ensemble ; les réseaux des tunnels partiels restent prioritaires.
- Le serveur d'un tunnel partiel est joint directement, sans transiter par le tunnel complet.
- Un seul tunnel complet à la fois (en activer un second remplace le premier) ; les tunnels dont les réseaux se chevauchent sont refusés avec un message explicite.
- L'interface indique comment le trafic est réparti entre les tunnels ; débits et graphique par tunnel.
- Menu de l'icône de notification : une case par tunnel et « Tout déconnecter ».

### Corrections
- Linux : les routes vers les serveurs VPN sont retirées à la déconnexion.

## 0.3.0 — 2026-10-07

### Nouveautés
- **RustGuard devient Cryptonaute.** Vos tunnels, options et lancement au démarrage sont repris automatiquement.
- Versions **Linux** (paquets `.deb` et `.rpm`, tunnel complet via nftables) et **macOS** (paquet `.pkg`, Apple Silicon).
- Releases publiées automatiquement sur GitHub avec les installeurs des trois systèmes.

## 0.2.1

### Améliorations
- Bouton **Options** regroupant l'affichage de l'icône de notification et le lancement au démarrage.

## 0.2.0

### Nouveautés
- Option de lancement à l'ouverture de session.

## 0.1.0

### Nouveautés
- Première version : client WireGuard pour Windows, utilisable sans droits administrateur après l'installation.
- Ajout, modification, suppression et import de configurations, chiffrées dans le profil de l'utilisateur.
- Interface animée avec statistiques en temps réel, icône dans la zone de notification.
