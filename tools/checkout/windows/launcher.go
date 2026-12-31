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
verb=
while (($#)); do
    arg=$1
    shift
    option=
    case "$arg" in
        --state=*|--mount=*|--dir=*|--take=*|--project=*)
            option=${arg%%=*}
            args+=("$option")
            arg=${arg#*=} ;;
        --state|--mount|--dir|--take|--project|--color|--name|--rev|--rule|--label|-m)
            option=$arg
            args+=("$arg")
            (($#)) || break
            arg=$1
            shift ;;
        --)
            if [[ $verb == run ]]; then
                args+=("--" "$@")
                break
            fi ;;
        -*) ;;
        *) if [[ -z $verb ]]; then verb=$arg; fi ;;
    esac
    case "$option" in
        --state|--mount|--dir|--take|--project|"") ;;
        *) args+=("$arg"); continue ;;
    esac
    case "$option:$verb:$arg" in
        :mount:[a-zA-Z]:[/\\]|:unmount:[a-zA-Z]:[/\\]) args+=("$arg"); continue ;;
    esac
    case "$arg" in
        [a-zA-Z]:[/\\]*|\\\\*)
            # Checkout separates the source and in-checkout path at the last colon.
            if [[ $option == --take && ${arg:2} == *:* ]]; then
                src=$(wslpath -u "${arg%:*}")
                arg="$src:${arg##*:}"
            else
                arg=$(wslpath -u "$arg")
            fi ;;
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
