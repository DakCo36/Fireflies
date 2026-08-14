package tui_test

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	tea "charm.land/bubbletea/v2"

	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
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

func TestAgentDetailKeepsInstructionStatusGapCompact(t *testing.T) {
	agency := testAgency(t)
	heading := "Long Instruction Heading"
	writeSourceInstruction(t, agency.Config.InstructionSource, "long-heading.md", heading, "Use for long headings", "Content\n")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := tui.NewModel(agency, "")
	updated, _ := model.Update(tea.WindowSizeMsg{Width: 100, Height: 30})
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)

	plainView := regexp.MustCompile(`\x1b\[[0-9;:]*m`).ReplaceAllString(model.View().Content, "")
	for _, line := range strings.Split(plainView, "\n") {
		headingIndex := strings.Index(line, heading)
		statusIndex := strings.Index(line, "Missing")
		if headingIndex < 0 || statusIndex < 0 {
			continue
		}
		gap := statusIndex - (headingIndex + len(heading))
		if gap < 4 || gap > 6 {
			t.Fatalf("Instruction/Status gap = %d, want 4-6: %q", gap, line)
		}
		return
	}
	t.Fatal("Agent detail instruction row not found")
}

func TestAgentDetailTruncatesLongInstructionOnNarrowScreen(t *testing.T) {
	agency := testAgency(t)
	heading := "Very Long Instruction Heading That Does Not Fit"
	writeSourceInstruction(t, agency.Config.InstructionSource, "very-long-heading.md", heading, "Use for long headings", "Content\n")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := tui.NewModel(agency, "")
	updated, _ := model.Update(tea.WindowSizeMsg{Width: 40, Height: 30})
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)

	plainView := regexp.MustCompile(`\x1b\[[0-9;:]*m`).ReplaceAllString(model.View().Content, "")
	for _, line := range strings.Split(plainView, "\n") {
		statusIndex := strings.Index(line, "Missing")
		ellipsisIndex := strings.Index(line, "...")
		if statusIndex < 0 || ellipsisIndex < 0 {
			continue
		}
		if strings.Contains(line, heading) {
			t.Fatalf("Long instruction was not truncated: %q", line)
		}
		gap := statusIndex - (ellipsisIndex + len("..."))
		if gap < 4 {
			t.Fatalf("Truncated Instruction/Status gap = %d, want at least 4: %q", gap, line)
		}
		return
	}
	t.Fatal("Truncated Agent detail instruction row not found")
}

func TestAgentInstructionMissingCopiesIndexEntry(t *testing.T) {
	agency := testAgency(t)
	model := openAgentInstruction(tui.NewModel(agency, ""), 0)

	view := model.View().Content
	for _, text := range []string{"Language · Missing", "copy", "view source", "cancel"} {
		if !strings.Contains(view, text) {
			t.Fatalf("Missing instruction action menu missing %q:\n%s", text, view)
		}
	}
	updated, _ := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	content, err := os.ReadFile(agency.Config.Agents[0].Path)
	if err != nil {
		t.Fatal(err)
	}
	for _, text := range []string{
		"<!-- agency:instructions:start -->",
		"# Language",
		"Use when choosing response language",
		"Read [Language](" + filepath.Join(agency.Config.InstructionSource, "language.md") + ").",
	} {
		if !strings.Contains(string(content), text) {
			t.Fatalf("generated index missing %q:\n%s", text, content)
		}
	}
	if !strings.Contains(model.View().Content, "Synced") {
		t.Fatalf("copy did not reload status:\n%s", model.View().Content)
	}
}

func TestInvalidInstructionDisablesCopy(t *testing.T) {
	agency := testAgency(t)
	writeSourceInstruction(t, agency.Config.InstructionSource, "invalid name.md", "Invalid", "Use invalid", "Body\n")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := openAgentInstruction(tui.NewModel(agency, ""), 0)

	view := model.View().Content
	if !strings.Contains(view, "38;2;255;95;95") {
		t.Fatalf("Invalid instruction is not red:\n%s", view)
	}
	for _, text := range []string{"Invalid · Invalid", "view source", "cancel"} {
		if !strings.Contains(view, text) {
			t.Fatalf("Invalid instruction action menu missing %q:\n%s", text, view)
		}
	}
	if strings.Contains(view, " copy ") || strings.Contains(view, " overwrite ") {
		t.Fatalf("Invalid instruction permits sync:\n%s", view)
	}
}

