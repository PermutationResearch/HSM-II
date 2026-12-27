package main

import (
	"bytes"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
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
