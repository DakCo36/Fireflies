package tui_test

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	tea "charm.land/bubbletea/v2"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/tui"
)

func TestModelStartsOnAgentAndRoutesToSkills(t *testing.T) {
	agency := testAgency(t)
	model := tui.NewModel(agency, "")
	updated, _ := model.Update(tea.WindowSizeMsg{Width: 100, Height: 30})
	model = updated.(*tui.Model)

	agentView := model.View()
	if !agentView.AltScreen {
		t.Fatal("View() did not enable alternate screen")
	}
	for _, text := range []string{"Agency (0.0.1)", "Agent", "Skills", "Installed", "Instruction Path", "Sections", "Codex"} {
		if !strings.Contains(agentView.Content, text) {
			t.Fatalf("Agent view missing %q:\n%s", text, agentView.Content)
		}
	}
	if strings.Contains(agentView.Content, "example") {
		t.Fatalf("Agent view contains skill row:\n%s", agentView.Content)
	}

	updated, _ = model.Update(tea.KeyPressMsg(tea.Key{Code: tea.KeyTab}))
	model = updated.(*tui.Model)
	skillsView := model.View().Content
	for _, text := range []string{"Local — 1 source skills", "Upstream", "example"} {
		if !strings.Contains(skillsView, text) {
			t.Fatalf("Skills view missing %q:\n%s", text, skillsView)
		}
	}
}

func TestAgentCursorUsesReverseWithoutBubblesPink(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	view := model.View().Content
	if !strings.Contains(view, "\x1b[7") {
		t.Fatalf("selected Agent row is not reversed:\n%s", view)
	}
	if strings.Contains(view, "38;5;212") {
		t.Fatalf("selected Agent row contains Bubbles default pink:\n%q", view)
	}
}

func TestAgentSummaryOmitsSourceSectionCountTitle(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	view := model.View().Content
	if strings.Contains(view, "available sections") {
		t.Fatalf("Agent summary contains source section count title:\n%s", view)
	}
}

func TestAgentSummaryShowsInstructionFileExistenceBeforePath(t *testing.T) {
	agency := testAgency(t)
	missingView := tui.NewModel(agency, "").View().Content
	if !strings.Contains(missingView, "✗ ") {
		t.Fatalf("missing Instruction path has no X indicator:\n%s", missingView)
	}

	instructionPath := agency.Config.Agents[0].Path
	if err := os.WriteFile(instructionPath, []byte("# Runtime\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	existingView := tui.NewModel(agency, "").View().Content
	if !strings.Contains(existingView, "✓ ") {
		t.Fatalf("existing Instruction path has no check indicator:\n%s", existingView)
	}
}

func TestAgentSummaryOmitsSectionsAndStatusWhenInstructionFileIsMissing(t *testing.T) {
	view := tui.NewModel(testAgency(t), "").View().Content
	plainView := regexp.MustCompile(`\x1b\[[0-9;:]*m`).ReplaceAllString(view, "")
	for _, line := range strings.Split(plainView, "\n") {
		if !strings.Contains(line, "✗ ") {
			continue
		}
		fields := strings.Fields(strings.Trim(line, "│"))
		if len(fields) >= 2 && fields[len(fields)-2] == "0" && fields[len(fields)-1] == "-" {
			t.Fatalf("missing Instruction row contains Sections and Status: %q", line)
		}
		return
	}
	t.Fatal("missing Instruction row not found")
}

func TestModelOpensAgentDetailAndSwitchesUsageTab(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	updated, _ := model.Update(tea.WindowSizeMsg{Width: 100, Height: 30})
	model = updated.(*tui.Model)

	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	for _, text := range []string{"Codex", "Instructions", "Usage", "Language", "Missing"} {
		if !strings.Contains(model.View().Content, text) {
			t.Fatalf("detail view missing %q:\n%s", text, model.View().Content)
		}
	}
	if strings.Contains(model.View().Content, "Registration") {
		t.Fatalf("detail view contains redundant Registration column:\n%s", model.View().Content)
	}
	if strings.Contains(model.View().Content, "Installed") {
		t.Fatalf("detail view contains summary columns:\n%s", model.View().Content)
	}
	if strings.Contains(model.View().Content, "AGENTS.md") {
		t.Fatalf("detail view repeats Instruction path:\n%s", model.View().Content)
	}

	updated, _ = model.Update(key(tea.KeyTab))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Usage data is not available yet.") {
		t.Fatalf("Usage view missing placeholder:\n%s", model.View().Content)
	}

	updated, _ = model.Update(key(tea.KeyEscape))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Installed") {
		t.Fatalf("Esc did not close detail:\n%s", model.View().Content)
	}
}

