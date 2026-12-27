// checkout.exe runs the adjacent Linux Blood build through WSL. Only path
// translation and process startup belong here. Checkout owns every operation.
package main

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
)

// The command text is fixed. File names, revisions and commands remain separate
// arguments. In particular, a drive root for WinFsp must stay a drive root.
const start = `set -e
engine=$(wslpath -u "$1")
shift
args=()
for arg; do
    case "$arg" in
        [a-zA-Z]:|[a-zA-Z]:[/\\]) ;;
        [a-zA-Z]:[/\\]*|\\\\*) arg=$(wslpath -u "$arg") ;;
    esac
    args+=("$arg")
done
exec "$engine" "${args[@]}"`

func run() error {
	self, err := os.Executable()
	if err != nil {
		return err
	}
	engine := filepath.Join(filepath.Dir(self), "checkout-linux")
	if _, err := os.Stat(engine); err != nil {
		return err
	}
	root := os.Getenv("SystemRoot")
	if !filepath.IsAbs(root) {
		return errors.New("Windows SystemRoot is unavailable")
	}
	args := []string{}
	if distro := os.Getenv("CHECKOUT_WSL_DISTRO"); distro != "" {
		args = append(args, "--distribution", distro)
	}
	args = append(args, "--exec", "/bin/bash", "-c", start, "checkout", engine)
	child := exec.Command(filepath.Join(root, "System32", "wsl.exe"), append(args, os.Args[1:]...)...)
	child.Stdin, child.Stdout, child.Stderr = os.Stdin, os.Stdout, os.Stderr
	return child.Run()
}

func main() {
	if err := run(); err != nil {
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			os.Exit(exit.ExitCode())
		}
		fmt.Fprintln(os.Stderr, "checkout: cannot launch the Blood engine with WSL:", err)
		os.Exit(1)
	}
}
