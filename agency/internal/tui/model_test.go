package tui_test

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	tea "charm.land/bubbletea/v2"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/tui"
)

func TestModelShowsConfiguredAgentsWithoutInstallationDetection(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	view := model.View().Content
	for _, value := range []string{"Agency (0.0.1)", "Agent", "Skills", "Instruction Path", "Sections", "Codex"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Agent view missing %q:\n%s", value, view)
		}
	}
}

func TestModelShowsSingleNamespacedSkillsTable(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key(tea.KeyTab))
	view := model.View().Content
	for _, value := range []string{"Skills — 1 sources", "personal:example", "Codex", "missing"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Skills view missing %q:\n%s", value, view)
		}
	}
}

func TestModelShowsNamespacedInstructionAndCopiesIt(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "workspace::Language") {
		t.Fatalf("instruction namespace missing:\n%s", model.View().Content)
	}
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "copy") {
		t.Fatalf("instruction action missing copy:\n%s", model.View().Content)
	}
	model = update(model, key(tea.KeyEnter))
	content, err := os.ReadFile(agency.Config.Agents[0].InstructionPath)
	if err != nil {
		t.Fatal(err)
	}
	for _, value := range []string{"<!-- agency:instructions:start -->", "# Language", "Read [Language]("} {
		if !strings.Contains(string(content), value) {
			t.Fatalf("runtime instruction missing %q:\n%s", value, content)
		}
	}
}

func TestModelCopiesMissingSkillFromSelectedAgentCell(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyTab))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "copy") {
		t.Fatalf("skill action missing copy:\n%s", model.View().Content)
	}
	model = update(model, key(tea.KeyEnter))
	runtime := filepath.Join(agency.Config.Agents[0].SkillPath, "example", "SKILL.md")
	if _, err := os.Stat(runtime); err != nil {
		t.Fatalf("runtime skill missing: %v", err)
	}
	if !strings.Contains(model.View().Content, "ok") {
		t.Fatalf("skill status did not reload:\n%s", model.View().Content)
	}
}

func TestModelConfirmsProviderOverwrite(t *testing.T) {
	agency := testAgency(t)
	runtime := filepath.Join(agency.Config.Agents[0].SkillPath, "example")
	writeSkill(t, runtime, "example", "old")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyTab))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "overwrite") {
		t.Fatalf("overwrite action missing:\n%s", model.View().Content)
	}
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "Codex:example") || !strings.Contains(model.View().Content, "personal:example") {
		t.Fatalf("overwrite confirmation lacks providers:\n%s", model.View().Content)
	}
	model = update(model, key('y'))
	content, err := os.ReadFile(filepath.Join(runtime, "body.txt"))
	if err != nil || string(content) != "source" {
		t.Fatalf("overwritten body = %q, error = %v", content, err)
	}
}

func TestModelShowsRuntimeOnlySkillAsExtra(t *testing.T) {
	agency := testAgency(t)
	writeSkill(t, filepath.Join(agency.Config.Agents[0].SkillPath, "manual"), "manual", "manual")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyTab))
	for _, value := range []string{"manual", "extra"} {
		if !strings.Contains(model.View().Content, value) {
			t.Fatalf("extra skill missing %q:\n%s", value, model.View().Content)
		}
	}
}

func TestModelBlocksInvalidSkillCopy(t *testing.T) {
	agency := testAgency(t)
	source := agency.Config.SkillSources[0].Path
	writeSkill(t, filepath.Join(source, "broken"), "other", "broken")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyTab))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))
	view := model.View().Content
	if !strings.Contains(view, "invalid skill") || strings.Contains(view, " copy ") {
		t.Fatalf("invalid skill action =\n%s", view)
	}
}