func TestAgentDetailPositionsStatusNearRightEdge(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	updated, _ := model.Update(tea.WindowSizeMsg{Width: 100, Height: 30})
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)

	plainView := regexp.MustCompile(`\x1b\[[0-9;:]*m`).ReplaceAllString(model.View().Content, "")
	for _, line := range strings.Split(plainView, "\n") {
		instructionIndex := strings.Index(line, "Instruction")
		statusIndex := strings.Index(line, "Status")
		if instructionIndex < 0 || statusIndex < 0 {
			continue
		}
		rightBorderIndex := strings.LastIndex(line, "│")
		rightPadding := rightBorderIndex - (statusIndex + len("Status"))
		if rightPadding < 5 || rightPadding > 7 {
			t.Fatalf("Status right padding = %d, want about 5: %q", rightPadding, line)
		}
		return
	}
	t.Fatal("Agent detail header row not found")
}

func TestModelRestoresPersistedTabsAndLegacyRules(t *testing.T) {
	statePath := filepath.Join(t.TempDir(), "ui-state.json")
	if err := os.WriteFile(statePath, []byte(`{"primary_tab":"skills","skills_tab":"upstream"}`), 0o644); err != nil {
		t.Fatal(err)
	}
	model := tui.NewModel(testAgency(t), statePath)
	if !strings.Contains(model.View().Content, "Upstream — 0 sources") {
		t.Fatalf("persisted state not restored:\n%s", model.View().Content)
	}

	if err := os.WriteFile(statePath, []byte(`{"primary_tab":"rules","skills_tab":"local"}`), 0o644); err != nil {
		t.Fatal(err)
	}
	model = tui.NewModel(testAgency(t), statePath)
	if !strings.Contains(model.View().Content, "Installed") {
		t.Fatalf("legacy rules tab not restored as Agent:\n%s", model.View().Content)
	}
}

func TestModelConfirmsBeforeQuit(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	updated, _ := model.Update(key('q'))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Press y to confirm") {
		t.Fatalf("quit confirmation not shown:\n%s", model.View().Content)
	}

	updated, command := model.Update(key('n'))
	model = updated.(*tui.Model)
	if command != nil || strings.Contains(model.View().Content, "Press y to confirm") {
		t.Fatalf("quit confirmation was not cancelled:\n%s", model.View().Content)
	}

	updated, _ = model.Update(key('q'))
	model = updated.(*tui.Model)
	_, command = model.Update(key('y'))
	if command == nil {
		t.Fatal("confirmed quit returned no command")
	}
	if _, ok := command().(tea.QuitMsg); !ok {
		t.Fatalf("confirmed quit command returned %T", command())
	}
}

func TestQuitConfirmationIsCenteredModal(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	updated, _ := model.Update(tea.WindowSizeMsg{Width: 100, Height: 30})
	model = updated.(*tui.Model)
	updated, _ = model.Update(key('q'))
	model = updated.(*tui.Model)

	lines := strings.Split(model.View().Content, "\n")
	dialogLine := -1
	for index, line := range lines {
		if strings.Contains(line, "Exit Agency?") {
			dialogLine = index
			break
		}
	}
	if dialogLine < 10 || dialogLine > 20 {
		t.Fatalf("quit confirmation line = %d, want centered in 30-row terminal:\n%s", dialogLine, model.View().Content)
	}
}

