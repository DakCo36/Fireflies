package cli

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/usage"
)

func TestExecuteLoadsDefaultConfigurationAndStartsTUI(t *testing.T) {
	installTestHelix(t)
	home := t.TempDir()
	t.Setenv("HOME", home)
	writeCLIConfig(t, filepath.Join(home, ".agency.yaml"))
	var captured *app.Agency

	code := Execute(nil, &bytes.Buffer{}, &bytes.Buffer{}, func(loaded *app.Agency) error {
		captured = loaded
		return nil
	})

	if code != 0 || captured == nil {
		t.Fatalf("Execute() code = %d, captured = %#v", code, captured)
	}
	if len(captured.Config.Agents) != 1 || captured.Config.Agents[0].ID != "codex" {
		t.Fatalf("config agents = %#v", captured.Config.Agents)
	}
}

func TestExecuteUsesExplicitConfiguration(t *testing.T) {
	installTestHelix(t)
	home := t.TempDir()
	t.Setenv("HOME", home)
	path := filepath.Join(t.TempDir(), "work.yaml")
	writeCLIConfig(t, path)
	called := false

	code := Execute([]string{"--config", path}, &bytes.Buffer{}, &bytes.Buffer{}, func(*app.Agency) error {
		called = true
		return nil
	})

	if code != 0 || !called {
		t.Fatalf("Execute() code = %d, called = %v", code, called)
	}
}

func TestExecuteHelpAndVersionDoNotRequireConfiguration(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("PATH", t.TempDir())
	tests := []struct {
		args []string
		want string
	}{
		{args: []string{"--help"}, want: "--config <CONFIG>"},
		{args: []string{"--version"}, want: "agency 0.0.1"},
	}
	for _, test := range tests {
		var stdout bytes.Buffer
		if code := Execute(test.args, &stdout, &bytes.Buffer{}, nil); code != 0 {
			t.Fatalf("Execute(%v) code = %d", test.args, code)
		}
		if !strings.Contains(stdout.String(), test.want) {
			t.Fatalf("stdout = %q, want %q", stdout.String(), test.want)
		}
	}
}

func TestExecuteCollectsClaudeStatusLineWithoutConfigurationOrHelix(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("PATH", t.TempDir())
	input := strings.NewReader(`{"rate_limits":{"five_hour":{"used_percentage":25,"resets_at":1786903200}}}`)
	var stdout bytes.Buffer
	var stderr bytes.Buffer

	code := ExecuteWithInput([]string{"usage", "collect", "claude"}, input, &stdout, &stderr, nil)

	if code != 0 {
		t.Fatalf("ExecuteWithInput() code = %d, stderr = %q", code, stderr.String())
	}
	if stdout.Len() != 0 {
		t.Fatalf("stdout = %q", stdout.String())
	}
	path, err := usage.DefaultStatusLineCachePath("claude")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("statusline cache: %v", err)
	}
}

func TestExecuteRejectsMissingHelixBeforeConfiguration(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	t.Setenv("PATH", t.TempDir())
	var stderr bytes.Buffer

	code := Execute(nil, &bytes.Buffer{}, &stderr, func(*app.Agency) error { return nil })

	if code == 0 {
		t.Fatal("Execute() succeeded without hx")
	}
	if !strings.Contains(stderr.String(), `required editor "hx" is not available in PATH`) {
		t.Fatalf("stderr = %q", stderr.String())
	}
	if strings.Contains(stderr.String(), "load configuration") {
		t.Fatalf("configuration was checked before hx: %q", stderr.String())
	}
}

func TestExecuteRejectsMissingConfiguration(t *testing.T) {
	installTestHelix(t)
	home := t.TempDir()
	t.Setenv("HOME", home)
	tests := []struct {
		name string
		args []string
		want string
	}{
		{name: "default missing", want: "load configuration"},
		{name: "explicit missing", args: []string{"--config", filepath.Join(home, "missing.yaml")}, want: "load configuration"},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			var stderr bytes.Buffer
			if code := Execute(test.args, &bytes.Buffer{}, &stderr, nil); code == 0 {
				t.Fatalf("Execute() code = %d", code)
			}
			if !strings.Contains(stderr.String(), test.want) {
				t.Fatalf("stderr = %q, want %q", stderr.String(), test.want)
			}
		})
	}
}

func TestExecuteRequiresTUIRunner(t *testing.T) {
	installTestHelix(t)
	home := t.TempDir()
	t.Setenv("HOME", home)
	writeCLIConfig(t, filepath.Join(home, ".agency.yaml"))
	var stderr bytes.Buffer
	if code := Execute(nil, &bytes.Buffer{}, &stderr, nil); code == 0 {
		t.Fatal("Execute() succeeded without TUI runner")
	}
	if !strings.Contains(stderr.String(), "TUI is not configured") {
		t.Fatalf("stderr = %q", stderr.String())
	}
}

func installTestHelix(t *testing.T) {
	t.Helper()
	directory := t.TempDir()
	if err := os.WriteFile(filepath.Join(directory, "hx"), nil, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", directory)
}

func writeCLIConfig(t *testing.T, path string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("rules: []\nskills: []\nagents: [codex]\n"), 0o644); err != nil {
		t.Fatal(err)
	}
}
