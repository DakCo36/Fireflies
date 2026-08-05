package app_test

import (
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