func TestModelViewsDiffsAndDeletesSkill(t *testing.T) {
	agency := testAgency(t)
	runtime := filepath.Join(agency.Config.Agents[0].SkillPath, "example")
	writeSkill(t, runtime, "example", "old")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyTab))
	model = update(model, key('v'))
	if !strings.Contains(model.View().Content, "name: example") {
		t.Fatalf("source pager missing content:\n%s", model.View().Content)
	}
	model = update(model, key('q'))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "source") || !strings.Contains(model.View().Content, "runtime") {
		t.Fatalf("skill diff missing:\n%s", model.View().Content)
	}
	model = update(model, key('q'))
	model = update(model, key(tea.KeyEnter))
	for range 4 {
		model = update(model, key(tea.KeyRight))
	}
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "delete ") {
		t.Fatalf("delete confirmation missing:\n%s", model.View().Content)
	}
	model = update(model, key('y'))
	if _, err := os.Stat(runtime); !os.IsNotExist(err) {
		t.Fatalf("runtime skill still exists: %v", err)
	}
}

func TestModelDiffsViewsAndDeletesManagedInstruction(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	sourcePath := filepath.Join(agency.Config.InstructionSources[0].Path, "language.md")
	content := "---\ntitle: Language\ndescription: Use when choosing response language\n---\n\nKorean\n"
	if err := os.WriteFile(sourcePath, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model = sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))
	diff := model.View().Content
	for _, expected := range []string{
		"--- Agent",
		"+++ Home",
		"-Use before choosing response language",
		"+Use when choosing response language",
	} {
		if !strings.Contains(diff, expected) {
			t.Fatalf("instruction diff missing %q:\n%s", expected, diff)
		}
	}
	model = update(model, key('q'))
	model = update(model, key(tea.KeyEnter))
	for range 3 {
		model = update(model, key(tea.KeyRight))
	}
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "Use before choosing response language") {
		t.Fatalf("runtime instruction pager missing:\n%s", model.View().Content)
	}
	model = update(model, key('q'))
	model = update(model, key(tea.KeyEnter))
	for range 4 {
		model = update(model, key(tea.KeyRight))
	}
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "Delete Language") {
		t.Fatalf("instruction delete confirmation missing:\n%s", model.View().Content)
	}
	model = update(model, key('y'))
	runtimeContent, err := os.ReadFile(agency.Config.Agents[0].InstructionPath)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(runtimeContent), "# Language") {
		t.Fatalf("managed instruction still exists:\n%s", runtimeContent)
	}
}

func TestModelNavigationReloadAndCancel(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key(tea.KeyTab))
	for _, message := range []tea.KeyPressMsg{
		key(tea.KeyDown), key(tea.KeyUp), key(tea.KeyRight), key(tea.KeyLeft), key('r'), key(tea.KeyEnter), key(tea.KeyEscape),
	} {
		model = update(model, message)
	}
	model = update(model, key(tea.KeyTab))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEscape))
	if !strings.Contains(model.View().Content, "Instruction Path") {
		t.Fatalf("navigation did not return to Agent view:\n%s", model.View().Content)
	}
}

func TestModelRefreshesEveryPageWithR(t *testing.T) {
	tests := []struct {
		name      string
		openPage  func(*tui.Model) *tui.Model
		addSource func(*testing.T, *app.Agency)
		showData  func(*tui.Model) *tui.Model
		want      string
	}{
		{
			name:     "Agent",
			openPage: func(model *tui.Model) *tui.Model { return model },
			addSource: func(t *testing.T, agency *app.Agency) {
				writeNamedInstruction(t, filepath.Join(agency.Config.InstructionSources[0].Path, "testing.md"), "Testing")
			},
			showData: func(model *tui.Model) *tui.Model { return update(model, key(tea.KeyEnter)) },
			want:     "workspace::Testing",
		},
		{
			name:     "Instructions",
			openPage: func(model *tui.Model) *tui.Model { return update(model, key(tea.KeyEnter)) },
			addSource: func(t *testing.T, agency *app.Agency) {
				writeNamedInstruction(t, filepath.Join(agency.Config.InstructionSources[0].Path, "testing.md"), "Testing")
			},
			showData: func(model *tui.Model) *tui.Model { return model },
			want:     "workspace::Testing",
		},
		{
			name: "Usage",
			openPage: func(model *tui.Model) *tui.Model {
				model = update(model, key(tea.KeyEnter))
				return update(model, key(tea.KeyTab))
			},
			addSource: func(t *testing.T, agency *app.Agency) {
				writeNamedInstruction(t, filepath.Join(agency.Config.InstructionSources[0].Path, "testing.md"), "Testing")
			},
			showData: func(model *tui.Model) *tui.Model { return update(model, key(tea.KeyTab)) },
			want:     "workspace::Testing",
		},
		{
			name:     "Skills",
			openPage: func(model *tui.Model) *tui.Model { return update(model, key(tea.KeyTab)) },
			addSource: func(t *testing.T, agency *app.Agency) {
				writeSkill(t, filepath.Join(agency.Config.SkillSources[0].Path, "testing"), "testing", "source")
			},
			showData: func(model *tui.Model) *tui.Model { return model },
			want:     "personal:testing",
		},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			agency := testAgency(t)
			model := test.openPage(sizedModel(t, agency))
			test.addSource(t, agency)
			model = update(model, key('R'))
			model = test.showData(model)
			if !strings.Contains(model.View().Content, test.want) {
				t.Fatalf("page did not refresh %q:\n%s", test.want, model.View().Content)
			}
		})
	}
}

