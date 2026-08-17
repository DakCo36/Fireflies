package tui_test

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
	"unicode/utf8"

	tea "charm.land/bubbletea/v2"
	"charm.land/lipgloss/v2"
	"github.com/charmbracelet/x/ansi"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/tui"
	"gitlab.com/wonjaek36/fireflies/agency/internal/usage"
)

func TestModelShowsConfiguredAgentsWithoutInstallationDetection(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	view := model.View().Content
	for _, value := range []string{"Agency (0.0.1)", "Agents", "Rules", "Skills", "Rule Path", "Codex"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Agent view missing %q:\n%s", value, view)
		}
	}
}

func TestModelShowsAgentKeyHintsOutsideContentPanel(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	lines := strings.Split(ansi.Strip(model.View().Content), "\n")
	if len(lines) != 30 {
		t.Fatalf("view height = %d, want 30:\n%s", len(lines), model.View().Content)
	}
	footer := lines[len(lines)-1]
	for _, value := range []string{"↑↓ Navigate", "Enter Open", "H/L Tabs", "R Refresh", "Q Quit"} {
		if !strings.Contains(footer, value) {
			t.Fatalf("Agent key hints missing %q:\n%s", value, model.View().Content)
		}
	}
	if strings.ContainsAny(footer, "│┌┐└┘") {
		t.Fatalf("key hints are inside a border: %q", footer)
	}
	if !strings.Contains(lines[len(lines)-2], "└") {
		t.Fatalf("content panel does not end above key hints:\n%s", model.View().Content)
	}
}

func TestModelMovesBetweenPrimaryTabsWithHL(t *testing.T) {
	statePath := filepath.Join(t.TempDir(), "ui-state.json")
	model := tui.NewModel(testAgency(t), statePath)
	model = update(model, tea.WindowSizeMsg{Width: 110, Height: 30})

	model = update(model, key('l'))
	assertPrimaryTabState(t, statePath, "rules")

	model = update(model, key('h'))
	assertPrimaryTabState(t, statePath, "agents")

	model = update(model, key('h'))
	assertPrimaryTabState(t, statePath, "skills")

	model = update(model, key('l'))
	assertPrimaryTabState(t, statePath, "agents")
}

func TestModelMovesBetweenAgentDetailTabsWithHL(t *testing.T) {
	model := update(sizedModel(t, testAgency(t)), key(tea.KeyEnter))
	rulesView := model.View().Content

	model = update(model, key('l'))
	if skillsView := model.View().Content; skillsView == rulesView {
		t.Fatal("l did not move from Rules to Skills")
	}

	model = update(model, key('h'))
	if view := model.View().Content; view != rulesView {
		t.Fatalf("h did not move from Skills back to Rules:\n%s", view)
	}
}

func TestModelDoesNotMoveTabsWithTabKey(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	primaryView := model.View().Content
	model = update(model, key(tea.KeyTab))
	if view := model.View().Content; view != primaryView {
		t.Fatalf("Tab changed the primary tab:\n%s", view)
	}

	model = update(model, key(tea.KeyEnter))
	detailView := model.View().Content
	model = update(model, key(tea.KeyTab))
	if view := model.View().Content; view != detailView {
		t.Fatalf("Tab changed the Agent detail tab:\n%s", view)
	}
}

func TestModelDropsWholeKeyHintsThatDoNotFit(t *testing.T) {
	model := tui.NewModel(testAgency(t), "")
	model = update(model, tea.WindowSizeMsg{Width: 32, Height: 24})
	footer := lastViewLine(model)
	if footer != "↑↓ Navigate    Enter Open" {
		t.Fatalf("narrow key hints = %q", footer)
	}
	if lipgloss.Width(footer) > 32 {
		t.Fatalf("narrow key hints width = %d, want <= 32", lipgloss.Width(footer))
	}
}

func TestModelKeepsKeyHintsAtTerminalBottomAcrossPages(t *testing.T) {
	pages := []struct {
		name string
		open func(*tui.Model) *tui.Model
	}{
		{name: "Agents", open: func(model *tui.Model) *tui.Model { return model }},
		{name: "Rules", open: func(model *tui.Model) *tui.Model { return update(model, key('l')) }},
		{name: "Skills", open: func(model *tui.Model) *tui.Model {
			model = update(model, key('l'))
			return update(model, key('l'))
		}},
		{name: "Agent Rules", open: func(model *tui.Model) *tui.Model { return update(model, key(tea.KeyEnter)) }},
		{name: "Agent Skills", open: func(model *tui.Model) *tui.Model {
			model = update(model, key(tea.KeyEnter))
			return update(model, key('l'))
		}},
		{name: "Usage", open: func(model *tui.Model) *tui.Model {
			model = update(model, key(tea.KeyEnter))
			model = update(model, key('l'))
			return update(model, key('l'))
		}},
	}
	for _, page := range pages {
		t.Run(page.name, func(t *testing.T) {
			model := page.open(sizedModel(t, testAgency(t)))
			lines := strings.Split(ansi.Strip(model.View().Content), "\n")
			if len(lines) != 30 {
				t.Fatalf("view height = %d, want 30:\n%s", len(lines), model.View().Content)
			}
			if strings.ContainsAny(lines[len(lines)-1], "│┌┐└┘") {
				t.Fatalf("key hints are bordered: %q", lines[len(lines)-1])
			}
			if !strings.Contains(lines[len(lines)-2], "└") {
				t.Fatalf("content panel does not end above key hints:\n%s", model.View().Content)
			}
		})
	}
}

func TestModelChangesAgentDetailKeyHints(t *testing.T) {
	model := update(sizedModel(t, testAgency(t)), key(tea.KeyEnter))
	for _, value := range []string{"↑↓ Navigate", "Enter Actions", "V Show AGENTS.md", "H/L Tabs", "Esc Back", "R Refresh", "Q Quit"} {
		if footer := lastViewLine(model); !strings.Contains(footer, value) {
			t.Fatalf("Agent Rule key hints missing %q: %q", value, footer)
		}
	}

	model = update(model, key('l'))
	for _, value := range []string{"↑↓ Navigate", "Enter Actions", "V View", "H/L Tabs", "Esc Back", "R Refresh", "Q Quit"} {
		if footer := lastViewLine(model); !strings.Contains(footer, value) {
			t.Fatalf("Agent Skill key hints missing %q: %q", value, footer)
		}
	}

	model = update(model, key('l'))
	footer := lastViewLine(model)
	for _, value := range []string{"H/L Tabs", "Esc Back", "R Refresh", "Q Quit"} {
		if !strings.Contains(footer, value) {
			t.Fatalf("Usage key hints missing %q: %q", value, footer)
		}
	}
	for _, value := range []string{"Navigate", "Enter", "V View"} {
		if strings.Contains(footer, value) {
			t.Fatalf("Usage key hints contain unavailable action %q: %q", value, footer)
		}
	}
}

