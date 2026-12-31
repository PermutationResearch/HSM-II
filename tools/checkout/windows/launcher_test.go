package main

import (
	"bytes"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func TestWSLArguments(t *testing.T) {
	dir := t.TempDir()
	put := func(file, script string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(dir, file), []byte("#!/bin/bash\n"+script), 0700); err != nil {
			t.Fatal(err)
		}
	}
	put("wslpath", `test "$1" = -u || exit 1
case "$2" in
  'C:\Blood bin\checkout-linux') printf '%s/engine mock\n' "$PWD" ;;
  'C:\work\a b') echo '/mnt/c/work/a b' ;;
  *) exit 41 ;;
esac`)
	put("engine mock", `printf '%s\0' "$@"; exit 23`)
	t.Setenv("PATH", dir+":"+os.Getenv("PATH"))
	cmd := exec.Command("bash", "-c", start, "checkout", `C:\Blood bin\checkout-linux`, "mount", `C:\work\a b`, "O:", `D:\`, "--", "", `$(exit 99); $HOME & 雪`)
	cmd.Dir = dir
	out, err := cmd.CombinedOutput()
	var status *exec.ExitError
	if !errors.As(err, &status) || status.ExitCode() != 23 {
		t.Fatalf("%v %s", err, out)
	}
	want := []byte("mount\x00/mnt/c/work/a b\x00O:\x00D:\\\x00--\x00\x00$(exit 99); $HOME & 雪\x00")
	if !bytes.Equal(out, want) {
		t.Fatalf("arguments %q, expected %q", out, want)
	}
}

// Pass every argument independently to the engine. The mock rejects a call
// with --take's destination still attached to its Windows source.
func TestWSLPaths(t *testing.T) {
	dir := t.TempDir()
	put := func(name, body string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(dir, name), []byte("#!/bin/bash\n"+body), 0700); err != nil {
			t.Fatal(err)
		}
	}
	put("wslpath", `test "$1" = -u || exit 1
case "$2" in
  'C:\bin\checkout-linux') echo "$PWD/engine" ;;
  'C:\') echo '/mnt/c/' ;;
  'D:\app data') echo '/mnt/d/app data' ;;
  '\\host\share\input') echo '/mnt/share/input' ;;
  *) exit 41 ;;
esac`)
	put("engine", `printf '%s\0' "$@"`)
	t.Setenv("PATH", dir+":"+os.Getenv("PATH"))
	for _, tt := range []struct {
		name            string
		input, expected []string
	}{
		{"drive source", []string{"new", `C:\`, "--copy"}, []string{"new", "/mnt/c/", "--copy"}},
		{"mapped root", []string{"--state", `D:\app data`, "mount", "c", `O:\`}, []string{"--state", "/mnt/d/app data", "mount", "c", `O:\`}},
		{"mount state path", []string{"mount", "--state", `C:\`, "c", `O:\`}, []string{"mount", "--state", "/mnt/c/", "c", `O:\`}},
		{"tune project", []string{"tune", `--project=D:\app data`}, []string{"tune", "--project", "/mnt/d/app data"}},
		{"unmap root", []string{"unmount", `O:\`}, []string{"unmount", `O:\`}},
		{"take", []string{"new", ".", "--take", `\\host\share\input:dir/file`, "--take", "HEAD~1:dir/demo"}, []string{"new", ".", "--take", "/mnt/share/input:dir/file", "--take", "HEAD~1:dir/demo"}},
		{"take drive", []string{"new", ".", `--take=D:\app data:dir/file`}, []string{"new", ".", "--take", "/mnt/d/app data:dir/file"}},
		{"missing destination", []string{"new", ".", "--take", `D:\app data`}, []string{"new", ".", "--take", "/mnt/d/app data"}},
		{"literal", []string{"snap", "c", "-m", `D:\app data`}, []string{"snap", "c", "-m", `D:\app data`}},
		{"user command", []string{`--state=D:\app data`, "run", `--dir=C:\`, "--", "printf", "%s", `C:\literal`, ""}, []string{"--state", "/mnt/d/app data", "run", "--dir", "/mnt/c/", "--", "printf", "%s", `C:\literal`, ""}},
	} {
		t.Run(tt.name, func(t *testing.T) {
			args := append([]string{"-c", start, "checkout", `C:\bin\checkout-linux`}, tt.input...)
			cmd := exec.Command("bash", args...)
			cmd.Dir = dir
			out, err := cmd.CombinedOutput()
			if err != nil {
				t.Fatalf("%v %s", err, out)
			}
			if want := strings.Join(tt.expected, "\x00") + "\x00"; string(out) != want {
				t.Fatalf("arguments %q, expected %q", out, want)
			}
		})
	}
}
