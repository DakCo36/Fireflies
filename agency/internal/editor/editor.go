package editor

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
)

const Command = "hx"

const clearScreen = "\x1b[2J\x1b[H"

type Session struct {
	path   string
	stdin  io.Reader
	stdout io.Writer
	stderr io.Writer
}

func Require() error {
	if _, err := exec.LookPath(Command); err != nil {
		return fmt.Errorf("required editor %q is not available in PATH: %w", Command, err)
	}
	return nil
}

func Open(path string) *Session {
	return &Session{
		path:   path,
		stdin:  os.Stdin,
		stdout: os.Stdout,
		stderr: os.Stderr,
	}
}

func (session *Session) Run() error {
	if _, err := io.WriteString(session.stdout, clearScreen); err != nil {
		return fmt.Errorf("clear screen before starting %s: %w", Command, err)
	}
	command := exec.Command(Command, session.path)
	command.Stdin = session.stdin
	command.Stdout = session.stdout
	command.Stderr = session.stderr
	runErr := command.Run()
	_, clearErr := io.WriteString(session.stdout, clearScreen)
	if clearErr != nil {
		clearErr = fmt.Errorf("clear screen after closing %s: %w", Command, clearErr)
	}
	return errors.Join(runErr, clearErr)
}

func (session *Session) SetStdin(input io.Reader) {
	session.stdin = input
}

func (session *Session) SetStdout(output io.Writer) {
	session.stdout = output
}

func (session *Session) SetStderr(output io.Writer) {
	session.stderr = output
}
