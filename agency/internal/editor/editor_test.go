package editor_test

import (
	"bytes"
	"os"
	"path/filepath"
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
