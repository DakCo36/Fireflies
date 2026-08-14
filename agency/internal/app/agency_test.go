package app_test

import (
	"os"
	"path/filepath"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

func TestLoadCombinesAgentsSkillsAndReport(t *testing.T) {
	parityRoot, err := filepath.Abs(filepath.Join("..", "..", "testdata", "parity"))
	if err != nil {
		t.Fatal(err)
	}
	loaded, err := app.Load(config.Config{
		SkillSource:       filepath.Join(parityRoot, "home", "Skills"),
		SkillTargets:      []config.NamedPath{{Name: "Runtime", Path: filepath.Join(parityRoot, "runtime")}},
		InstructionSource: filepath.Join(parityRoot, "home", "Instructions"),
		Agents:            []config.NamedPath{{Name: "Parity", Path: filepath.Join(parityRoot, "AGENTS.md")}},
	})
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}

	if len(loaded.Agents.Items) != 1 {
		t.Fatalf("agents = %v", loaded.Agents.Items)
	}
	if loaded.Report.Source.SkillCount != 4 {
		t.Fatalf("source report = %#v", loaded.Report.Source)
	}
	if loaded.Report.Targets["Runtime"].StaleCount != 1 {
		t.Fatalf("runtime report = %#v", loaded.Report.Targets["Runtime"])
	}
}

func TestReloadRefreshesInstructions(t *testing.T) {
	root := t.TempDir()
	skills := filepath.Join(root, "Skills")
	instructions := filepath.Join(root, "Instructions")
	for _, directory := range []string{skills, instructions} {
		if err := os.MkdirAll(directory, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	path := filepath.Join(instructions, "git.md")
	writeInstruction := func(title string) {
		t.Helper()
		content := "---\ntitle: " + title + "\ndescription: Use Git\n---\n\nBody\n"
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	writeInstruction("Git")
	loaded, err := app.Load(config.Config{
		SkillSource:       skills,
		SkillTargets:      []config.NamedPath{{Name: "Runtime", Path: filepath.Join(root, "runtime")}},
		InstructionSource: instructions,
		Agents:            []config.NamedPath{{Name: "Codex", Path: filepath.Join(root, "AGENTS.md")}},
	})
	if err != nil {
		t.Fatal(err)
	}
	writeInstruction("Git Workflow")
	if err := loaded.Reload(); err != nil {
		t.Fatal(err)
	}
	if got := loaded.Agents.Items[0].Summaries[0].Heading; got != "Git Workflow" {
		t.Fatalf("reloaded heading = %q", got)
	}
}
