"""Import the selected local Winamp skin without touching Spotifast settings."""

import argparse
import json
from pathlib import Path
import sys
import zipfile


def import_skin(source, destination):
    required = {"main.bmp", "eqmain.bmp", "titlebar.bmp", "cbuttons.bmp",
                "shufrep.bmp", "numbers.bmp", "playpaus.bmp", "posbar.bmp", "volume.bmp", "text.bmp", "pledit.bmp"}
    images = {}
    with zipfile.ZipFile(source) as archive:
        for entry in archive.infolist():
            name = Path(entry.filename).name.lower()
            if name not in required:
                continue
            if entry.file_size > 2 * 1024 * 1024:
                raise ValueError(f"Skin image too large: {name}")
            data = archive.read(entry)
            if not data.startswith(b"BM"):
                raise ValueError(f"Not a BMP image: {name}")
            images[name] = data
    if required - images.keys():
        raise ValueError(f"Skin missing images: {sorted(required - images.keys())}")
    destination.mkdir(parents=True, exist_ok=True)
    for name, data in images.items():
        (destination / name).write_bytes(data)
    (destination / "selection.json").write_text(json.dumps({"skin": source.name}, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("skin", nargs="?", type=Path, help="Optional .wsz; defaults to Spotifast's selected skin")
    args = parser.parse_args()
    source = args.skin
    if source is None:
        if sys.platform != "darwin":
            parser.error("Pass the selected .wsz path on this platform")
        root = Path.home() / "Library/Application Support/me.paolino.spotifast"
        selection = json.loads((root / "settings.json").read_text()).get("skin")
        if not selection or Path(selection).name != selection:
            parser.error("No local Winamp skin selected in Spotifast")
        source = root / "skins" / selection
    import_skin(source, Path(__file__).resolve().parent / "skin")
    print(f"Imported {source.name}. Tern reloads the linked plugin automatically.")


if __name__ == "__main__":
    main()