func TestCursorInstructionCopiesVerbatimFromAgentDetail(t *testing.T) {
	base := testAgency(t)
	root := filepath.Dir(base.Config.SkillSource)
	cursorRules := filepath.Join(root, "project", ".cursor", "rules")
	configuration := base.Config
	configuration.CursorRulesTargets = []config.NamedPath{{Name: "Cursor", Path: cursorRules}}
	agency, err := app.Load(configuration)
	if err != nil {
		t.Fatal(err)
	}
	model := tui.NewModel(agency, "")
	updated, _ := model.Update(key(tea.KeyDown))
	model = updated.(*tui.Model)
	model = openAgentInstruction(model, 0)
	if !strings.Contains(model.View().Content, "Language · Missing") || !strings.Contains(model.View().Content, "copy") {
		t.Fatalf("Cursor action menu missing copy:\n%s", model.View().Content)
	}
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)

	got, err := os.ReadFile(filepath.Join(cursorRules, "language.mdc"))
	if err != nil {
		t.Fatal(err)
	}
	want, err := os.ReadFile(filepath.Join(configuration.InstructionSource, "language.md"))
	if err != nil {
		t.Fatal(err)
	}
	if string(got) != string(want) {
		t.Fatalf("Cursor rule = %q, want %q", got, want)
	}
	if !strings.Contains(model.View().Content, "Synced") {
		t.Fatalf("Cursor copy did not reload status:\n%s", model.View().Content)
	}
}

func TestAgentInstructionCustomOpensActionMenu(t *testing.T) {
	agency := testAgency(t)
	writeAgentInstruction(t, agency, "# Custom\n\nLocal only\n")
	model := openAgentInstruction(tui.NewModel(agency, ""), 1)

	view := model.View().Content
	for _, text := range []string{"Custom · Custom", "view agent", "delete from agent", "cancel"} {
		if !strings.Contains(view, text) {
			t.Fatalf("Custom instruction action menu missing %q:\n%s", text, view)
		}
	}
	for _, text := range []string{"add to home", "Local only"} {
		if strings.Contains(view, text) {
			t.Fatalf("Custom instruction action menu contains %q:\n%s", text, view)
		}
	}
}

func TestAgentInstructionCustomHighlightsRawMarkdown(t *testing.T) {
	agency := testAgency(t)
	writeAgentInstruction(t, agency, "# Custom\n\n```yaml\nlanguage: Korean\nenabled: true\n```\n")
	model := openAgentInstruction(tui.NewModel(agency, ""), 1)
	updated, _ := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)

	view := model.View().Content
	plainView := regexp.MustCompile(`\x1b\[[0-9;:]*m`).ReplaceAllString(view, "")
	for _, text := range []string{"Custom · Custom", "# Custom", "```yaml", "language:", "Korean", "enabled:", "true"} {
		if !strings.Contains(plainView, text) {
			t.Fatalf("Custom instruction pager missing %q:\n%s", text, view)
		}
	}
	if !strings.Contains(view, "\x1b[") {
		t.Fatalf("Custom instruction pager has no syntax highlighting:\n%s", view)
	}
}

func TestAgentInstructionCustomDeletesSectionAfterConfirmation(t *testing.T) {
	agency := testAgency(t)
	writeAgentInstruction(t, agency, "# Language\n\nKorean\n\n# Custom\n\nLocal only\n")
	model := openAgentInstruction(tui.NewModel(agency, ""), 2)
	updated, _ := model.Update(key(tea.KeyRight))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Delete Custom from Agent?") {
		t.Fatalf("Custom instruction delete confirmation missing:\n%s", model.View().Content)
	}

	updated, _ = model.Update(key('y'))
	model = updated.(*tui.Model)
	content, err := os.ReadFile(agency.Config.Agents[0].Path)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(content), "# Language\n\nKorean") {
		t.Fatalf("Delete removed retained section:\n%s", content)
	}
	for _, text := range []string{"# Custom", "Local only"} {
		if strings.Contains(string(content), text) {
			t.Fatalf("Delete retained %q:\n%s", text, content)
		}
		if strings.Contains(model.View().Content, text) {
			t.Fatalf("Reloaded instruction view retained %q:\n%s", text, model.View().Content)
		}
	}
}

func TestAgentInstructionSyncedDeletesIndexEntryAfterConfirmation(t *testing.T) {
	agency := testAgency(t)
	target := agency.Agents.Items[0]
	if err := agent.SyncInstruction(target, target.Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := openAgentInstruction(tui.NewModel(agency, ""), 0)
	for range 2 {
		updated, _ := model.Update(key(tea.KeyRight))
		model = updated.(*tui.Model)
	}
	updated, _ := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Delete Language from Agent?") {
		t.Fatalf("delete confirmation missing:\n%s", model.View().Content)
	}
	updated, _ = model.Update(key('y'))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Missing") {
		t.Fatalf("delete did not reload status:\n%s", model.View().Content)
	}
}

