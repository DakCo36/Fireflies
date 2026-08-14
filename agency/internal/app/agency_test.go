package app_test

import (
	"os"
	"path/filepath"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

func TestLoadCombinesConfiguredSourcesAndAgentTargets(t *testing.T) {
	root := t.TempDir()
	instructions := filepath.Join(root, "Instructions")
	skills := filepath.Join(root, "Skills")
	for _, directory := range []string{instructions, skills} {
		if err := os.MkdirAll(directory, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	writeInstruction(t, filepath.Join(instructions, "git.md"), "Git")
	writeSkill(t, filepath.Join(skills, "review"), "review")

	loaded, err := app.Load(config.Config{
		InstructionSources: []config.NamedPath{{Name: "workspace", Path: instructions}},
		SkillSources:       []config.NamedPath{{Name: "personal", Path: skills}},
		Agents: []config.Agent{{
			ID:              "codex",
			Name:            "Codex",
			SkillPath:       filepath.Join(root, "runtime", "skills"),
			InstructionPath: filepath.Join(root, "runtime", "AGENTS.md"),
		}},
	})
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}
	if len(loaded.Agents.Items) != 1 || loaded.Agents.Items[0].Summaries[0].SourceName != "workspace" {
		t.Fatalf("agents = %#v", loaded.Agents.Items)
	}
	_, rows, err := loaded.Skills.Rows()
	if err != nil || rows[0].DisplayName != "personal:review" {
		t.Fatalf("skill rows = %#v, error = %v", rows, err)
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
	writeInstruction(t, path, "Git")
	loaded, err := app.Load(config.Config{
		SkillSources:       []config.NamedPath{{Name: "skills", Path: skills}},
		InstructionSources: []config.NamedPath{{Name: "instructions", Path: instructions}},
		Agents: []config.Agent{{
			ID:              "codex",
			Name:            "Codex",
			SkillPath:       filepath.Join(root, "runtime"),
			InstructionPath: filepath.Join(root, "AGENTS.md"),
		}},
	})
	if err != nil {
		t.Fatal(err)
	}
	writeInstruction(t, path, "Git Workflow")
	if err := loaded.Reload(); err != nil {
		t.Fatal(err)
	}
	if got := loaded.Agents.Items[0].Summaries[0].Heading; got != "Git Workflow" {
		t.Fatalf("reloaded heading = %q", got)
	}
}

func writeInstruction(t *testing.T, path, title string) {
	t.Helper()
	content := "---\ntitle: " + title + "\ndescription: Use Git\n---\n\nBody\n"
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func writeSkill(t *testing.T, directory, name string) {
	t.Helper()
	if err := os.MkdirAll(directory, 0o755); err != nil {
		t.Fatal(err)
	}
	content := "---\nname: " + name + "\ndescription: Test\n---\n"
	if err := os.WriteFile(filepath.Join(directory, "SKILL.md"), []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}
