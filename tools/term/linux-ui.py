"""Prepare the pinned Linux renderer inside a generated terminal workspace."""

from pathlib import Path
import re


def change(path, old, new):
    text = path.read_text()
    if old not in text:
        raise SystemExit(f"unexpected Blood 0.0.23 source in {path}: {old}")
    path.write_text(text.replace(old, new))


# Blood 0.0.23 disallows inline assembly. The upstream C headers use it
# only to emit .deplibs records. Link the installed libraries explicitly.
ui = Path("ui")
header = ui / "linux/ui_linux.h"
change(header, "#if defined(__ELF__) && (defined(__clang__) || defined(__GNUC__))",
       "#if 0 /* Dependencies listed in the workspace manifest. */")

# ui.* is reserved by the distribution. Rename only the local host and
# keep the independent desktop, tokens and layout dependencies external.
change(Path("workspace.blood"), 'members: ["desk"', 'members: ["ui", "desk"')
for root in (ui, Path("term"), Path("desk"), Path("widget")):
    for source in root.rglob("*.blood"):
        if source.name == "package.blood":
            continue
        text = source.read_text()
        text = re.sub(r"(?m)^namespace ui$", "namespace bui", text)
        # Raw strings include the Luau plugin host. Its local ui.span and
        # other ui functions are independent of Blood's host namespace.
        source.write_text(re.sub(
            r'(?s:r(?P<hashes>#+)".*?"(?P=hashes))|'
            r'\bui\.(?!(?:desktop|authority|doc|handoff|render_plan|tokens)\.)',
            lambda match: match[0] if match["hashes"] else "bui.", text,
        ))

for directory in ("term", "desk", "widget"):
    change(Path(directory) / "package.blood",
           'name: "ui", source: .Blood, allow_ffi: true, allow_callbacks: ["blood_ui_live_relayout_cb"]',
           'name: "bui", allow_ffi: true')

# The standalone Desk executable imports ui.app and its own copy of the
# host. bterm embeds the panel only. Leave the standalone project intact.
Path("desk/main.blood").unlink()
desk = Path("desk/package.blood")
change(desk, '    entry: "desk.main"\n', "")
change(desk, '        Dep { name: "ui.app", source: .Blood, allow_ffi: true }\n', "")

manifest = ui / "package.blood"
text = manifest.read_text().split("    batches:")[0] + """    batches: [
        Batch { name: "bui", include: ["ui/*.blood"] }
    ]
}
"""
text = text.replace('name: "ui"', 'name: "bui"')
text = re.sub(r"    test_deps: .*\n", "", text)
text = re.sub(r'(Dep \{ name: "[^"]+") \}', r'\1, source: .Blood }', text)
libraries = ["wayland-client", "xkbcommon", "xcb", "wgpu_native", "harfbuzz", "fontconfig", "freetype"]
if Path("/usr/include/xcb/randr.h").exists():
    libraries.append("xcb-randr")
if Path("/usr/include/dbus/dbus.h").exists():
    libraries.append("dbus-1")
for library in libraries:
    text = text.replace(f'"optional={library}"', f'"{library}"')
manifest.write_text(text)