func TestAgentInstructionViewsSourceAndGeneratedEntry(t *testing.T) {
	agency := testAgency(t)
	target := agency.Agents.Items[0]
	if err := agent.SyncInstruction(target, target.Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := openAgentInstruction(tui.NewModel(agency, ""), 0)
	updated, _ := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "title: Language") || !strings.Contains(model.View().Content, "Language · Home") {
		t.Fatalf("source pager missing content:\n%s", model.View().Content)
	}
	updated, _ = model.Update(key('q'))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyRight))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	plainView := regexp.MustCompile(`\x1b\[[0-9;:]*m`).ReplaceAllString(model.View().Content, "")
	if !strings.Contains(plainView, "Read") || !strings.Contains(plainView, "Language · Synced") || !strings.Contains(plainView, "Use when choosing response language") {
		t.Fatalf("generated entry pager missing content:\n%s", model.View().Content)
	}
}

func TestAgentInstructionStaleConfirmsOverwrite(t *testing.T) {
	agency := testAgency(t)
	target := agency.Agents.Items[0]
	if err := agent.SyncInstruction(target, target.Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	writeSourceInstruction(t, agency.Config.InstructionSource, "language.md", "Language", "Use before choosing response language", "Korean\n")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := openAgentInstruction(tui.NewModel(agency, ""), 0)
	if !strings.Contains(model.View().Content, "overwrite") {
		t.Fatalf("Stale action menu missing overwrite:\n%s", model.View().Content)
	}
	updated, _ := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Press y to confirm") {
		t.Fatalf("overwrite confirmation missing:\n%s", model.View().Content)
	}
	updated, _ = model.Update(key('y'))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Synced") {
		t.Fatalf("overwrite did not reload status:\n%s", model.View().Content)
	}
}

func TestAgentInstructionStaleOpensGeneratedIndexDiff(t *testing.T) {
	agency := testAgency(t)
	target := agency.Agents.Items[0]
	if err := agent.SyncInstruction(target, target.Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	writeSourceInstruction(t, agency.Config.InstructionSource, "language.md", "Language", "Use before choosing response language", "Korean\n")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := openAgentInstruction(tui.NewModel(agency, ""), 0)
	updated, _ := model.Update(key(tea.KeyRight))
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)

	plainView := regexp.MustCompile(`\x1b\[[0-9;:]*m`).ReplaceAllString(model.View().Content, "")
	for _, text := range []string{
		"Language · Stale",
		"--- Home",
		"+++ Agent",
		"-Use before choosing response language",
		"+Use when choosing response language",
	} {
		if !strings.Contains(plainView, text) {
			t.Fatalf("generated index diff missing %q:\n%s", text, plainView)
		}
	}
}

func openAgentInstruction(model *tui.Model, row int) *tui.Model {
	updated, _ := model.Update(tea.WindowSizeMsg{Width: 100, Height: 30})
	model = updated.(*tui.Model)
	updated, _ = model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	for range row {
		updated, _ = model.Update(key(tea.KeyDown))
		model = updated.(*tui.Model)
	}
	updated, _ = model.Update(key(tea.KeyEnter))
	return updated.(*tui.Model)
}

func writeAgentInstruction(t *testing.T, agency *app.Agency, content string) {
	t.Helper()
	if err := os.WriteFile(agency.Config.Agents[0].Path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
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

func TestModelPersistsPrimaryTab(t *testing.T) {
	statePath := filepath.Join(t.TempDir(), "agency", "ui-state.json")
	model := tui.NewModel(testAgency(t), statePath)
	updated, _ := model.Update(key(tea.KeyTab))
	model = updated.(*tui.Model)
	if !strings.Contains(model.View().Content, "Local") {
		t.Fatalf("Tab did not open Skills:\n%s", model.View().Content)
	}
	content, err := os.ReadFile(statePath)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(content), `"primary_tab": "skills"`) {
		t.Fatalf("persisted state = %s", content)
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
	writeSourceInstruction(t, instructions, "language.md", "Language", "Use when choosing response language", "Korean\n")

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

func writeSourceInstruction(t *testing.T, directory, filename, title, description, body string) {
	t.Helper()
	if err := os.MkdirAll(directory, 0o755); err != nil {
		t.Fatal(err)
	}
	content := "---\ntitle: " + title + "\ndescription: " + description + "\n---\n\n" + body
	if err := os.WriteFile(filepath.Join(directory, filename), []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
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