func TestModelOpensAgentInstructionFileWithV(t *testing.T) {
	agency := testAgency(t)
	path := agency.Config.Agents[0].RulePath
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("# Local Agent Instructions\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}

	model := update(sizedModel(t, agency), key(tea.KeyEnter))
	if footer := lastViewLine(model); !strings.Contains(footer, "V Show AGENTS.md") {
		t.Fatalf("Agent Rules key hints missing instruction file: %q", footer)
	}

	updated, command := model.Update(key('v'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Agent instruction View did not launch Helix")
	}

	model = update(model, key('l'))
	if footer := lastViewLine(model); strings.Contains(footer, "V Show") || !strings.Contains(footer, "V View") {
		t.Fatalf("Agent Skills key hints contain Agent Rules action: %q", footer)
	}
}

func TestModelShowsConfiguredAgentInstructionFilename(t *testing.T) {
	agency := testAgency(t)
	configuration := agency.Config
	configuration.Agents[0].ID = "claude"
	configuration.Agents[0].Name = "Claude"
	configuration.Agents[0].RulePath = filepath.Join(filepath.Dir(configuration.Agents[0].RulePath), "CLAUDE.md")
	loaded, err := app.Load(configuration)
	if err != nil {
		t.Fatal(err)
	}

	model := update(sizedModel(t, loaded), key(tea.KeyEnter))
	if footer := lastViewLine(model); !strings.Contains(footer, "V Show CLAUDE.md") {
		t.Fatalf("Agent Rules key hints use the wrong instruction filename: %q", footer)
	}
}

func TestModelShowsSkillSourceCatalogWithoutAgentState(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	model = update(model, key('l'))
	view := model.View().Content
	for _, value := range []string{"Skill Sets", "Skills — personal", "personal:example", "Valid"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Skills view missing %q:\n%s", value, view)
		}
	}
	for _, value := range []string{"Codex", "missing", "overwrite", "extra"} {
		if strings.Contains(view, value) {
			t.Fatalf("Skill source view contains Agent state %q:\n%s", value, view)
		}
	}
}

func TestModelSeparatesSkillSetsFromSelectedSkills(t *testing.T) {
	root := t.TempDir()
	personal := filepath.Join(root, "personal")
	mattpocock := filepath.Join(root, "mattpocock")
	writeSkill(t, filepath.Join(personal, "personal-git"), "personal-git", "personal")
	writeSkill(t, filepath.Join(mattpocock, "skills", "engineering", "ask-matt"), "ask-matt", "mattpocock")
	agency, err := app.Load(config.Config{
		SkillSources: []config.NamedPath{
			{Name: "personal", Path: personal},
			{Name: "mattpocock", Path: mattpocock},
		},
	})
	if err != nil {
		t.Fatal(err)
	}

	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key('l'))
	personalView := ansi.Strip(model.View().Content)
	for _, value := range []string{"Skill Sets", "personal", "mattpocock", "Skills — personal", "personal:personal-git"} {
		if !strings.Contains(personalView, value) {
			t.Fatalf("Skills view missing %q:\n%s", value, personalView)
		}
	}
	if strings.Contains(personalView, "mattpocock:ask-matt") {
		t.Fatalf("Skills view includes an unselected set:\n%s", personalView)
	}

	model = update(model, key('j'))
	mattpocockView := ansi.Strip(model.View().Content)
	for _, value := range []string{"Skills — mattpocock", "mattpocock:ask-matt"} {
		if !strings.Contains(mattpocockView, value) {
			t.Fatalf("selected mattpocock set missing %q:\n%s", value, mattpocockView)
		}
	}
	if strings.Contains(mattpocockView, "personal:personal-git") {
		t.Fatalf("Skills view kept the previously selected set:\n%s", mattpocockView)
	}
}

func TestModelMovesFocusBetweenSkillSetsAndSkills(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	model = update(model, key('l'))

	setFooter := lastViewLine(model)
	if !strings.Contains(setFooter, "Enter Skills") || strings.Contains(setFooter, "V View") {
		t.Fatalf("Skill Set key hints = %q", setFooter)
	}

	model = update(model, key(tea.KeyEnter))
	skillFooter := lastViewLine(model)
	for _, value := range []string{"Enter Actions", "V View", "Esc Back"} {
		if !strings.Contains(skillFooter, value) {
			t.Fatalf("Skills key hints missing %q: %q", value, skillFooter)
		}
	}
	if strings.Contains(model.View().Content, "edit source") {
		t.Fatalf("Enter opened actions before moving focus:\n%s", model.View().Content)
	}

	model = update(model, key(tea.KeyEscape))
	if footer := lastViewLine(model); !strings.Contains(footer, "Enter Skills") {
		t.Fatalf("Esc did not return focus to Skill Sets: %q", footer)
	}
}

func TestModelShowsNestedSkillRelativePathInSourceCatalog(t *testing.T) {
	agency := testAgency(t)
	writeSkill(
		t,
		filepath.Join(agency.Config.SkillSources[0].Path, "skills", "engineering", "ask-matt"),
		"ask-matt",
		"source",
	)
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}

	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key('l'))
	view := ansi.Strip(model.View().Content)
	for _, value := range []string{"Skill", "Relative Path", "Status", "personal:ask-matt", "skills/engineering/ask-matt", "Valid"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Skills view missing %q:\n%s", value, view)
		}
	}
}

