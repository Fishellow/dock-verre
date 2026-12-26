"""Enlève le fond d'une image, sur ce PC.

Usage : sansfond.py entrée sortie.png   (ou --prechauffe pour charger le modèle d'avance)
Charger le modèle est le plus long : un processus le garde en mémoire 5 minutes après usage.
"""
import hashlib
import importlib.util
import json
import os
import secrets
import subprocess
import sys
import threading
import time
from multiprocessing.connection import Client, Listener

FICHIER_CLE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "sansfond.cle")
REPOS = 300  # secondes sans image avant de libérer la mémoire


def cle():
    """Clé tirée au hasard sur ce PC, et nom du tube qui va avec."""
    try:
        with open(FICHIER_CLE, "xb") as f:
            f.write(secrets.token_bytes(32))
    except FileExistsError:
        pass
    for _ in range(50):
        with open(FICHIER_CLE, "rb") as f:
            secret = f.read()
        if len(secret) == 32:
            return secret, r"\\.\pipe\sansfond-" + hashlib.sha256(secret).hexdigest()[:16]
        time.sleep(0.02)
    sys.exit(1)


def serveur():
    secret, tube = cle()
    try:
        ecoute = Listener(tube, "AF_PIPE", authkey=secret)  # un seul à la fois
    except OSError:
        return
    dernier = [time.monotonic()]
    occupe = threading.Event()
    occupe.set()

    def veille():
        while True:
            time.sleep(10)
            if not occupe.is_set() and time.monotonic() - dernier[0] > REPOS:
                os._exit(0)

    threading.Thread(target=veille, daemon=True).start()

    from PIL import Image, ImageOps
    from rembg import new_session, remove

    # modèle le plus précis (977 Mo, usage non commercial)
    modele = new_session("bria-rmbg")
    dernier[0] = time.monotonic()
    occupe.clear()
    while True:
        try:
            lien = ecoute.accept()
        except Exception:  # mauvaise clé ou connexion coupée
            continue
        with lien:
            occupe.set()
            try:
                entree, sortie = json.loads(lien.recv_bytes(65536))
                with Image.open(entree) as image:
                    remove(ImageOps.exif_transpose(image), session=modele).save(sortie, "PNG")
                lien.send_bytes(b"true")
            except Exception:
                try:
                    lien.send_bytes(b"false")
                except OSError:
                    pass
            dernier[0] = time.monotonic()
            occupe.clear()


def lancer():
    python = os.path.join(os.path.dirname(sys.executable), "pythonw.exe")
    subprocess.Popen([python, os.path.abspath(__file__), "--serveur"], stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, close_fds=True,
                     creationflags=0x08000000)


def main():
    if sys.argv[1] == "--serveur":
        return serveur()
    if importlib.util.find_spec("rembg") is None:
        sys.exit(3)
    if sys.argv[1] == "--prechauffe":
        return lancer()
    demande = json.dumps([os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])]).encode()
    secret, tube = cle()
    lance = False
    for _ in range(300):
        try:
            with Client(tube, "AF_PIPE", authkey=secret) as lien:
                lien.send_bytes(demande)
                sys.exit(0 if lien.recv_bytes(16) == b"true" else 1)
        except (OSError, EOFError):
            if not lance:
                lancer()
                lance = True
            time.sleep(0.2)
    sys.exit(1)


if __name__ == "__main__":
    main()
