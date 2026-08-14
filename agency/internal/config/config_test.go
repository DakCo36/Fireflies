package config_test

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

func TestLoadReadsStrictConfigurationAndResolvesRuntimePaths(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	instructions := filepath.Join(home, "Instructions")
	skills := filepath.Join(home, "Skills")
	mustMkdir(t, instructions)
	mustMkdir(t, skills)
	path := writeConfig(t, home, `
instructions:
  - name: workspace
    path: Instructions
skills:
  - name: personal
    path: ~/Skills
agents:
  - claude
  - codex
  - antigravity
  - opencode
  - pi
`)

	loaded, err := config.Load(path)
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}
	if got := loaded.InstructionSources[0].Path; got != instructions {
		t.Fatalf("instruction path = %q, want %q", got, instructions)
	}
	if got := loaded.SkillSources[0].Path; got != skills {
		t.Fatalf("skill path = %q, want %q", got, skills)
	}
	want := []struct {
		id, skillPath, instructionPath string
	}{
		{"claude", ".claude/skills", ".claude/CLAUDE.md"},
		{"codex", ".codex/skills", ".codex/AGENTS.md"},
		{"antigravity", ".gemini/config/skills", ".gemini/GEMINI.md"},
		{"opencode", ".config/opencode/skills", ".config/opencode/AGENTS.md"},
		{"pi", ".pi/agent/skills", ".pi/agent/AGENTS.md"},
	}
	for index, agent := range loaded.Agents {
		if agent.ID != want[index].id {
			t.Fatalf("agent ID = %q, want %q", agent.ID, want[index].id)
		}
		if agent.SkillPath != filepath.Join(home, filepath.FromSlash(want[index].skillPath)) {
			t.Fatalf("agent skill path = %q", agent.SkillPath)
		}
		if agent.InstructionPath != filepath.Join(home, filepath.FromSlash(want[index].instructionPath)) {
			t.Fatalf("agent instruction path = %q", agent.InstructionPath)
		}
	}
}

func TestLoadAllowsEmptySourceLists(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	path := writeConfig(t, home, "instructions: []\nskills: []\nagents: [codex]\n")

	loaded, err := config.Load(path)
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}
	if len(loaded.InstructionSources) != 0 || len(loaded.SkillSources) != 0 {
		t.Fatalf("sources = %#v, %#v", loaded.InstructionSources, loaded.SkillSources)
	}
}

func TestLoadRejectsInvalidConfiguration(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	mustMkdir(t, filepath.Join(home, "source"))
	mustMkdir(t, filepath.Join(home, "source", "nested"))

	tests := []struct {
		name    string
		content string
		want    string
	}{
		{name: "unknown field", content: "skill: []\nagents: [codex]\n", want: "field skill not found"},
		{name: "missing agents", content: "skills: []\n", want: "agents must contain"},
		{name: "empty agents", content: "agents: []\n", want: "agents must contain"},
		{name: "unknown agent", content: "agents: [cursor]\n", want: "unsupported agent"},
		{name: "duplicate agent", content: "agents: [codex, codex]\n", want: "duplicate agent"},
		{name: "unsafe source name", content: "skills:\n  - name: 'bad:name'\n    path: source\nagents: [codex]\n", want: "invalid source name"},
		{name: "duplicate source name", content: "skills:\n  - name: same\n    path: source\n  - name: same\n    path: source/nested\nagents: [codex]\n", want: "duplicate source name"},
		{name: "overlapping source path", content: "skills:\n  - name: parent\n    path: source\n  - name: child\n    path: source/nested\nagents: [codex]\n", want: "overlapping source paths"},
		{name: "missing source", content: "instructions:\n  - name: missing\n    path: absent\nagents: [codex]\n", want: "source directory"},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			path := writeConfig(t, t.TempDir(), test.content)
			_, err := config.Load(path)
			if err == nil || !strings.Contains(err.Error(), test.want) {
				t.Fatalf("Load() error = %v, want containing %q", err, test.want)
			}
		})
	}
}

func TestLoadRequiresConfigurationFile(t *testing.T) {
	_, err := config.Load(filepath.Join(t.TempDir(), "missing.yaml"))
	if err == nil || !strings.Contains(err.Error(), "load configuration") {
		t.Fatalf("Load() error = %v", err)
	}
}

func TestDefaultPathUsesUserHome(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	path, err := config.DefaultPath()
	if err != nil {
		t.Fatalf("DefaultPath() error = %v", err)
	}
	if path != filepath.Join(home, ".agency.yaml") {
		t.Fatalf("DefaultPath() = %q", path)
	}
}

func writeConfig(t *testing.T, root, content string) string {
	t.Helper()
	path := filepath.Join(root, ".agency.yaml")
	if err := os.WriteFile(path, []byte(strings.TrimSpace(content)+"\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	return path
}

func mustMkdir(t *testing.T, path string) {
	t.Helper()
	if err := os.MkdirAll(path, 0o755); err != nil {
		t.Fatal(err)
	}
}
