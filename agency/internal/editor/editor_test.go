package editor_test

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/editor"
)

func TestOpenClearsScreenBeforeAndAfterHelix(t *testing.T) {
	directory := t.TempDir()
	if err := os.WriteFile(filepath.Join(directory, "hx"), []byte("#!/bin/sh\nprintf '%s' \"$1\"\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", directory)
	var stdout bytes.Buffer

	command := editor.Open("rule.md")
	command.SetStdout(&stdout)
	if err := command.Run(); err != nil {
		t.Fatal(err)
	}

	if want := "\x1b[2J\x1b[Hrule.md\x1b[2J\x1b[H"; stdout.String() != want {
		t.Fatalf("editor output = %q, want %q", stdout.String(), want)
	}
}

func TestRequireChecksHelixInPath(t *testing.T) {
	directory := t.TempDir()
	writeFakeHelix(t, directory, "#!/bin/sh\n")
	t.Setenv("PATH", directory)
	if err := editor.Require(); err != nil {
		t.Fatalf("Require() error = %v", err)
	}

	t.Setenv("PATH", t.TempDir())
	if err := editor.Require(); err == nil || !strings.Contains(err.Error(), `required editor "hx"`) {
		t.Fatalf("Require() error = %v, want missing Helix error", err)
	}
}

func TestViewReportsMissingSource(t *testing.T) {
	_, err := editor.View(filepath.Join(t.TempDir(), "missing.md"))
	if err == nil || !strings.Contains(err.Error(), "read file for viewing") {
		t.Fatalf("View() error = %v, want read failure", err)
	}
}

func TestViewReportsHelixFailureAndStillClearsScreen(t *testing.T) {
	directory := t.TempDir()
	writeFakeHelix(t, directory, "#!/bin/sh\nexit 7\n")
	t.Setenv("PATH", directory)
	var stdout bytes.Buffer

	command, err := editor.ViewContent("rule.md", []byte("content"))
	if err != nil {
		t.Fatal(err)
	}
	command.SetStdout(&stdout)
	if err := command.Run(); err == nil || !strings.Contains(err.Error(), "exit status 7") {
		t.Fatalf("Run() error = %v, want Helix failure", err)
	}
	if want := "\x1b[2J\x1b[H\x1b[2J\x1b[H"; stdout.String() != want {
		t.Fatalf("editor output = %q, want %q", stdout.String(), want)
	}
}

func TestSessionForwardsInputAndErrorOutput(t *testing.T) {
	directory := t.TempDir()
	writeFakeHelix(t, directory, "#!/bin/sh\n/bin/cat\nprintf 'warning' >&2\n")
	t.Setenv("PATH", directory)
	var stdout bytes.Buffer
	var stderr bytes.Buffer

	command := editor.Open("rule.md")
	command.SetStdin(strings.NewReader("input"))
	command.SetStdout(&stdout)
	command.SetStderr(&stderr)
	if err := command.Run(); err != nil {
		t.Fatal(err)
	}

	if !strings.Contains(stdout.String(), "input") {
		t.Fatalf("stdout = %q, want forwarded input", stdout.String())
	}
	if stderr.String() != "warning" {
		t.Fatalf("stderr = %q, want warning", stderr.String())
	}
}

func TestSessionReportsScreenClearFailures(t *testing.T) {
	directory := t.TempDir()
	writeFakeHelix(t, directory, "#!/bin/sh\n")
	t.Setenv("PATH", directory)

	before := editor.Open("rule.md")
	before.SetStdout(failingWriter{})
	if err := before.Run(); err == nil || !strings.Contains(err.Error(), "clear screen before") {
		t.Fatalf("Run() error = %v, want initial clear failure", err)
	}

	after := editor.Open("rule.md")
	after.SetStdout(&failAfterFirstWriter{})
	if err := after.Run(); err == nil || !strings.Contains(err.Error(), "clear screen after") {
		t.Fatalf("Run() error = %v, want final clear failure", err)
	}
}

func TestViewOpensReadOnlyTemporaryCopyAndRemovesIt(t *testing.T) {
	directory := t.TempDir()
	source := filepath.Join(directory, "rule.md")
	if err := os.WriteFile(source, []byte("original"), 0o644); err != nil {
		t.Fatal(err)
	}
	writeFakeHelix(t, directory, "#!/bin/sh\nprintf '%s\\n' \"$3\"\nif [ -w \"$3\" ]; then printf 'writable\\n'; else printf 'readonly\\n'; fi\n/bin/chmod 600 \"$3\"\nprintf 'changed' > \"$3\"\n")
	t.Setenv("PATH", directory)
	var stdout bytes.Buffer

	command, err := editor.View(source)
	if err != nil {
		t.Fatal(err)
	}
	command.SetStdout(&stdout)
	if err := command.Run(); err != nil {
		t.Fatal(err)
	}

	lines := strings.Split(stdout.String(), "\n")
	if len(lines) < 3 || lines[1] != "readonly" {
		t.Fatalf("viewer output = %q, want readonly temporary file", stdout.String())
	}
	temporaryPath := strings.TrimPrefix(lines[0], "\x1b[2J\x1b[H")
	if filepath.Base(temporaryPath) != "rule.md" {
		t.Fatalf("temporary filename = %q, want rule.md", filepath.Base(temporaryPath))
	}
	if _, err := os.Stat(temporaryPath); !os.IsNotExist(err) {
		t.Fatalf("temporary view file still exists: %v", err)
	}
	content, err := os.ReadFile(source)
	if err != nil {
		t.Fatal(err)
	}
	if string(content) != "original" {
		t.Fatalf("source content = %q, want original", content)
	}
}

func TestViewContentUsesRequestedExtension(t *testing.T) {
	directory := t.TempDir()
	writeFakeHelix(t, directory, "#!/bin/sh\nprintf '%s\\n' \"$3\"\n/bin/cat \"$3\"\n")
	t.Setenv("PATH", directory)
	var stdout bytes.Buffer

	command, err := editor.ViewContent("rule.diff", []byte("--- Agent\n+++ Home\n"))
	if err != nil {
		t.Fatal(err)
	}
	command.SetStdout(&stdout)
	if err := command.Run(); err != nil {
		t.Fatal(err)
	}

	output := stdout.String()
	if !strings.Contains(output, string(filepath.Separator)+"rule.diff\n") {
		t.Fatalf("viewer did not preserve diff filename: %q", output)
	}
	if !strings.Contains(output, "--- Agent\n+++ Home\n") {
		t.Fatalf("viewer content missing: %q", output)
	}
}

func TestViewEnablesSoftWrapInTemporaryWorkspace(t *testing.T) {
	directory := t.TempDir()
	writeFakeHelix(t, directory, "#!/bin/sh\nprintf 'args:%s|%s|%s\\n' \"$1\" \"$2\" \"$3\"\n/bin/cat \"$2/.helix/languages.toml\"\n")
	t.Setenv("PATH", directory)
	var stdout bytes.Buffer

	command, err := editor.ViewContent("rule.md", []byte("content"))
	if err != nil {
		t.Fatal(err)
	}
	command.SetStdout(&stdout)
	if err := command.Run(); err != nil {
		t.Fatal(err)
	}

	output := stdout.String()
	if !strings.Contains(output, "args:--working-dir|") {
		t.Fatalf("viewer did not use temporary workspace: %q", output)
	}
	for _, expected := range []string{`name = "markdown"`, `name = "diff"`, "enable = true"} {
		if !strings.Contains(output, expected) {
			t.Fatalf("soft-wrap config missing %q: %q", expected, output)
		}
	}
}

func writeFakeHelix(t *testing.T, directory, content string) {
	t.Helper()
	if err := os.WriteFile(filepath.Join(directory, "hx"), []byte(content), 0o755); err != nil {
		t.Fatal(err)
	}
}

type failingWriter struct{}

func (failingWriter) Write([]byte) (int, error) {
	return 0, errors.New("write failed")
}

type failAfterFirstWriter struct {
	writes int
}

func (writer *failAfterFirstWriter) Write(content []byte) (int, error) {
	writer.writes++
	if writer.writes > 1 {
		return 0, errors.New("write failed")
	}
	return len(content), nil
}