func TestModelShowsNestedSkillBySourceAndNameInAgentDetail(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "mattpocock")
	writeSkill(t, filepath.Join(source, "skills", "engineering", "ask-matt"), "ask-matt", "source")
	agency, err := app.Load(config.Config{
		SkillSources: []config.NamedPath{{Name: "mattpocock", Path: source}},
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

	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	view := ansi.Strip(model.View().Content)
	if !strings.Contains(view, "mattpocock:ask-matt") {
		t.Fatalf("Agent Skills view missing source-qualified name:\n%s", view)
	}
	for _, value := range []string{"Relative Path", "skills/engineering/ask-matt"} {
		if strings.Contains(view, value) {
			t.Fatalf("Agent Skills view contains source catalog value %q:\n%s", value, view)
		}
	}
}

func TestModelScrollsSkillViewportOnlyAtVisibleEdge(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "skills")
	for index := range 35 {
		name := fmt.Sprintf("skill-%02d", index)
		writeSkill(t, filepath.Join(source, name), name, "source")
	}
	agency, err := app.Load(config.Config{
		SkillSources: []config.NamedPath{{Name: "personal", Path: source}},
	})
	if err != nil {
		t.Fatal(err)
	}

	model := tui.NewModel(agency, "")
	model = update(model, tea.WindowSizeMsg{Width: 80, Height: 24})
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	for range 10 {
		model = update(model, key('j'))
	}
	bottomView := ansi.Strip(model.View().Content)
	for _, value := range []string{"personal:skill-00", "personal:skill-10"} {
		if !strings.Contains(bottomView, value) {
			t.Fatalf("Skill viewport moved before the cursor reached its edge; missing %q:\n%s", value, bottomView)
		}
	}

	model = update(model, key('j'))
	scrolledView := ansi.Strip(model.View().Content)
	if strings.Contains(scrolledView, "personal:skill-00") {
		t.Fatalf("Skill viewport did not scroll after moving beyond its edge:\n%s", scrolledView)
	}
	for _, value := range []string{"personal:skill-01", "personal:skill-11"} {
		if !strings.Contains(scrolledView, value) {
			t.Fatalf("scrolled Skill viewport is missing %q:\n%s", value, scrolledView)
		}
	}

	model = update(model, key('k'))
	upView := ansi.Strip(model.View().Content)
	if strings.Contains(upView, "personal:skill-00") || !strings.Contains(upView, "personal:skill-10") {
		t.Fatalf("Skill viewport jumped while moving within the visible window:\n%s", upView)
	}
}

func TestModelShowsSkillSourceKeyHints(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	footer := lastViewLine(model)
	for _, value := range []string{"↑↓ Navigate", "Enter Actions", "V View", "N New", "H/L Tabs", "R Refresh", "Q Quit"} {
		if !strings.Contains(footer, value) {
			t.Fatalf("Skill source key hints missing %q: %q", value, footer)
		}
	}
	if strings.Contains(footer, "Enter Open") {
		t.Fatalf("Skill source key hints contain Agent action: %q", footer)
	}
}

func TestModelOpensSkillSourceManagementActions(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	view := model.View().Content
	for _, value := range []string{"edit source", "view source", "rename", "delete source"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Skill source action missing %q:\n%s", value, view)
		}
	}
}

func TestModelShowsActionMenuKeyHintsOnlyInFooter(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	footer := lastViewLine(model)
	for _, value := range []string{"←→ Navigate", "Enter Select", "Esc/Q Close"} {
		if !strings.Contains(footer, value) {
			t.Fatalf("action menu key hints missing %q: %q", value, footer)
		}
	}
	view := ansi.Strip(model.View().Content)
	if strings.Contains(view, "h/l move") || strings.Contains(view, "Enter select") {
		t.Fatalf("action menu duplicates key hints inside panel:\n%s", view)
	}
}

func TestModelCreatesSkillSourceInConfiguredDirectory(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key('n'))
	for _, character := range "code-review" {
		model = update(model, key(character))
	}
	model = update(model, key(tea.KeyEnter))
	path := filepath.Join(agency.Config.SkillSources[0].Path, "code-review", "SKILL.md")
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("created Skill missing: %v", err)
	}
	if len(agency.Skills.SourceRows()) != 2 {
		t.Fatalf("Skill catalog did not reload: %#v", agency.Skills.SourceRows())
	}
}

func TestModelCreatesSkillInSelectedSkillSet(t *testing.T) {
	root := t.TempDir()
	personal := filepath.Join(root, "personal")
	company := filepath.Join(root, "company")
	for _, path := range []string{personal, company} {
		if err := os.MkdirAll(path, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	agency, err := app.Load(config.Config{SkillSources: []config.NamedPath{
		{Name: "personal", Path: personal},
		{Name: "company", Path: company},
	}})
	if err != nil {
		t.Fatal(err)
	}

	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key('j'))
	model = update(model, key('n'))
	for _, character := range "code-review" {
		model = update(model, key(character))
	}
	model = update(model, key(tea.KeyEnter))

	if _, err := os.Stat(filepath.Join(company, "code-review", "SKILL.md")); err != nil {
		t.Fatalf("selected Skill Set did not receive new Skill: %v\n%s", err, model.View().Content)
	}
	if _, err := os.Stat(filepath.Join(personal, "code-review", "SKILL.md")); !os.IsNotExist(err) {
		t.Fatalf("unselected Skill Set received new Skill: %v", err)
	}
}

func TestModelShowsInputKeyHintsOnlyInFooter(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key('n'))
	footer := lastViewLine(model)
	for _, value := range []string{"Enter Submit", "Esc Cancel"} {
		if !strings.Contains(footer, value) {
			t.Fatalf("input key hints missing %q: %q", value, footer)
		}
	}
	if strings.Contains(ansi.Strip(model.View().Content), "Enter submit  Esc cancel") {
		t.Fatalf("input duplicates key hints inside modal:\n%s", model.View().Content)
	}
}

func TestModelViewsSelectedSkillSourceWithV(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	updated, command := model.Update(key('v'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Skill source View did not launch Helix")
	}
	if strings.Contains(lastViewLine(model), "Enter/Esc/Q Close") {
		t.Fatalf("Skill source View opened the internal pager:\n%s", model.View().Content)
	}
}

func TestModelRenamesSkillSourceBundle(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))
	for _, character := range "renamed-skill" {
		model = update(model, key(character))
	}
	model = update(model, key(tea.KeyEnter))
	path := filepath.Join(agency.Config.SkillSources[0].Path, "renamed-skill", "SKILL.md")
	content, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("renamed Skill missing: %v", err)
	}
	if !strings.Contains(string(content), "name: renamed-skill") {
		t.Fatalf("renamed Skill frontmatter = %q", content)
	}
}

