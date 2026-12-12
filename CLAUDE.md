# Cryptonaute : règles du projet pour l'IA

Client WireGuard en Rust pour Windows, Linux et macOS. L'architecture, la sécurité, la
compilation et le lancement en développement sont décrits dans [README.md](README.md) :
lisez-le avant toute modification d'envergure.

Espace de travail :

- `crates/common` : configuration wg-quick et protocole IPC partagés ;
- `crates/service` : service privilégié (SYSTEM ou root) ;
- `crates/app` : interface egui, sans privilèges.

## Langue et style

- **Tout est en français** : commentaires, documentation, messages d'erreur, textes de
  l'interface, journaux, messages de commit. Typographie française dans l'interface
  (« guillemets », apostrophe ’, espace avant `:`).
- Respectez le style du code voisin. Pas de reformatage massif ni de `cargo fmt` sur des
  fichiers que vous ne modifiez pas.
- Tout bloc `unsafe` porte un commentaire `// SAFETY:` qui justifie sa validité.
- `cargo clippy --workspace --all-targets` doit rester sans avertissement, et
  `cargo test --workspace` doit passer.

## Versions, commits et publication

- **Ne jamais incrémenter la version, committer ni pousser sans demande explicite** de
  l'utilisateur. Proposez-le à la fin du travail.
- La version n'existe qu'à un endroit : `[workspace.package]` de `Cargo.toml`. Sur `main`,
  un changement de version publie automatiquement la release GitHub `vX.Y.Z`.
- Chaque version a sa section `## X.Y.Z — date` dans `CHANGELOG.md`. Cette section est
  affichée dans l'application et sert de notes de release : rédigez-la pour les
  utilisateurs.
- Messages de commit : en français, de la forme `Cryptonaute X.Y.Z : résumé` pour une
  version, ou `Domaine : résumé` (ex. `CI : …`) sinon.
- Documentez toute évolution visible dans le README (fonctionnalités, utilisation,
  limites connues).

## Mises à jour automatiques (ne pas casser)

- Ne régénérez jamais la clé de signature : la clé publique `crates/app/updater.pub` doit
  rester valable. La clé privée est hors du dépôt, et dans le secret GitHub
  `TAURI_SIGNING_PRIVATE_KEY`.
- L'outil de signature de la CI est figé sur `@tauri-apps/cli@2.12.1` : ne changez pas
  cette version.
- Tout nouvel installeur Windows doit accepter `/P /UPDATE /R` et garder les noms de
  fichiers des releases. Les versions déjà installées en dépendent pour se mettre à jour.

## Sécurité

- Le service fait confiance au système, jamais au client. Il revalide chaque requête
  IPC (configuration, noms de tunnel et d'interface, tailles).
- Le client vérifie l'identité du service (pipe appartenant à SYSTEM, pair root) avant
  d'envoyer une clé privée. Ne retirez jamais cette vérification.
- Les commandes système sont lancées avec `std::process::Command` et des arguments
  séparés, jamais à travers un shell.
- Effacez les copies de clés secrètes dès qu'elles ne servent plus. Ne journalisez ni
  clé ni configuration complète.
- Les configurations restent chiffrées par DPAPI (Windows) ou en fichiers 0600 (Linux,
  macOS).

## Protocole IPC

- Toute évolution reste compatible avec les deux versions voisines. Un nouveau champ est
  `#[serde(default)]`, et n'est pas sérialisé quand il est vide si un ancien service
  doit encore comprendre la requête.
- Une évolution du protocole incrémente `PROTOCOL_VERSION` (`crates/common/src/ipc.rs`).
  L'application vérifie la version du service avant d'utiliser une fonction nouvelle,
  plutôt que de laisser un ancien service l'ignorer en silence.

## Multiplateforme

- Une modification du service s'applique à Windows (`windows/`, WireGuardNT) **et** à
  Linux/macOS (`unix/`, `defguard_wireguard_rs`). Le comportement commun va dans
  `manager.rs`, avec des tests sur le backend factice.
- La bibliothèque `defguard_wireguard_rs` pose ses propres routes (routes d'hôte vers
  les endpoints, en remplaçant celles qui existent). Lisez sa source avant de modifier
  le routage.

## Vérifications attendues

- **Windows** (machine de développement) : clippy et tests.
- **Linux** : dans WSL Debian (`sudo` sans mot de passe). Copiez les sources par `tar`
  vers `~/cryptonaute-src` (sans `target/` ni `.git/`), puis lancez clippy et les tests.
  Pour le réseau, faites un test réel : démon lancé (`cryptonaute-service run`) dans un
  netns client, serveur WireGuard dans un netns pair, requêtes JSON envoyées sur
  `/var/run/cryptonaute/cryptonaute.sock`. Depuis Git Bash, préfixez
  `MSYS_NO_PATHCONV=1` pour les chemins `/tmp`.
- **macOS** : `cargo clippy --target aarch64-apple-darwin` (cible installée). Le code C
  des dépendances exige `CC_aarch64_apple_darwin` et `AR_aarch64_apple_darwin` : sous
  Windows, deux scripts `.cmd` factices suffisent. Ils ne font que créer le fichier
  demandé (`-o` pour le compilateur, l'archive `.a` pour `ar`). Rien n'est exécuté sur
  un vrai Mac : dites-le.
- **Service Windows réel** : il n'est pas testable sans installation administrateur.
  Dites-le plutôt que de le présenter comme vérifié.
- **Interface** : vérifiez le rendu avec une scène de démo et une capture
  (`CRYPTONAUTE_DEMO=1 CRYPTONAUTE_SCENE=<scène> CRYPTONAUTE_SCREENSHOT=<png>` sur le
  binaire debug), puis regardez l'image. Ajoutez une scène dans `ui/debug.rs` pour
  tout nouvel écran ou état.

## À ne jamais faire

- Arrêter `cryptonaute.exe` par son nom (`taskkill /IM`, `pkill cryptonaute`) :
  l'application installée de l'utilisateur maintient ses tunnels. Arrêtez par PID les
  seuls processus que vous avez lancés.
- Toucher aux tunnels réels de l'utilisateur pour un test : utilisez le mode démo ou un
  environnement isolé (netns).
- Supprimer le code de migration « RustGuard » (ancien nom, jusqu'à la 0.2.1) : il est
  conservé volontairement.
