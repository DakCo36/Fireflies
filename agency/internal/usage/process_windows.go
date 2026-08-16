//go:build windows

package usage

import "os/exec"

func configureProcess(_ *exec.Cmd) {}

func terminateProcess(command *exec.Cmd) {
	if command.Process != nil {
		_ = command.Process.Kill()
	}
}