func TestModelConfirmsAndDeletesSkillSourceBundle(t *testing.T) {
	agency := testAgency(t)
	path := filepath.Join(agency.Config.SkillSources[0].Path, "example")
	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	for range 3 {
		model = update(model, key(tea.KeyRight))
	}
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "Delete Skill source") {
		t.Fatalf("Skill source delete confirmation missing:\n%s", model.View().Content)
	}
	model = update(model, key('y'))
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("Skill source still exists: %v", err)
	}
	if len(agency.Skills.SourceRows()) != 0 {
		t.Fatalf("Skill catalog did not reload: %#v", agency.Skills.SourceRows())
	}
}

func TestModelShowsRuleSetsAboveRulesAndMovesFocusWithEnterAndEscape(t *testing.T) {
	agency := testAgency(t)
	companyRules := filepath.Join(t.TempDir(), "CompanyRules")
	if err := os.MkdirAll(companyRules, 0o755); err != nil {
		t.Fatal(err)
	}
	writeNamedRule(t, filepath.Join(companyRules, "code-style.md"), "Code Style")
	agency.Config.RuleSources = append(agency.Config.RuleSources, config.NamedPath{Name: "company", Path: companyRules})
	loaded, err := app.Load(agency.Config)
	if err != nil {
		t.Fatal(err)
	}

	model := update(sizedModel(t, loaded), key('l'))
	view := model.View().Content
	for _, value := range []string{"Rule Sets", "Name", "Path", "Rules", "Invalid", "workspace", "Rules — workspace", "Language", "language.md", "Valid", "Use before choosing response language"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Rules view missing %q:\n%s", value, view)
		}
	}
	for _, value := range []string{"Codex", "Missing", "Synced", "Stale"} {
		if strings.Contains(view, value) {
			t.Fatalf("Rules view contains Agent state %q:\n%s", value, view)
		}
	}
	compactHeaderFound := false
	for _, line := range strings.Split(ansi.Strip(view), "\n") {
		pathIndex := strings.Index(line, "Relative Path")
		statusIndex := strings.Index(line, "Status")
		if pathIndex >= 0 && statusIndex >= 0 {
			compactHeaderFound = true
			if gap := statusIndex - pathIndex - len("Relative Path"); gap != 2 {
				t.Fatalf("Relative Path to Status gap = %d, want 2:\n%s", gap, view)
			}
			break
		}
	}
	if !compactHeaderFound {
		t.Fatalf("Rule list header missing:\n%s", view)
	}
	if !strings.Contains(view, "\x1b[7m workspace") || strings.Contains(view, "\x1b[7m Language") {
		t.Fatalf("Rule Sets focus is not visually distinct:\n%s", view)
	}

	model = update(model, key(tea.KeyDown))
	model = update(model, key(tea.KeyEnter))
	if view = model.View().Content; !strings.Contains(view, "Rules — company") || !strings.Contains(view, "Code Style") {
		t.Fatalf("selected Rule Set did not filter Rules:\n%s", view)
	}
	if strings.Contains(view, "\x1b[7m company") || !strings.Contains(view, "\x1b[7m Code Style") {
		t.Fatalf("Rules focus is not visually distinct:\n%s", view)
	}
	model = update(model, key(tea.KeyEscape))
	updated, command := model.Update(key(tea.KeyEnter))
	if command != nil {
		t.Fatal("Enter from Rule Sets launched an action instead of focusing Rules")
	}
	_ = updated
}

func TestModelChangesRuleKeyHintsWithFocus(t *testing.T) {
	model := update(sizedModel(t, testAgency(t)), key('l'))
	footer := lastViewLine(model)
	for _, value := range []string{"↑↓ Navigate", "Enter Rules", "H/L Tabs", "R Refresh", "Q Quit"} {
		if !strings.Contains(footer, value) {
			t.Fatalf("Rule Set key hints missing %q: %q", value, footer)
		}
	}
	for _, value := range []string{"Enter Edit", "V View", "D Delete", "Esc Back"} {
		if strings.Contains(footer, value) {
			t.Fatalf("Rule Set key hints contain Rule action %q: %q", value, footer)
		}
	}

	model = update(model, key(tea.KeyEnter))
	footer = lastViewLine(model)
	for _, value := range []string{"Enter Edit", "V View", "D Delete", "Esc Back"} {
		if !strings.Contains(footer, value) {
			t.Fatalf("Rule key hints missing %q: %q", value, footer)
		}
	}
	if strings.Contains(footer, "Enter Rules") {
		t.Fatalf("Rule key hints still contain Rule Set action: %q", footer)
	}
}

func TestModelNavigatesRuleSourceCatalog(t *testing.T) {
	agency := testAgency(t)
	writeNamedRule(t, filepath.Join(agency.Config.RuleSources[0].Path, "testing.md"), "Testing")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyDown))
	model = update(model, key('d'))
	model = update(model, key('y'))
	if _, err := os.Stat(filepath.Join(agency.Config.RuleSources[0].Path, "testing.md")); !os.IsNotExist(err) {
		t.Fatalf("selected Rule source was not deleted: %v", err)
	}
	if _, err := os.Stat(filepath.Join(agency.Config.RuleSources[0].Path, "language.md")); err != nil {
		t.Fatalf("unselected Rule source was deleted: %v", err)
	}
}

func TestModelViewsSelectedRuleSourceWithV(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	updated, command := model.Update(key('v'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Rule source View did not launch Helix")
	}
	if strings.Contains(lastViewLine(model), "Enter/Esc/Q Close") {
		t.Fatalf("Rule source View opened the internal pager:\n%s", model.View().Content)
	}
}

func TestModelLaunchesHelixEditorForRuleSource(t *testing.T) {
	t.Setenv("VISUAL", "")
	t.Setenv("EDITOR", "")
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	updated, command := model.Update(key(tea.KeyEnter))
	if command == nil {
		t.Fatal("edit returned no command")
	}
	_ = updated
}

func TestModelDoesNotAllowCreatingRuleSources(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key('n'))
	if strings.Contains(model.View().Content, "Create Rule") {
		t.Fatalf("Rules view opened create input:\n%s", model.View().Content)
	}
	if len(agency.Rules) != 1 {
		t.Fatalf("Rule catalog changed: %#v", agency.Rules)
	}
}

