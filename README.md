# dock-verre

Une barre des tâches, un menu Démarrer et un aperçu des fenêtres en « verre liquide » pour Windows 11, écrits en Rust.

## Ce qu'il y a dedans

- **Barre** : applis épinglées et ouvertes, icônes de Windows, heure, disparition automatique, réglages.
- **Menu Démarrer** : applis les plus utilisées, dossiers, fichiers récents, recherche.
- **Aperçu** : vignette de la fenêtre et boutons de musique.
- **Courrier** (`courrier.exe`) : petit lecteur Gmail. Le mot de passe d'application est chiffré par Windows, sur ton PC.
- **Fond animé** (`fond.exe`) : une vidéo en fond d'écran, avec mpv.
- **Lecteur** (`lecteur/`) : une interface pour mpv.

## Installer depuis le code

Il faut [Rust](https://rustup.rs) et Windows 11.

```powershell
cargo build --release
```

Les programmes sont dans `target\release\`. Lance `dock-verre.exe`.
Pour retrouver la barre Windows : clic droit sur la barre, « Quitter », ou `dock-verre.exe --restore`.

Facultatif, selon les fonctions voulues : [mpv](https://mpv.io) (fond animé, lecteur ; copie le contenu de `lecteur\`
dans le dossier `portable_config` de mpv), ffmpeg (forme d'onde des sons), yt-dlp (téléchargement d'un lien),
Everything et `es.exe` (recherche de fichiers).

## Mises à jour automatiques

Crée à côté de `dock-verre.exe` un fichier `update.txt` contenant :

```
https://github.com/Fishellow/dock-verre/releases/latest/download/version.txt
```

Le programme ne se met alors à jour qu'à partir de ce dépôt.

Pour publier une version : change `version` dans `Cargo.toml`, lance
`.\publier.ps1 -Base https://github.com/Fishellow/dock-verre/releases/latest/download`,
puis mets les deux fichiers de `publication\` dans une nouvelle « release » GitHub.

## Licences

Le verre reprend les formules de rustyfiles et d'amazing-glass (MIT) : voir `LICENCES-TIERCES.txt`.
