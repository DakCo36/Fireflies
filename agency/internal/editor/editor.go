package editor

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
)

const Command = "hx"

const clearScreen = "\x1b[2J\x1b[H"

const viewLanguages = `[[language]]
name = "markdown"
soft-wrap = { enable = true, wrap-at-text-width = false }

[[language]]
name = "diff"
soft-wrap = { enable = true, wrap-at-text-width = false }
`

type Session struct {
	path        string
	cleanupPath string
	viewName    string
	viewContent []byte
	workingDir  string
	stdin       io.Reader
	stdout      io.Writer
	stderr      io.Writer
}

func Require() error {
	if _, err := exec.LookPath(Command); err != nil {
		return fmt.Errorf("required editor %q is not available in PATH: %w", Command, err)
	}
	return nil
}

func Open(path string) *Session {
	return newSession(path)
}

func View(path string) (*Session, error) {
	content, err := os.ReadFile(path)
	if err != nil {
		return nil, fmt.Errorf("read file for viewing %s: %w", path, err)
	}
	return ViewContent(filepath.Base(path), content)
}

func ViewContent(filename string, content []byte) (*Session, error) {
	filename = filepath.Base(filename)
	if filename == "." || filename == string(filepath.Separator) || filename == "" {
		filename = "view.txt"
	}
	session := newSession("")
	session.viewName = filename
	session.viewContent = append([]byte(nil), content...)
	return session, nil
}

func newSession(path string) *Session {
	return &Session{
		path:   path,
		stdin:  os.Stdin,
		stdout: os.Stdout,
		stderr: os.Stderr,
	}
}

func (session *Session) Run() (runError error) {
	if session.viewName != "" {
		if err := session.prepareView(); err != nil {
			return err
		}
	}
	if session.cleanupPath != "" {
		defer func() {
			if err := os.RemoveAll(session.cleanupPath); err != nil {
				runError = errors.Join(runError, fmt.Errorf("remove temporary view directory: %w", err))
			}
		}()
	}
	if _, err := io.WriteString(session.stdout, clearScreen); err != nil {
		return fmt.Errorf("clear screen before starting %s: %w", Command, err)
	}
	arguments := []string{session.path}
	if session.workingDir != "" {
		arguments = []string{"--working-dir", session.workingDir, session.path}
	}
	command := exec.Command(Command, arguments...)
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

func (session *Session) prepareView() error {
	directory, err := os.MkdirTemp("", "agency-view-")
	if err != nil {
		return fmt.Errorf("create temporary view directory: %w", err)
	}
	path := filepath.Join(directory, session.viewName)
	if err := os.WriteFile(path, session.viewContent, 0o600); err != nil {
		_ = os.RemoveAll(directory)
		return fmt.Errorf("write temporary view file: %w", err)
	}
	if err := os.Chmod(path, 0o444); err != nil {
		_ = os.RemoveAll(directory)
		return fmt.Errorf("make temporary view file read-only: %w", err)
	}
	configurationDirectory := filepath.Join(directory, ".helix")
	if err := os.Mkdir(configurationDirectory, 0o700); err != nil {
		_ = os.RemoveAll(directory)
		return fmt.Errorf("create temporary Helix configuration directory: %w", err)
	}
	configurationPath := filepath.Join(configurationDirectory, "languages.toml")
	if err := os.WriteFile(configurationPath, []byte(viewLanguages), 0o444); err != nil {
		_ = os.RemoveAll(directory)
		return fmt.Errorf("write temporary Helix configuration: %w", err)
	}
	session.path = path
	session.cleanupPath = directory
	session.workingDir = directory
	return nil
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