func TestModelConfirmsAndDeletesRuleSource(t *testing.T) {
	agency := testAgency(t)
	path := filepath.Join(agency.Config.RuleSources[0].Path, "language.md")
	model := sizedModel(t, agency)
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('d'))
	if !strings.Contains(model.View().Content, "Delete Rule source") {
		t.Fatalf("Rule source delete confirmation missing:\n%s", model.View().Content)
	}
	model = update(model, key('y'))
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("Rule source still exists: %v", err)
	}
	if len(agency.Rules) != 0 {
		t.Fatalf("Rule catalog did not reload: %#v", agency.Rules)
	}
}

func TestModelShowsNamespacedRuleAndCopiesIt(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "workspace::Language") {
		t.Fatalf("rule namespace missing:\n%s", model.View().Content)
	}
	model = update(model, key(tea.KeyEnter))
	if !strings.Contains(model.View().Content, "Copy") {
		t.Fatalf("rule action missing copy:\n%s", model.View().Content)
	}
	model = update(model, key(tea.KeyEnter))
	content, err := os.ReadFile(agency.Config.Agents[0].RulePath)
	if err != nil {
		t.Fatal(err)
	}
	for _, value := range []string{"<!-- agency:rules:start -->", "# Language", "Read [Language]("} {
		if !strings.Contains(string(content), value) {
			t.Fatalf("runtime rule missing %q:\n%s", value, content)
		}
	}
}

func TestModelShowsShortAgentRuleActions(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))

	view := ansi.Strip(model.View().Content)
	for _, value := range []string{"View", "Delete", "Cancel"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Agent Rule action missing %q:\n%s", value, view)
		}
	}
	for _, value := range []string{"view source", "view agent", "delete from agent"} {
		if strings.Contains(view, value) {
			t.Fatalf("Agent Rule action still contains %q:\n%s", value, view)
		}
	}
}

func TestModelRuleViewUsesExternalViewer(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))

	updated, command := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Rule View did not launch the external viewer")
	}
	if strings.Contains(model.View().Content, "Enter/Esc/Q Close") {
		t.Fatalf("Rule View opened the internal pager:\n%s", model.View().Content)
	}
}

func TestModelAgentInstructionsViewUsesExternalViewer(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))

	updated, command := model.Update(key('v'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Show AGENTS.md did not launch the external viewer")
	}
	if strings.Contains(model.View().Content, "Enter/Esc/Q Close") {
		t.Fatalf("Show AGENTS.md opened the internal pager:\n%s", model.View().Content)
	}
}

func TestModelViewShowsMissingFileError(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key('l'))
	if err := os.Remove(filepath.Join(agency.Config.RuleSources[0].Path, "language.md")); err != nil {
		t.Fatal(err)
	}

	updated, command := model.Update(key('v'))
	model = updated.(*tui.Model)
	if command != nil {
		t.Fatal("missing Rule source unexpectedly launched the viewer")
	}
	view := model.View().Content
	if !strings.Contains(view, "Error") || !strings.Contains(view, "read file for viewing") {
		t.Fatalf("missing Rule source error not shown:\n%s", view)
	}
}

func TestModelCustomRuleViewUsesExternalViewer(t *testing.T) {
	agency := testAgency(t)
	path := agency.Config.Agents[0].RulePath
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("# Local Agent Instructions\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('j'))
	model = update(model, key(tea.KeyEnter))

	updated, command := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatalf("custom Rule View did not launch Helix:\n%s", model.View().Content)
	}
}

func TestModelAgentSkillShortcutUsesExternalViewer(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))

	updated, command := model.Update(key('v'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatalf("Agent Skill View did not launch Helix:\n%s", model.View().Content)
	}
}

func TestModelCopiesMissingSkillFromSelectedAgent(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	if view := model.View().Content; !strings.Contains(view, "personal:example") || !strings.Contains(view, "missing") {
		t.Fatalf("Agent skill view missing source skill:\n%s", view)
	}
	model = update(model, key(tea.KeyEnter))
	view := ansi.Strip(model.View().Content)
	for _, value := range []string{"Copy", "View", "Cancel"} {
		if !strings.Contains(view, value) {
			t.Fatalf("missing Skill action missing %q:\n%s", value, view)
		}
	}
	for _, value := range []string{"view source", "view runtime", "delete", "diff", "overwrite"} {
		if strings.Contains(view, value) {
			t.Fatalf("missing Skill action contains %q:\n%s", value, view)
		}
	}
	model = update(model, key(tea.KeyEnter))
	runtime := filepath.Join(agency.Config.Agents[0].SkillPath, "example", "SKILL.md")
	if _, err := os.Stat(runtime); err != nil {
		t.Fatalf("runtime skill missing: %v", err)
	}
	if !strings.Contains(model.View().Content, "synced") {
		t.Fatalf("skill status did not reload:\n%s", model.View().Content)
	}
}

func TestModelShowsSyncedSkillActions(t *testing.T) {
	agency := testAgency(t)
	row := agency.Skills.SourceRows()[0]
	if _, err := agency.Skills.Copy(row, "Codex", false); err != nil {
		t.Fatal(err)
	}

	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	view := ansi.Strip(model.View().Content)
	for _, value := range []string{"View", "Delete", "Cancel"} {
		if !strings.Contains(view, value) {
			t.Fatalf("synced Skill action missing %q:\n%s", value, view)
		}
	}
	for _, value := range []string{"Copy", "Overwrite", "Diff", "view source", "view runtime"} {
		if strings.Contains(view, value) {
			t.Fatalf("synced Skill action contains %q:\n%s", value, view)
		}
	}

	updated, command := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("synced Skill View did not launch Helix")
	}
}

func TestModelDeletesSyncedAgentSkillWithoutConfirmation(t *testing.T) {
	agency := testAgency(t)
	row := agency.Skills.SourceRows()[0]
	if _, err := agency.Skills.Copy(row, "Codex", false); err != nil {
		t.Fatal(err)
	}
	runtime := filepath.Join(agency.Config.Agents[0].SkillPath, "example")
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))

	if _, err := os.Stat(runtime); !os.IsNotExist(err) {
		t.Fatalf("synced Agent Skill still exists: %v", err)
	}
	if strings.Contains(model.View().Content, "Confirm") {
		t.Fatalf("synced Agent Skill Delete requested confirmation:\n%s", model.View().Content)
	}
}