func TestModelOpensUsagePlaceholder(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyTab))
	if !strings.Contains(model.View().Content, "Usage data is not available yet") {
		t.Fatalf("Usage placeholder missing:\n%s", model.View().Content)
	}
}

func TestModelPersistsAndRestoresPrimaryTab(t *testing.T) {
	statePath := filepath.Join(t.TempDir(), "agency", "ui-state.json")
	model := tui.NewModel(testAgency(t), statePath)
	model = update(model, key(tea.KeyTab))
	content, err := os.ReadFile(statePath)
	if err != nil || !strings.Contains(string(content), `"primary_tab": "skills"`) {
		t.Fatalf("state = %q, error = %v", content, err)
	}
	restored := tui.NewModel(testAgency(t), statePath)
	if !strings.Contains(restored.View().Content, "Skills —") {
		t.Fatalf("restored view =\n%s", restored.View().Content)
	}
}

func TestModelConfirmsQuitAndCtrlCQuitsImmediately(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	model = update(model, key('q'))
	if !strings.Contains(model.View().Content, "Press y to confirm") {
		t.Fatalf("quit confirmation missing:\n%s", model.View().Content)
	}
	_, command := model.Update(key('y'))
	if command == nil {
		t.Fatal("confirmed quit returned no command")
	}
	_, command = tui.NewModel(testAgency(t), "").Update(tea.KeyPressMsg(tea.Key{Code: 'c', Mod: tea.ModCtrl}))
	if command == nil {
		t.Fatal("Ctrl+C returned no command")
	}
}

func sizedModel(t *testing.T, agency *app.Agency) *tui.Model {
	t.Helper()
	model := tui.NewModel(agency, "")
	return update(model, tea.WindowSizeMsg{Width: 110, Height: 30})
}

func update(model *tui.Model, message tea.Msg) *tui.Model {
	updated, _ := model.Update(message)
	return updated.(*tui.Model)
}

func key(code rune) tea.KeyPressMsg {
	return tea.KeyPressMsg(tea.Key{Code: code})
}

func testAgency(t *testing.T) *app.Agency {
	t.Helper()
	root := t.TempDir()
	instructions := filepath.Join(root, "Instructions")
	skills := filepath.Join(root, "Skills")
	if err := os.MkdirAll(instructions, 0o755); err != nil {
		t.Fatal(err)
	}
	writeInstruction(t, filepath.Join(instructions, "language.md"))
	writeSkill(t, filepath.Join(skills, "example"), "example", "source")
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
		t.Fatal(err)
	}
	return loaded
}

func writeInstruction(t *testing.T, path string) {
	t.Helper()
	writeNamedInstruction(t, path, "Language")
}

func writeNamedInstruction(t *testing.T, path, title string) {
	t.Helper()
	content := "---\ntitle: " + title + "\ndescription: Use before choosing response language\n---\n\nKorean\n"
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func writeSkill(t *testing.T, directory, name, body string) {
	t.Helper()
	if err := os.MkdirAll(directory, 0o755); err != nil {
		t.Fatal(err)
	}
	content := "---\nname: " + name + "\ndescription: Test skill\n---\n"
	if err := os.WriteFile(filepath.Join(directory, "SKILL.md"), []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(directory, "body.txt"), []byte(body), 0o644); err != nil {
		t.Fatal(err)
	}
}
