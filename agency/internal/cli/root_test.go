package cli_test

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/cli"
)

func TestExecuteJSONMatchesRustParityFixture(t *testing.T) {
	parityRoot, err := filepath.Abs(filepath.Join("..", "..", "testdata", "parity"))
	if err != nil {
		t.Fatal(err)
	}
	var stdout, stderr bytes.Buffer

	exitCode := cli.Execute([]string{
		"--home", filepath.Join(parityRoot, "home"),
		"--no-upstream",
		"--target", "Runtime=" + filepath.Join(parityRoot, "runtime"),
		"--agents-target", "Parity=" + filepath.Join(parityRoot, "AGENTS.md"),
		"--json",
	}, &stdout, &stderr, nil)

	wantBytes, err := os.ReadFile(filepath.Join(parityRoot, "golden", "report.json"))
	if err != nil {
		t.Fatal(err)
	}
	want := strings.ReplaceAll(string(wantBytes), "{{ROOT}}", filepath.ToSlash(parityRoot))
	if exitCode != 0 || stdout.String() != want || stderr.Len() != 0 {
		t.Fatalf("Execute() exit = %d\nstdout:\n%sstderr:\n%s", exitCode, stdout.String(), stderr.String())
	}
}

func TestExecuteMissingSourcePrintsReportAndReturnsTwo(t *testing.T) {
	home := t.TempDir()
	var stdout, stderr bytes.Buffer

	exitCode := cli.Execute([]string{
		"--home", home,
		"--no-upstream",
		"--target", "Runtime=" + filepath.Join(home, "runtime"),
		"--agents-target", "Parity=" + filepath.Join(home, "AGENTS.md"),
		"--json",
	}, &stdout, &stderr, nil)

	if exitCode != 2 {
		t.Fatalf("exit code = %d, want 2", exitCode)
	}
	if !strings.Contains(stdout.String(), `"exists": false`) {
		t.Fatalf("stdout missing source status:\n%s", stdout.String())
	}
	for _, field := range []string{`"stale": []`, `"missing": []`, `"extra": []`} {
		if !strings.Contains(stdout.String(), field) {
			t.Fatalf("stdout missing empty array %s:\n%s", field, stdout.String())
		}
	}
	if stderr.Len() != 0 {
		t.Fatalf("stderr = %q", stderr.String())
	}
}

func TestExecuteHelpMatchesRust(t *testing.T) {
	var stdout, stderr bytes.Buffer
	t.Setenv("AGENCY_HOME", "")

	exitCode := cli.Execute([]string{"--help"}, &stdout, &stderr, nil)

	want, err := os.ReadFile(filepath.Join("..", "..", "testdata", "parity", "golden", "help.txt"))
	if err != nil {
		t.Fatal(err)
	}
	if exitCode != 0 || stderr.Len() != 0 || stdout.String() != string(want) {
		t.Fatalf("help exit=%d stderr=%q\ngot:\n%s\nwant:\n%s", exitCode, stderr.String(), stdout.String(), want)
	}
}

func TestExecuteVersionMatchesRust(t *testing.T) {
	for _, argument := range []string{"--version", "-V"} {
		t.Run(argument, func(t *testing.T) {
			var stdout, stderr bytes.Buffer
			exitCode := cli.Execute([]string{argument}, &stdout, &stderr, nil)
			if exitCode != 0 || stdout.String() != "agency 0.0.1\n" || stderr.Len() != 0 {
				t.Fatalf("exit=%d stdout=%q stderr=%q", exitCode, stdout.String(), stderr.String())
			}
		})
	}
}

func TestExecuteReportsMissingHome(t *testing.T) {
	t.Setenv("AGENCY_HOME", "")
	var stdout, stderr bytes.Buffer
	exitCode := cli.Execute(nil, &stdout, &stderr, nil)
	if exitCode != 1 || stdout.Len() != 0 || stderr.String() != "Error: --home or $AGENCY_HOME is required when source paths are not provided\n" {
		t.Fatalf("exit=%d stdout=%q stderr=%q", exitCode, stdout.String(), stderr.String())
	}
}

func TestExecuteOutputPriorityAndTUIOverride(t *testing.T) {
	parityRoot, err := filepath.Abs(filepath.Join("..", "..", "testdata", "parity"))
	if err != nil {
		t.Fatal(err)
	}
	base := []string{
		"--home", filepath.Join(parityRoot, "home"),
		"--no-upstream",
		"--target", "Runtime=" + filepath.Join(parityRoot, "runtime"),
		"--agents-target", "Parity=" + filepath.Join(parityRoot, "AGENTS.md"),
	}

	t.Run("JSON before list and markdown", func(t *testing.T) {
		var stdout, stderr bytes.Buffer
		arguments := append(append([]string(nil), base...), "--json", "--list", "--markdown")
		if exitCode := cli.Execute(arguments, &stdout, &stderr, nil); exitCode != 0 || !strings.HasPrefix(stdout.String(), "{\n") {
			t.Fatalf("exit=%d stdout=%q stderr=%q", exitCode, stdout.String(), stderr.String())
		}
	})

	for _, test := range []struct {
		name      string
		arguments []string
	}{
		{name: "default", arguments: base},
		{name: "explicit", arguments: append(append([]string(nil), base...), "--json", "--tui")},
	} {
		t.Run("TUI "+test.name, func(t *testing.T) {
			var stdout, stderr bytes.Buffer
			started := false
			startTUI := func(*app.Agency) error {
				started = true
				return nil
			}
			exitCode := cli.Execute(test.arguments, &stdout, &stderr, startTUI)
			if exitCode != 0 || !started || stdout.Len() != 0 || stderr.Len() != 0 {
				t.Fatalf("exit=%d started=%v stdout=%q stderr=%q", exitCode, started, stdout.String(), stderr.String())
			}
		})
	}
}

func TestExecutePassesCursorRulesTargetsToTUI(t *testing.T) {
	root := t.TempDir()
	instructions := filepath.Join(root, "Instructions")
	if err := os.MkdirAll(instructions, 0o755); err != nil {
		t.Fatal(err)
	}
	content := "---\ntitle: Git Convention\ndescription: Use when committing\n---\n\nBody\n"
	if err := os.WriteFile(filepath.Join(instructions, "git-convention.md"), []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
	cursorRules := filepath.Join(root, "project", ".cursor", "rules")
	var captured *app.Agency
	startTUI := func(agency *app.Agency) error {
		captured = agency
		return nil
	}
	var stdout, stderr bytes.Buffer

	exitCode := cli.Execute([]string{
		"--source", filepath.Join(root, "Skills"),
		"--agents-source", instructions,
		"--no-upstream",
		"--cursor-rules-target", "Project=" + cursorRules,
	}, &stdout, &stderr, startTUI)

	if exitCode != 0 || captured == nil {
		t.Fatalf("exit=%d captured=%v stderr=%q", exitCode, captured != nil, stderr.String())
	}
	if len(captured.Config.CursorRulesTargets) != 1 || captured.Config.CursorRulesTargets[0].Path != cursorRules {
		t.Fatalf("CursorRulesTargets = %#v", captured.Config.CursorRulesTargets)
	}
	if len(captured.Agents.Items) != 6 || string(captured.Agents.Items[5].Mode) != "CursorRules" {
		t.Fatalf("Agents = %#v", captured.Agents.Items)
	}
}