func TestModelCtrlCQuitsImmediately(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	_, command := model.Update(tea.KeyPressMsg(tea.Key{Code: 'c', Mod: tea.ModCtrl}))
	if command == nil {
		t.Fatal("Ctrl+C returned no quit command")
	}
	if _, ok := command().(tea.QuitMsg); !ok {
		t.Fatalf("Ctrl+C command returned %T", command())
	}
}

func TestModelCopiesMissingSkillFromActionMenu(t *testing.T) {
	agency := testAgency(t)
	model := tui.NewModel(agency, "")
	updated, _ := model.Update(key(tea.KeyTab))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key('l'))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key('l'))
	model = updated.(*tui.Model)

	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	for _, text := range []string{"missing skill", "copy", "view source", "cancel"} {
		if !strings.Contains(model.View().Content, text) {
			t.Fatalf("action menu missing %q:\n%s", text, model.View().Content)
		}
	}

	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	runtimeSkill := filepath.Join(agency.Config.SkillTargets[0].Path, "example", "SKILL.md")
	if _, err := os.Stat(runtimeSkill); err != nil {
		t.Fatalf("copy action did not create runtime skill: %v", err)
	}
	if !strings.Contains(model.View().Content, "ok") {
		t.Fatalf("copy action did not reload status:\n%s", model.View().Content)
	}
}

