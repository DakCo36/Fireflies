package config_test

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

func TestResolveExplicitHomeOverridesEnvironment(t *testing.T) {
	environmentHome := t.TempDir()
	explicitHome := t.TempDir()
	t.Setenv("AGENCY_HOME", environmentHome)

	resolved, err := config.Resolve(config.Options{
		Home:       explicitHome,
		NoUpstream: true,
	})
	if err != nil {
		t.Fatalf("Resolve() error = %v", err)
	}

	want := filepath.Join(explicitHome, "Skills")
	if resolved.SkillSource != want {
		t.Fatalf("SkillSource = %q, want %q", resolved.SkillSource, want)
	}
}

func TestParseNamedPath(t *testing.T) {
	parsed, err := config.ParseNamedPath("Codex=/tmp/codex")
	if err != nil {
		t.Fatalf("ParseNamedPath() error = %v", err)
	}

	if parsed.Name != "Codex" || parsed.Path != "/tmp/codex" {
		t.Fatalf("ParseNamedPath() = %#v", parsed)
	}
}

func TestResolveExplicitSourcesWithoutHome(t *testing.T) {
	workingDirectory := t.TempDir()
	skillSource := filepath.Join(workingDirectory, "skills")
	instructionSource := filepath.Join(workingDirectory, "instructions")

	resolved, err := config.Resolve(config.Options{
		SkillSource:       skillSource,
		InstructionSource: instructionSource,
		NoUpstream:        true,
	})
	if err != nil {
		t.Fatalf("Resolve() error = %v", err)
	}

	if resolved.SkillSource != skillSource {
		t.Fatalf("SkillSource = %q, want %q", resolved.SkillSource, skillSource)
	}
	if resolved.InstructionSource != instructionSource {
		t.Fatalf("InstructionSource = %q, want %q", resolved.InstructionSource, instructionSource)
	}
}

func TestResolvePreservesRelativePathComponents(t *testing.T) {
	workingDirectory, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	configuration, err := config.Resolve(config.Options{
		SkillSource:       "./fixtures/../Skills",
		InstructionSource: "./Instructions",
		NoUpstream:        true,
	})
	if err != nil {
		t.Fatal(err)
	}
	want := workingDirectory + string(filepath.Separator) + "./fixtures/../Skills"
	if configuration.SkillSource != want {
		t.Fatalf("SkillSource = %q, want %q", configuration.SkillSource, want)
	}
}

func TestResolveDefaultPathsAndOrder(t *testing.T) {
	home := t.TempDir()

	resolved, err := config.Resolve(config.Options{Home: home})
	if err != nil {
		t.Fatalf("Resolve() error = %v", err)
	}

	if got := names(resolved.UpstreamSkillSources); !reflect.DeepEqual(got, []string{"matt-pocock"}) {
		t.Fatalf("upstream names = %v", got)
	}
	if got := names(resolved.SkillTargets); !reflect.DeepEqual(got, []string{"Claude", "Codex", "Gemini", "Agent"}) {
		t.Fatalf("skill target names = %v", got)
	}
	if got := names(resolved.Agents); !reflect.DeepEqual(got, []string{"Claude", "Codex", "Gemini", "OpenCode", "Pi.dev"}) {
		t.Fatalf("agent names = %v", got)
	}
	if resolved.UpstreamSkillSources[0].Path != filepath.Join(home, "Upstream", "matt-pocock-skills") {
		t.Fatalf("upstream path = %q", resolved.UpstreamSkillSources[0].Path)
	}
}

func TestResolveDisablesUpstreamSources(t *testing.T) {
	resolved, err := config.Resolve(config.Options{
		Home:       t.TempDir(),
		NoUpstream: true,
	})
	if err != nil {
		t.Fatalf("Resolve() error = %v", err)
	}

	if len(resolved.UpstreamSkillSources) != 0 {
		t.Fatalf("UpstreamSkillSources = %v, want none", resolved.UpstreamSkillSources)
	}
}

func TestResolveUsesCustomNamedPaths(t *testing.T) {
	root := t.TempDir()
	resolved, err := config.Resolve(config.Options{
		SkillSource:       filepath.Join(root, "skills"),
		InstructionSource: filepath.Join(root, "instructions"),
		UpstreamSkillSources: []config.NamedPath{{
			Name: "Upstream",
			Path: filepath.Join(root, "upstream"),
		}},
		SkillTargets: []config.NamedPath{{
			Name: "Runtime",
			Path: filepath.Join(root, "runtime"),
		}},
		Agents: []config.NamedPath{{
			Name: "Test",
			Path: filepath.Join(root, "AGENTS.md"),
		}},
		CursorRulesTargets: []config.NamedPath{{
			Name: "Project Cursor",
			Path: filepath.Join(root, "project", ".cursor", "rules"),
		}},
	})
	if err != nil {
		t.Fatalf("Resolve() error = %v", err)
	}

	if got := names(resolved.UpstreamSkillSources); !reflect.DeepEqual(got, []string{"Upstream"}) {
		t.Fatalf("upstream names = %v", got)
	}
	if got := names(resolved.SkillTargets); !reflect.DeepEqual(got, []string{"Runtime"}) {
		t.Fatalf("skill target names = %v", got)
	}
	if got := names(resolved.Agents); !reflect.DeepEqual(got, []string{"Test"}) {
		t.Fatalf("agent names = %v", got)
	}
	if got := names(resolved.CursorRulesTargets); !reflect.DeepEqual(got, []string{"Project Cursor"}) {
		t.Fatalf("Cursor rule target names = %v", got)
	}
	wantCursorPath := filepath.Join(root, "project", ".cursor", "rules")
	if resolved.CursorRulesTargets[0].Path != wantCursorPath {
		t.Fatalf("Cursor rule target path = %q, want %q", resolved.CursorRulesTargets[0].Path, wantCursorPath)
	}
}

func TestResolveExpandsTildeFromUserHome(t *testing.T) {
	userHome := t.TempDir()
	t.Setenv("HOME", userHome)

	resolved, err := config.Resolve(config.Options{
		Home:       "~/agency",
		NoUpstream: true,
	})
	if err != nil {
		t.Fatalf("Resolve() error = %v", err)
	}

	want := filepath.Join(userHome, "agency", "Skills")
	if resolved.SkillSource != want {
		t.Fatalf("SkillSource = %q, want %q", resolved.SkillSource, want)
	}
}

func TestResolveIncludesCodexSystemAfterConfiguredTargets(t *testing.T) {
	userHome := t.TempDir()
	t.Setenv("HOME", userHome)
	resolved, err := config.Resolve(config.Options{
		Home:               t.TempDir(),
		NoUpstream:         true,
		IncludeCodexSystem: true,
	})
	if err != nil {
		t.Fatalf("Resolve() error = %v", err)
	}

	if got := names(resolved.SkillTargets); !reflect.DeepEqual(got, []string{"Claude", "Codex", "Gemini", "Agent", "Codex System"}) {
		t.Fatalf("skill target names = %v", got)
	}
	want := filepath.Join(userHome, ".codex", "skills", ".system")
	if resolved.SkillTargets[4].Path != want {
		t.Fatalf("Codex System path = %q, want %q", resolved.SkillTargets[4].Path, want)
	}
}

func names(paths []config.NamedPath) []string {
	values := make([]string, len(paths))
	for index, path := range paths {
		values[index] = path.Name
	}
	return values
}
