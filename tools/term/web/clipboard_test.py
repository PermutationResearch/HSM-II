"""Run the pinned AppKit clipboard routines against a private test pasteboard only.

Usage: python3 web/clipboard_test.py <local Blood git repo>
"""
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "f3fc22cb0beab5bef698feaf274a7d472deb61af"
PREAMBLE = r'''
#import <AppKit/AppKit.h>
#include <assert.h>
#include <string.h>
static NSPasteboard *fixture;
struct Shell { int window; };
#define BORROW_SHELL(s, host) struct Shell storage = { .window = host != 0 }, *s = &storage
'''
EXERCISE = r'''
int main(void) {
    @autoreleasepool {
        fixture = [NSPasteboard pasteboardWithUniqueName];
        assert(fixture);
        const uint8_t sample[] = "Draft — café 🐈\nsecond row";
        const size_t n = sizeof(sample) - 1;
        uint8_t out[sizeof(sample)];
        assert(blood_ui_clipboard_write(1, sample, n));
        assert(blood_ui_clipboard_read(1, NULL, 0) == n);
        assert(blood_ui_clipboard_read(1, out, n - 1) == 0);
        assert(!blood_ui_clipboard_write(0, sample, n));
        const uint8_t invalid[] = {0xff};
        assert(!blood_ui_clipboard_write(1, invalid, 1));
        assert(blood_ui_clipboard_read(1, out, n) == n);
        assert(memcmp(out, sample, n) == 0);
        assert(blood_ui_clipboard_write(1, NULL, 0));
        assert(blood_ui_clipboard_read(1, out, n) == 0);
        [fixture releaseGlobally];
        puts("Private AppKit pasteboard passed UTF-8, newline, size, short buffer, missing host, invalid input and clear");
    }
}
'''


def main(repo):
    source = subprocess.check_output(
        ["git", "-C", repo, "show", f"{REVISION}:pkg/ui/mac/shell_mac.m"], text=True
    )
    functions = []
    for name in ("read", "write"):
        start = source.index("uint64_t blood_ui_clipboard_" + name + "(")
        end = source.index("\n}", start) + 2
        body = source[start:end]
        token = "NSPasteboard.generalPasteboard"
        if body.count(token) != 1:
            raise ValueError("Unexpected pasteboard accessor")
        functions.append(body.replace(token, "fixture"))
    body = "\n".join(functions)
    if "generalPasteboard" in body:
        raise ValueError("Clipboard fixture is not isolated")
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "check.m"
        path.write_text(PREAMBLE + body + EXERCISE)
        binary = Path(folder) / "check"
        subprocess.run(["clang", "-fobjc-arc", "-framework", "AppKit", path, "-o", binary], check=True)
        subprocess.run([binary], check=True)


if __name__ == "__main__":
    main(sys.argv[1])
