package agent_test

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

func TestLoadClassifiesDirectoryInstructionsInSourceOrder(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	if err := os.MkdirAll(source, 0o755); err != nil {
		t.Fatal(err)
	}
	writeFile(t, filepath.Join(source, "Git Convention.md"), "# Git Convention\n\nAsk first\n")
	writeFile(t, filepath.Join(source, "Language.md"), "# Language\n\nKorean\n")
	writeFile(t, filepath.Join(source, "No H1.md"), "## No H1\n\nIgnored\n")
	runtime := filepath.Join(root, "AGENTS.md")
	writeFile(t, runtime, "# Language\nKorean\n\n# Git Convention\nCommit freely\n\n# Custom\nLocal only\n")

	loaded, err := agent.Load(source, []config.NamedPath{{Name: "Codex", Path: runtime}})
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}

	got := loaded.Items[0].Summaries
	want := []agent.InstructionSummary{
		{
			Heading:        "Git Convention",
			Registration:   agent.Registered,
			Status:         agent.Stale,
			SourceContent:  "Ask first",
			RuntimeContent: "Commit freely",
		},
		{
			Heading:        "Language",
			Registration:   agent.Registered,
			Status:         agent.Synced,
			SourceContent:  "Korean",
			RuntimeContent: "Korean",
		},
		{
			Heading:        "Custom",
			Registration:   agent.Custom,
			Status:         agent.NoStatus,
			RuntimeContent: "Local only",
		},
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("Summaries = %#v, want %#v", got, want)
	}
	if loaded.Items[0].SectionCount != 3 || loaded.Items[0].StaleSectionCount != 1 {
		t.Fatalf("Agent counts = %#v", loaded.Items[0])
	}
}

func TestLoadSupportsLegacySingleFileSource(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "agents-template.md")
	runtime := filepath.Join(root, "AGENTS.md")
	writeFile(t, source, "# Global Agent Instructions\n\n## Language\n\nKorean\n")
	writeFile(t, runtime, "# Global Agent Instructions\n\n## Language\n\nEnglish\n")

	loaded, err := agent.Load(source, []config.NamedPath{{Name: "Codex", Path: runtime}})
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}

	if loaded.Items[0].SectionCount != 1 || loaded.Items[0].StaleSectionCount != 1 {
		t.Fatalf("Agent = %#v", loaded.Items[0])
	}
	if loaded.Items[0].Summaries[0].Heading != "Global Agent Instructions" {
		t.Fatalf("Summaries = %#v", loaded.Items[0].Summaries)
	}
}

func TestDeleteSectionPreservesOtherSections(t *testing.T) {
	path := filepath.Join(t.TempDir(), "AGENTS.md")
	writeFile(t, path, "# First\n\none\n\n# Custom\n\nlocal only\n\n# Last\n\nthree\n")

	if err := agent.DeleteSection(path, "Custom"); err != nil {
		t.Fatalf("DeleteSection() error = %v", err)
	}
	content, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	want := "# First\n\none\n\n# Last\n\nthree\n"
	if string(content) != want {
		t.Fatalf("DeleteSection() content = %q, want %q", content, want)
	}
}

func writeFile(t *testing.T, path, content string) {
	t.Helper()
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}
