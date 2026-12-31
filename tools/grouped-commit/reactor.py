"""Extend the pinned HTTP reactor only in the disposable build workspace."""
from pathlib import Path
import sys

root = Path(sys.argv[1]) / "pkg/http/server"
src = Path(__file__).with_name("http_batch.src").read_text().split("namespace http\n", 1)[1]
adapter, methods = src.split("/// Run the handlers", 1)
for file, extension in (("reactor.blood", adapter), ("app_service.blood", "/// Run the handlers" + methods)):
    path = root / file
    text = path.read_text()
    if 'HeldSockets' in text:
        raise SystemExit("Build directory already configured")
    path.write_text(text + "\n" + extension)