func TestModelConfirmsBeforeOverwrite(t *testing.T) {
	agency := testAgency(t)
	runtimeSkill := filepath.Join(agency.Config.SkillTargets[0].Path, "example")
	if err := os.MkdirAll(runtimeSkill, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(runtimeSkill, "SKILL.md"), []byte("stale"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := tui.NewModel(agency, "")
	for _, pressed := range []rune{tea.KeyTab, 'l', 'l', tea.KeyEnter, tea.KeyEnter} {
		updated, _ := model.Update(key(pressed))
		model = updated.(*tui.Model)
	}
	if !strings.Contains(model.View().Content, "Press y to confirm") || !strings.Contains(model.View().Content, "overwrite") {
		t.Fatalf("overwrite confirmation not shown:\n%s", model.View().Content)
	}

	updated, _ := model.Update(key('y'))
	model = updated.(*tui.Model)
	content, err := os.ReadFile(filepath.Join(runtimeSkill, "SKILL.md"))
	if err != nil || string(content) != "example" {
		t.Fatalf("overwrite content = %q, error = %v", content, err)
	}
	if !strings.Contains(model.View().Content, "ok") {
		t.Fatalf("overwrite did not reload status:\n%s", model.View().Content)
	}
}

func TestModelOpensAndClosesSkillPager(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	updated, _ := model.Update(key(tea.KeyTab))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key('v'))
	model = updated.(*tui.Model)
	for _, text := range []string{"j/k scroll", "PgUp/PgDn", "q close", "example"} {
		if !strings.Contains(model.View().Content, text) {
			t.Fatalf("pager missing %q:\n%s", text, model.View().Content)
		}
	}

	updated, _ = model.Update(key('q'))
	model = updated.(*tui.Model)
	if strings.Contains(model.View().Content, "PgUp/PgDn") {
		t.Fatalf("q did not close pager:\n%s", model.View().Content)
	}
}

func TestModelOpensSideBySideSkillDiff(t *testing.T) {
	agency := testAgency(t)
	runtimeSkill := filepath.Join(agency.Config.SkillTargets[0].Path, "example")
	if err := os.MkdirAll(runtimeSkill, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(runtimeSkill, "SKILL.md"), []byte("changed"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := tui.NewModel(agency, "")
	for _, pressed := range []rune{tea.KeyTab, 'l', 'l', tea.KeyEnter, 'l', 'l', tea.KeyEnter} {
		updated, _ := model.Update(key(pressed))
		model = updated.(*tui.Model)
	}

	view := model.View().Content
	for _, text := range []string{"example diff", "--- source", "+++ runtime", "example", "changed", "q close"} {
		if !strings.Contains(view, text) {
			t.Fatalf("diff view missing %q:\n%s", text, view)
		}
	}
}

func TestModelShowsUpstreamDiffAndConfirmsLocalOverwrite(t *testing.T) {
	agency := testAgencyWithUpstream(t)
	model := tui.NewModel(agency, "")
	updated, _ := model.Update(key(tea.KeyTab))
	model = updated.(*tui.Model)
	updated, _ = model.Update(tea.KeyPressMsg(tea.Key{Code: tea.KeyTab, Mod: tea.ModShift}))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Upstream — 1 sources") {
		t.Fatalf("Shift-Tab did not open upstream:\n%s", model.View().Content)
	}

	updated, _ = model.Update(key('u'))
	model = updated.(*tui.Model)
	for _, text := range []string{"example upstream/local diff", "upstream", "local"} {
		if !strings.Contains(model.View().Content, text) {
			t.Fatalf("upstream diff missing %q:\n%s", text, model.View().Content)
		}
	}
	updated, _ = model.Update(key('q'))
	model = updated.(*tui.Model)

	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "overwrite local skill") {
		t.Fatalf("upstream overwrite confirmation missing:\n%s", model.View().Content)
	}
	updated, _ = model.Update(key('y'))
	model = updated.(*tui.Model)
	localSkill := agency.Skills.LocalUpstreamCopyPath("example")
	content, err := os.ReadFile(filepath.Join(localSkill, "SKILL.md"))
	if err != nil || string(content) != "upstream" {
		t.Fatalf("local upstream copy = %q, error = %v", content, err)
	}
}

func key(code rune) tea.KeyPressMsg {
	return tea.KeyPressMsg(tea.Key{Code: code})
}

func testAgency(t *testing.T) *app.Agency {
	t.Helper()
	root := t.TempDir()
	skill := filepath.Join(root, "Skills", "example")
	if err := os.MkdirAll(skill, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(skill, "SKILL.md"), []byte("example"), 0o644); err != nil {
		t.Fatal(err)
	}
	instructions := filepath.Join(root, "Instructions")
	if err := os.MkdirAll(instructions, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(instructions, "Language.md"), []byte("# Language\n\nKorean\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	agency, err := app.Load(config.Config{
		SkillSource:       filepath.Join(root, "Skills"),
		SkillTargets:      []config.NamedPath{{Name: "Runtime", Path: filepath.Join(root, "runtime")}},
		InstructionSource: instructions,
		Agents:            []config.NamedPath{{Name: "Codex", Path: filepath.Join(root, "AGENTS.md")}},
	})
	if err != nil {
		t.Fatal(err)
	}
	return agency
}

func testAgencyWithUpstream(t *testing.T) *app.Agency {
	t.Helper()
	base := testAgency(t)
	root := filepath.Dir(base.Config.SkillSource)
	upstreamSkill := filepath.Join(root, "upstream", "example")
	localSkill := filepath.Join(base.Config.SkillSource, "matt-pocock", "example")
	for _, directory := range []string{upstreamSkill, localSkill} {
		if err := os.MkdirAll(directory, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(upstreamSkill, "SKILL.md"), []byte("upstream"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(localSkill, "SKILL.md"), []byte("local"), 0o644); err != nil {
		t.Fatal(err)
	}
	configuration := base.Config
	configuration.UpstreamSkillSources = []config.NamedPath{{Name: "Catalog", Path: filepath.Join(root, "upstream")}}
	agency, err := app.Load(configuration)
	if err != nil {
		t.Fatal(err)
	}
	return agency
}
