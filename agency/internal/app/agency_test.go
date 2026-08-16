package app_test

import (
	"os"
	"path/filepath"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

func TestLoadCombinesConfiguredSourcesAndAgentTargets(t *testing.T) {
	root := t.TempDir()
	rules := filepath.Join(root, "Rules")
	skills := filepath.Join(root, "Skills")
	for _, directory := range []string{rules, skills} {
		if err := os.MkdirAll(directory, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	writeRule(t, filepath.Join(rules, "git.md"), "Git")
	writeSkill(t, filepath.Join(skills, "review"), "review")

	loaded, err := app.Load(config.Config{
		RuleSources:  []config.NamedPath{{Name: "workspace", Path: rules}},
		SkillSources: []config.NamedPath{{Name: "personal", Path: skills}},
		Agents: []config.Agent{{
			ID:        "codex",
			Name:      "Codex",
			SkillPath: filepath.Join(root, "runtime", "skills"),
			RulePath:  filepath.Join(root, "runtime", "AGENTS.md"),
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

func TestReloadRefreshesRules(t *testing.T) {
	root := t.TempDir()
	skills := filepath.Join(root, "Skills")
	rules := filepath.Join(root, "Rules")
	for _, directory := range []string{skills, rules} {
		if err := os.MkdirAll(directory, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	path := filepath.Join(rules, "git.md")
	writeRule(t, path, "Git")
	loaded, err := app.Load(config.Config{
		SkillSources: []config.NamedPath{{Name: "skills", Path: skills}},
		RuleSources:  []config.NamedPath{{Name: "rules", Path: rules}},
		Agents: []config.Agent{{
			ID:        "codex",
			Name:      "Codex",
			SkillPath: filepath.Join(root, "runtime"),
			RulePath:  filepath.Join(root, "AGENTS.md"),
		}},
	})
	if err != nil {
		t.Fatal(err)
	}
	writeRule(t, path, "Git Workflow")
	if err := loaded.Reload(); err != nil {
		t.Fatal(err)
	}
	if got := loaded.Agents.Items[0].Summaries[0].Heading; got != "Git Workflow" {
		t.Fatalf("reloaded heading = %q", got)
	}
}

func TestCompleteRuleEditReloadsRenamedRuleAndAgentStatus(t *testing.T) {
	root := t.TempDir()
	rules := filepath.Join(root, "Rules")
	skills := filepath.Join(root, "Skills")
	for _, directory := range []string{rules, skills} {
		if err := os.MkdirAll(directory, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	oldPath := filepath.Join(rules, "git.md")
	writeRule(t, oldPath, "Git")
	loaded, err := app.Load(config.Config{
		RuleSources: []config.NamedPath{{Name: "rules", Path: rules}},
		Agents: []config.Agent{{
			ID:        "codex",
			Name:      "Codex",
			SkillPath: filepath.Join(root, "runtime", "skills"),
			RulePath:  filepath.Join(root, "runtime", "AGENTS.md"),
		}},
	})
	if err != nil {
		t.Fatal(err)
	}
	if err := agent.SyncRule(loaded.Agents.Items[0], loaded.Agents.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	if err := loaded.Reload(); err != nil {
		t.Fatal(err)
	}
	edit, err := loaded.BeginRuleEdit(loaded.Rules[0])
	if err != nil {
		t.Fatal(err)
	}
	writeRule(t, oldPath, "Git Workflow")
	if err := loaded.CompleteRuleEdit(edit); err != nil {
		t.Fatalf("CompleteRuleEdit() error = %v", err)
	}
	if len(loaded.Rules) != 1 || loaded.Rules[0].Filename != "git-workflow.md" {
		t.Fatalf("Rules = %#v", loaded.Rules)
	}
	summary := loaded.Agents.Items[0].Summaries[0]
	if summary.Status != agent.Stale || summary.Registration != agent.Registered {
		t.Fatalf("Agent Rule = %#v", summary)
	}
}

func writeRule(t *testing.T, path, title string) {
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