func TestModelOverwritesAgentSkillWithoutConfirmation(t *testing.T) {
	agency := testAgency(t)
	runtime := filepath.Join(agency.Config.Agents[0].SkillPath, "example")
	writeSkill(t, runtime, "example", "old")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	view := ansi.Strip(model.View().Content)
	for _, value := range []string{"Overwrite", "Diff", "Delete", "Cancel"} {
		if !strings.Contains(view, value) {
			t.Fatalf("overwrite Skill action missing %q:\n%s", value, view)
		}
	}
	for _, value := range []string{"View", "view runtime", "view source", "Copy"} {
		if strings.Contains(view, value) {
			t.Fatalf("overwrite Skill action contains %q:\n%s", value, view)
		}
	}
	model = update(model, key(tea.KeyEnter))
	content, err := os.ReadFile(filepath.Join(runtime, "body.txt"))
	if err != nil || string(content) != "source" {
		t.Fatalf("overwritten body = %q, error = %v", content, err)
	}
	if strings.Contains(model.View().Content, "Confirm") {
		t.Fatalf("Agent Skill Overwrite requested confirmation:\n%s", model.View().Content)
	}
}

func TestModelOverwritesAgentRuleWithoutConfirmation(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))

	sourcePath := filepath.Join(agency.Config.RuleSources[0].Path, "language.md")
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
	model = update(model, key(tea.KeyEnter))

	runtimeContent, err := os.ReadFile(agency.Config.Agents[0].RulePath)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(runtimeContent), "Use when choosing response language") {
		t.Fatalf("Agent Rule was not overwritten:\n%s", runtimeContent)
	}
	if strings.Contains(model.View().Content, "Confirm") {
		t.Fatalf("Agent Rule Overwrite requested confirmation:\n%s", model.View().Content)
	}
}

func TestModelShowsRuntimeOnlySkillAsExtra(t *testing.T) {
	agency := testAgency(t)
	writeSkill(t, filepath.Join(agency.Config.Agents[0].SkillPath, "manual"), "manual", "manual")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	for _, value := range []string{"manual", "extra"} {
		if !strings.Contains(model.View().Content, value) {
			t.Fatalf("extra skill missing %q:\n%s", value, model.View().Content)
		}
	}

	model = update(model, key('j'))
	model = update(model, key(tea.KeyEnter))
	view := ansi.Strip(model.View().Content)
	for _, value := range []string{"View", "Delete", "Cancel"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Extra Skill action missing %q:\n%s", value, view)
		}
	}
	for _, value := range []string{"Copy", "Overwrite", "Diff", "view source", "view runtime"} {
		if strings.Contains(view, value) {
			t.Fatalf("Extra Skill action contains %q:\n%s", value, view)
		}
	}

	updated, command := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Extra Skill View did not launch Helix")
	}
}

func TestModelConfirmsExtraSkillDelete(t *testing.T) {
	agency := testAgency(t)
	writeSkill(t, filepath.Join(agency.Config.Agents[0].SkillPath, "manual"), "manual", "manual")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	model = update(model, key('j'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))

	if !strings.Contains(model.View().Content, "Confirm") {
		t.Fatalf("Extra Skill Delete skipped confirmation:\n%s", model.View().Content)
	}
}

func TestModelConfirmsCustomRuleDelete(t *testing.T) {
	agency := testAgency(t)
	path := agency.Config.Agents[0].RulePath
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("# Local Agent Instructions\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('j'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyRight))
	model = update(model, key(tea.KeyEnter))

	if !strings.Contains(model.View().Content, "Confirm") {
		t.Fatalf("Custom Rule Delete skipped confirmation:\n%s", model.View().Content)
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
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	view := ansi.Strip(model.View().Content)
	for _, value := range []string{"invalid skill", "View", "Cancel"} {
		if !strings.Contains(view, value) {
			t.Fatalf("invalid Skill action missing %q:\n%s", value, view)
		}
	}
	for _, value := range []string{"Copy", "Delete", "Diff", "Overwrite", "view source"} {
		if strings.Contains(view, value) {
			t.Fatalf("invalid Skill action contains %q:\n%s", value, view)
		}
	}
}

func TestModelDiffsAndDeletesOverwriteSkill(t *testing.T) {
	agency := testAgency(t)
	runtime := filepath.Join(agency.Config.Agents[0].SkillPath, "example")
	writeSkill(t, runtime, "example", "old")
	if err := agency.Reload(); err != nil {
		t.Fatal(err)
	}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyRight))
	updated, command := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Skill Diff did not launch Helix")
	}
	model = update(model, key(tea.KeyEnter))
	for range 2 {
		model = update(model, key(tea.KeyRight))
	}
	model = update(model, key(tea.KeyEnter))
	if _, err := os.Stat(runtime); !os.IsNotExist(err) {
		t.Fatalf("runtime skill still exists: %v", err)
	}
	if strings.Contains(model.View().Content, "Confirm") {
		t.Fatalf("managed Agent Skill Delete requested confirmation:\n%s", model.View().Content)
	}
}

func TestModelDiffsViewsAndDeletesManagedRule(t *testing.T) {
	agency := testAgency(t)
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key(tea.KeyEnter))
	sourcePath := filepath.Join(agency.Config.RuleSources[0].Path, "language.md")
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
	updated, command := model.Update(key(tea.KeyEnter))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Rule Diff did not launch Helix")
	}
	updated, command = model.Update(key('v'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("Agent instruction View did not launch Helix")
	}
	model = update(model, key(tea.KeyEnter))
	for range 3 {
		model = update(model, key(tea.KeyRight))
	}
	model = update(model, key(tea.KeyEnter))
	runtimeContent, err := os.ReadFile(agency.Config.Agents[0].RulePath)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(runtimeContent), "# Language") {
		t.Fatalf("managed rule still exists:\n%s", runtimeContent)
	}
	if strings.Contains(model.View().Content, "Confirm") {
		t.Fatalf("managed Agent Rule Delete requested confirmation:\n%s", model.View().Content)
	}
}

