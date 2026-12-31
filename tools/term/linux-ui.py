"""Prepare the pinned Linux renderer inside a generated terminal or standalone Desk workspace."""

from pathlib import Path
import re


def change(path, old, new):
    text = path.read_text()
    if old not in text:
        raise SystemExit(f"unexpected Blood source in {path}: {old}")
    path.write_text(text.replace(old, new))


def local_batches(manifest, name, directory):
    """Older manifests list upstream paths. Blood 0.0.26 discovers sources."""
    text = manifest.read_text()
    head, batches, _ = text.partition("    batches:")
    if not batches:
        return text
    return head + f'''    batches: [
        Batch {{ name: "{name}", include: ["{directory}/*.blood"] }}
    ]
}}
'''


# Blood 0.0.26 disallows inline assembly. The upstream C headers use it
# only to emit .deplibs records. Link the installed libraries explicitly.
ui = Path("ui")
header = ui / "linux/ui_linux.h"
change(header, "#if defined(__ELF__) && (defined(__clang__) || defined(__GNUC__))",
       "#if 0 /* Dependencies listed in the workspace manifest. */")

# ui.* is reserved by the distribution. Rename only the local host and
# keep the independent desktop, tokens and layout dependencies external.
change(Path("workspace.blood"), 'members: ["desk"', 'members: ["ui", "desk"')
standalone = Path("app").is_dir() and not Path("term").exists()
roots = ("desk",) if standalone else ("term", "desk", "widget")
source_dirs = ("ui", "desk", "app") if standalone else ("ui", *roots)
for root in map(Path, source_dirs):
    for source in root.rglob("*.blood"):
        if source.name == "package.blood":
            continue
        text = source.read_text()
        if standalone:
            text = re.sub(r"\bui\.app\b", "bapp", text)
        text = re.sub(r"(?m)^namespace ui$", "namespace bui", text)
        # Raw strings include the Luau plugin host. Its local ui.span and
        # other ui functions are independent of Blood's host namespace.
        # The manifest parser also needs its literal "[ui." prefix unchanged.
        source.write_text(re.sub(
            r'(?s:r(?P<hashes>#+)".*?"(?P=hashes))|'
            r'(?<!"\[)\bui\.(?!(?:desktop|authority|doc|handoff|render_plan|tokens)\.)',
            lambda match: match[0] if match["hashes"] else "bui.", text,
        ))

for directory in roots:
    change(Path(directory) / "package.blood",
           'name: "ui", source: .Blood, allow_ffi: true, allow_callbacks: ["blood_ui_live_relayout_cb"]',
           'name: "bui", allow_ffi: true')

desk = Path("desk/package.blood")
if standalone:
    # Desk needs a runner linked to this same copy of the UI host.
    change(desk, 'name: "ui.app", source: .Blood', 'name: "bapp"')
    app = Path("app/package.blood")
    change(app, 'name: "ui.app"', 'name: "bapp"')
    change(app, 'name: "ui"', 'name: "bui"')
    change(app, 'name: "ui.tokens"', 'name: "ui.tokens", source: .Blood')
    app.write_text(local_batches(app, "bapp", "app"))
else:
    # bterm embeds only the panel.
    Path("desk/main.blood").unlink()
    change(desk, '    entry: "desk.main"\n', "")
    change(desk, '        Dep { name: "ui.app", source: .Blood, allow_ffi: true }\n', "")

manifest = ui / "package.blood"
text = local_batches(manifest, "bui", "ui")
text = text.replace('name: "ui"', 'name: "bui"')
text = re.sub(r"    test_deps: .*\n", "", text)
text = re.sub(r'(Dep \{ name: "[^"]+") \}', r'\1, source: .Blood }', text)
libraries = ["wayland-client", "xkbcommon", "xcb", "harfbuzz", "fontconfig", "freetype"]
if Path("/usr/local/include/webgpu/wgpu.h").exists():
    libraries.append("wgpu_native")
if Path("/usr/include/xcb/randr.h").exists():
    libraries.append("xcb-randr")
if Path("/usr/include/dbus/dbus.h").exists():
    libraries.append("dbus-1")
for library in libraries:
    text = text.replace(f'"optional={library}"', f'"{library}"')
manifest.write_text(text)
