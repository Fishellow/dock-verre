# dock-verre

Une barre des tâches, un menu Démarrer et un aperçu des fenêtres en « verre liquide » pour Windows 11, écrits en Rust.

## Ce qu'il y a dedans

- **Widgets** (`widgets.exe`) : heure, météo, musique, bureau rangé, notes, tâches, minuteur, calendrier, PC.
- **Barre** : applis épinglées et ouvertes, icônes de Windows, heure, disparition automatique, réglages.
- **Menu Démarrer** : applis les plus utilisées, dossiers, fichiers récents, recherche.
- **Aperçu** : vignette de la fenêtre et boutons de musique.
- **Courrier** (`courrier.exe`) : petit lecteur Gmail. Le mot de passe d'application est chiffré par Windows, sur ton PC.
- **Fond animé** (`fond.exe`) : une vidéo en fond d'écran, avec mpv.
- **Lecteur** (`lecteur/`) : une interface pour mpv.

## Installer (Windows 11)

1. Télécharge **[dock-verre-installer.exe](https://github.com/Fishellow/dock-verre/releases/latest/download/dock-verre-installer.exe)**.
2. Double-clique dessus. Si Windows affiche « Windows a protégé votre ordinateur » : « Informations complémentaires » puis « Exécuter quand même ».
3. Accepte, puis autorise la demande administrateur.

Pour tout retirer et retrouver la barre Windows : Paramètres > Applications > dock-verre > Désinstaller.

« Sans fond » (détourage d'images) demande en plus [Python](https://python.org) et `pip install "rembg[cpu]"` ; le modèle
(BRIA RMBG 2.0, environ 1 Go, usage non commercial) se télécharge à la première image.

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

`dock-verre.exe` vérifie les « releases » de ce dépôt au lancement puis toutes les six heures, et n'installe
qu'une version signée par la clé de l'auteur. Pour les couper : un fichier `update.txt` contenant `non`
à côté du programme.

Publier une version (il faut la clé privée) : change `version` dans `Cargo.toml`, lance `.\publier.ps1`,
puis mets les fichiers de `publication\` dans une release GitHub `vX.Y.Z`.

## Licences

Le verre reprend les formules de rustyfiles et d'amazing-glass (MIT) : voir `LICENCES-TIERCES.txt`.