func TestModelNavigationReloadAndCancel(t *testing.T) {
	model := sizedModel(t, testAgency(t))
	model = update(model, key('l'))
	for _, message := range []tea.KeyPressMsg{
		key(tea.KeyDown), key(tea.KeyUp), key(tea.KeyRight), key(tea.KeyLeft), key('r'), key(tea.KeyEnter), key(tea.KeyEscape),
	} {
		model = update(model, message)
	}
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	model = update(model, key('l'))
	model = update(model, key(tea.KeyEscape))
	if !strings.Contains(model.View().Content, "Rule Path") {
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
				writeNamedRule(t, filepath.Join(agency.Config.RuleSources[0].Path, "testing.md"), "Testing")
			},
			showData: func(model *tui.Model) *tui.Model { return update(model, key(tea.KeyEnter)) },
			want:     "workspace::Testing",
		},
		{
			name:     "Rules",
			openPage: func(model *tui.Model) *tui.Model { return update(model, key('l')) },
			addSource: func(t *testing.T, agency *app.Agency) {
				writeNamedRule(t, filepath.Join(agency.Config.RuleSources[0].Path, "testing.md"), "Testing")
			},
			showData: func(model *tui.Model) *tui.Model { return model },
			want:     "Testing",
		},
		{
			name: "Usage",
			openPage: func(model *tui.Model) *tui.Model {
				model = update(model, key(tea.KeyEnter))
				model = update(model, key('l'))
				return update(model, key('l'))
			},
			addSource: func(t *testing.T, agency *app.Agency) {
				writeNamedRule(t, filepath.Join(agency.Config.RuleSources[0].Path, "testing.md"), "Testing")
			},
			showData: func(model *tui.Model) *tui.Model { return update(model, key('l')) },
			want:     "workspace::Testing",
		},
		{
			name: "Skills",
			openPage: func(model *tui.Model) *tui.Model {
				model = update(model, key('l'))
				return update(model, key('l'))
			},
			addSource: func(t *testing.T, agency *app.Agency) {
				writeSkill(t, filepath.Join(agency.Config.SkillSources[0].Path, "testing"), "testing", "source")
			},
			showData: func(model *tui.Model) *tui.Model { return model },
			want:     "personal:testing",
		},
		{
			name: "Agent Skills",
			openPage: func(model *tui.Model) *tui.Model {
				model = update(model, key(tea.KeyEnter))
				return update(model, key('l'))
			},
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

func TestModelShowsRefreshFailure(t *testing.T) {
	agency := testAgency(t)
	if err := os.Remove(filepath.Join(agency.Config.RuleSources[0].Path, "language.md")); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(agency.Config.RuleSources[0].Path); err != nil {
		t.Fatal(err)
	}

	model := update(sizedModel(t, agency), key('R'))
	view := model.View().Content
	if !strings.Contains(view, "Error") || !strings.Contains(view, "no such file") {
		t.Fatalf("refresh failure is not visible:\n%s", view)
	}
	if footer := lastViewLine(model); !strings.Contains(footer, "Any key Close") {
		t.Fatalf("error key hints missing: %q", footer)
	}
	if strings.Contains(ansi.Strip(view), "Press any key to close") {
		t.Fatalf("error duplicates key hints inside modal:\n%s", view)
	}
}

func TestModelLoadsAndRendersUsageWithoutColor(t *testing.T) {
	agency := testAgency(t)
	reader := &stubUsageReader{snapshot: usage.Snapshot{
		AgentID:      "codex",
		AccountEmail: "wonjae.kim@bucketplace.net",
		AccountPlan:  "pro",
		UpdatedAt:    time.Now().Add(-2 * time.Minute),
		Limits: []usage.Limit{{
			ID:   "codex",
			Name: "General",
			Windows: []usage.Window{
				{Kind: "Primary", UsedPercent: 27, Duration: 5 * time.Hour, ResetsAt: time.Now().Add(3*time.Hour + 12*time.Minute)},
				{Kind: "Secondary", UsedPercent: 59, Duration: 7 * 24 * time.Hour, ResetsAt: time.Now().Add(2*24*time.Hour + 8*time.Hour)},
			},
		}},
	}}
	agency.Usage = reader
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	updated, command := model.Update(key('l'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("entering Usage did not start a read")
	}
	updated, refreshCommand := model.Update(command())
	model = updated.(*tui.Model)
	if refreshCommand == nil {
		t.Fatal("loaded Usage did not schedule automatic refresh")
	}
	view := model.View().Content
	if height := len(strings.Split(ansi.Strip(view), "\n")); height != 30 {
		t.Fatalf("Usage view height = %d, want 30:\n%s", height, view)
	}
	for _, value := range []string{"Codex · General", "5h", "73% left", "Weekly", "41% left", "resets in", "Synced 2m ago", "Auto refresh 1m"} {
		if !strings.Contains(view, value) {
			t.Fatalf("Usage view missing %q:\n%s", value, view)
		}
	}
	if count := strings.Count(ansi.Strip(view), "R Refresh"); count != 1 {
		t.Fatalf("Usage R Refresh count = %d, want 1:\n%s", count, view)
	}
	if !strings.Contains(ansi.Strip(view), "wonjae.kim@bucketplace.net · Pro│\n│Codex · General") {
		t.Fatalf("Usage account and quota header are not on separate lines:\n%s", view)
	}
	barWidth := 0
	for _, field := range strings.Fields(ansi.Strip(view)) {
		if strings.ContainsAny(field, "█▏▎▍▌▋▊▉░") {
			barWidth = utf8.RuneCountInString(field)
			break
		}
	}
	if barWidth != 33 {
		t.Fatalf("Usage bar width = %d, want 33 (30%% of 110 columns):\n%s", barWidth, view)
	}
	if reader.calls != 1 {
		t.Fatalf("Usage reads = %d, want 1", reader.calls)
	}

	updated, command = model.Update(key('R'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("R did not refresh Usage")
	}
	model = update(model, command())
	if reader.calls != 2 {
		t.Fatalf("Usage reads after R = %d, want 2", reader.calls)
	}

	model = update(model, key(tea.KeyEnter))
	view = model.View().Content
	if strings.Contains(view, "Enter details") || strings.Contains(view, "Usage details") {
		t.Fatalf("Usage still exposes detail view:\n%s", view)
	}
	if !strings.Contains(view, "Codex · General") {
		t.Fatalf("Enter left Usage view:\n%s", view)
	}
}

func TestModelKeepsUsageHeaderAndFooterSpacingWithoutAccount(t *testing.T) {
	agency := testAgency(t)
	agency.Config.Agents[0].ID = "claude"
	agency.Config.Agents[0].Name = "Claude"
	agency.Agents.Items[0].Name = "Claude"
	agency.Usage = &stubUsageReader{snapshot: usage.Snapshot{
		AgentID:   "claude",
		UpdatedAt: time.Now(),
		Limits: []usage.Limit{{
			ID:   "claude",
			Name: "All Models",
			Windows: []usage.Window{
				{Kind: "Primary", UsedPercent: 25, Duration: 5 * time.Hour},
				{Kind: "Secondary", UsedPercent: 50, Duration: 7 * 24 * time.Hour},
			},
		}},
	}}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	updated, command := model.Update(key('l'))
	model = updated.(*tui.Model)
	model = update(model, command())

	lines := strings.Split(ansi.Strip(model.View().Content), "\n")
	titleLine := lineContaining(lines, "Claude · All Models")
	statusLine := lineContaining(lines, "Synced just now · Auto refresh 1m")
	footerLine := lineContaining(lines, "R Refresh")
	if titleLine < 2 {
		t.Fatalf("Usage title line = %d, want account row reserved:\n%s", titleLine, model.View().Content)
	}
	if statusLine != len(lines)-3 {
		t.Fatalf("Usage status line = %d, want %d:\n%s", statusLine, len(lines)-3, model.View().Content)
	}
	if footerLine != len(lines)-1 {
		t.Fatalf("Usage key hints line = %d, want %d:\n%s", footerLine, len(lines)-1, model.View().Content)
	}
}

func TestModelRendersFractionalRemainingPercentage(t *testing.T) {
	agency := testAgency(t)
	agency.Config.Agents[0].ID = "antigravity"
	agency.Config.Agents[0].Name = "Antigravity"
	agency.Agents.Items[0].Name = "Antigravity"
	agency.Usage = &stubUsageReader{snapshot: usage.Snapshot{
		AgentID: "antigravity",
		Limits: []usage.Limit{{
			ID:      "gemini",
			Name:    "Gemini Models",
			Windows: []usage.Window{{UsedPercent: 0.11, Duration: 5 * time.Hour}},
		}},
	}}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	updated, command := model.Update(key('l'))
	model = updated.(*tui.Model)
	model = update(model, command())

	view := ansi.Strip(model.View().Content)
	if !strings.Contains(view, "99.89% left") {
		t.Fatalf("fractional remaining percentage missing:\n%s", view)
	}
	if strings.Contains(view, "Models & Quota") || strings.Contains(view, "Models within this group") {
		t.Fatalf("Usage contains unintended detailed layout:\n%s", view)
	}
	lines := strings.Split(view, "\n")
	if statusLine := lineContaining(lines, "Auto refresh 1m"); statusLine != len(lines)-3 {
		t.Fatalf("Usage status line = %d, want %d:\n%s", statusLine, len(lines)-3, view)
	}
	if footerLine := lineContaining(lines, "R Refresh"); footerLine != len(lines)-1 {
		t.Fatalf("Usage key hints line = %d, want %d:\n%s", footerLine, len(lines)-1, view)
	}
}

func lineContaining(lines []string, value string) int {
	for index, line := range lines {
		if strings.Contains(line, value) {
			return index
		}
	}
	return -1
}

type stubUsageReader struct {
	snapshot usage.Snapshot
	err      error
	calls    int
}

func (reader *stubUsageReader) Read(_ context.Context, _ string) (usage.Snapshot, error) {
	reader.calls++
	return reader.snapshot, reader.err
}

func TestModelShowsUnsupportedUsageWithoutFailing(t *testing.T) {
	agency := testAgency(t)
	agency.Usage = &stubUsageReader{err: fmt.Errorf("%w: no supported quota source", usage.ErrUnavailable)}
	model := sizedModel(t, agency)
	model = update(model, key(tea.KeyEnter))
	model = update(model, key('l'))
	updated, command := model.Update(key('l'))
	model = updated.(*tui.Model)
	if command == nil {
		t.Fatal("entering Usage did not start a read")
	}
	model = update(model, command())
	view := model.View().Content
	if !strings.Contains(view, "Usage unavailable") || !strings.Contains(view, "no supported quota source") {
		t.Fatalf("unavailable Usage missing:\n%s", view)
	}
}

func TestModelPersistsAndRestoresPrimaryTab(t *testing.T) {
	statePath := filepath.Join(t.TempDir(), "agency", "ui-state.json")
	model := tui.NewModel(testAgency(t), statePath)
	model = update(model, key('l'))
	model = update(model, key('l'))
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
	footer := lastViewLine(model)
	for _, value := range []string{"Y Confirm", "Any other key Cancel"} {
		if !strings.Contains(footer, value) {
			t.Fatalf("quit confirmation key hints missing %q: %q", value, footer)
		}
	}
	if strings.Contains(ansi.Strip(model.View().Content), "Press y to confirm") {
		t.Fatalf("quit confirmation duplicates key hints inside modal:\n%s", model.View().Content)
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

func lastViewLine(model *tui.Model) string {
	lines := strings.Split(ansi.Strip(model.View().Content), "\n")
	return lines[len(lines)-1]
}

func assertPrimaryTabState(t *testing.T, statePath, tab string) {
	t.Helper()
	content, err := os.ReadFile(statePath)
	if err != nil {
		t.Fatal(err)
	}
	want := `"primary_tab": "` + tab + `"`
	if !strings.Contains(string(content), want) {
		t.Fatalf("state = %q, want %q", content, want)
	}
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
	rules := filepath.Join(root, "Rules")
	skills := filepath.Join(root, "Skills")
	if err := os.MkdirAll(rules, 0o755); err != nil {
		t.Fatal(err)
	}
	writeRule(t, filepath.Join(rules, "language.md"))
	writeSkill(t, filepath.Join(skills, "example"), "example", "source")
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
		t.Fatal(err)
	}
	return loaded
}

func writeRule(t *testing.T, path string) {
	t.Helper()
	writeNamedRule(t, path, "Language")
}

func writeNamedRule(t *testing.T, path, title string) {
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
