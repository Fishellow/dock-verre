# dock-verre : à lire avant de toucher au code

Barre des tâches + menu Démarrer pour Windows 11, en Rust (crate `windows` 0.58, Direct2D).
Ce fichier sert à mettre à niveau le Claude de chaque personne qui travaille sur le dépôt.

## Règles du projet

- Ça doit consommer presque rien : rien ne tourne, rien n'est chargé tant qu'on ne s'en sert pas.
- Ça doit être beau et cohérent avec le reste (verre, animations douces). Pas d'emoji dans l'interface.
- Textes en français simple.
- Tester pour de vrai avant de dire que c'est fini.
- La clé de signature des versions reste chez l'auteur : elle ne va jamais dans le dépôt.

## Construire, tester, essayer

```powershell
cargo build --release
cargo test --release --bin dock-verre
```

La copie qui tourne est dans `app\` (ignoré par git). La première fois :

```powershell
New-Item -ItemType Directory -Force app
Copy-Item target\release\*.exe app\
```

Ensuite, `.\appliquer.ps1` remplace `app\dock-verre.exe` par la version compilée et relance la barre
(l'ancienne est gardée dans `app\dock-verre.avant-claude.exe`). La barre ne se reconnaît « modifiable »
par son Claude que si elle tourne depuis `app\` dans le dépôt (`agent::source`).

## Ce qui a été ajouté après la 0.4.0

- **Bulle Claude** dans la barre (`chat.rs`, `field.rs`, `photos.rs`, `agent.rs`) : discussion façon
  messages, plusieurs conversations, photos, vrai champ de saisie. `agent.rs` lance Claude Code en
  arrière-plan ; tout ce qui écrit ou exécute attend un clic sur « Autoriser ».
- **Voix** (`voice.rs`) : Whisper en local. Demande un Python avec `openai-whisper` et `torch` ; écrire
  son chemin dans `app\voix.txt`.
- **Claude sur le texte sélectionné** (`claude.rs`).
- **Récupérer mon code** : clic droit sur la bulle, cherche le code de connexion dans le dernier mail
  (`otp.rs`, avec `courrier.exe`).
- **Envoyer au téléphone** par QR code sur le Wi-Fi (`phone.rs`, `qr.rs`).
- Fichiers récents par appli (`recents.rs`), reprendre ses applis après une coupure (`resume.rs`),
  appels / micro / capture signalés (`signs.rs`), calculs dans la recherche (`calc.rs`).
- Réglages refaits, menu clic droit dans la recherche.

La bulle a besoin de Claude Code installé et connecté avec un abonnement (`claude auth login`).

## Publier

Code : commit puis push sur `main`. Une version avec mise à jour automatique demande `publier.ps1`
et la clé privée : seul l'auteur peut la faire.
