package tui

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"strings"
	"time"

	"charm.land/bubbles/v2/table"
	"charm.land/bubbles/v2/viewport"
	tea "charm.land/bubbletea/v2"
	"charm.land/lipgloss/v2"
	"github.com/alecthomas/chroma/v2/quick"
	"github.com/charmbracelet/x/ansi"

	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/editor"
	"gitlab.com/wonjaek36/fireflies/agency/internal/skills"
	"gitlab.com/wonjaek36/fireflies/agency/internal/usage"
)

const (
	appVersion                  = "0.0.1"
	appLabel                    = "Agency (" + appVersion + ")"
	headerMinimumGap            = 2
	defaultWidth                = 80
	defaultHeight               = 24
	ruleFound                   = "✓"
	ruleAbsent                  = "✗"
	ruleColumnTitle             = "Rule"
	ruleNamespace               = "::"
	ruleTruncationTail          = "..."
	ruleTextPadding             = 2
	ruleMinimumWidth            = len(ruleColumnTitle) + ruleTextPadding
	ruleTruncatedWidth          = len(ruleTruncationTail) + ruleTextPadding
	ruleTableOverhead           = 6
	ruleStatusWidth             = 10
	ruleListTitleMaxWidth       = 24
	ruleListPathMaxWidth        = 32
	ruleListStatusWidth         = len("Invalid")
	ruleListDescriptionMinWidth = 20
	ruleListTableOverhead       = 12
	skillColumnTitle            = "Skill"
	skillPathColumnTitle        = "Relative Path"
	skillColumnMinimumWidth     = len(skillColumnTitle)
	skillPathMinimumWidth       = len(skillPathColumnTitle)
	skillColumnWidthPercent     = 35
	skillSourceTableOverhead    = 8
	skillStatusColumnWidth      = 10
	tableBorderHeight           = 2
	tableHeaderHeight           = 1
	deleteRuleAction            = "delete rule"
	overwriteRuleAction         = "overwrite rule"
	markdownLexer               = "markdown"
	syntaxHighlightFormatter    = "terminal256"
	syntaxHighlightTheme        = "dracula"
	usageBarWidthPercent        = 30
	usageBarMinimumWidth        = 10
	usageRefreshInterval        = time.Minute
	usageFrameChromeHeight      = 4
	pagerViewportChromeHeight   = 4
	percentageTotal             = 100
	fractionalBlockParts        = 8
)

var invalidTextStyle = lipgloss.NewStyle().Foreground(lipgloss.Color("#ff5f5f"))

type primaryTab int

const (
	agentTab primaryTab = iota
	ruleSourcesTab
	skillsTab
)

const primaryTabCount = int(skillsTab) + 1

type detailTab int

const (
	rulesTab detailTab = iota
	agentSkillsTab
	usageTab
)

const detailTabCount = int(usageTab) + 1

type ruleSourceFocus int

const (
	ruleSetFocus ruleSourceFocus = iota
	ruleListFocus
)

type skillSourceFocus int

const (
	skillSetFocus skillSourceFocus = iota
	skillListFocus
)

type uiState struct {
	PrimaryTab string `json:"primary_tab"`
}

type editorFinishedMsg struct {
	err error
}

type usageLoadedMsg struct {
	agentID    string
	generation int
	snapshot   usage.Snapshot
	err        error
}

type usageRefreshMsg struct {
	generation int
}

type keyHint struct {
	key   string
	label string
}

type tableID string

const (
	agentTableID       tableID = "agents"
	ruleSetTableID     tableID = "rule-sets"
	sourceRuleTableID  tableID = "source-rules"
	agentRuleTableID   tableID = "agent-rules"
	agentSkillTableID  tableID = "agent-skills"
	skillSetTableID    tableID = "skill-sets"
	skillSourceTableID tableID = "skill-sources"
)

type Model struct {
	agency          *app.Agency
	statePath       string
	activeTab       primaryTab
	detailOpen      bool
	detailTab       detailTab
	agentRow        int
	ruleRow         int
	ruleSetRow      int
	sourceRuleRow   int
	ruleFocus       ruleSourceFocus
	skillSetRow     int
	skillRow        int
	skillFocus      skillSourceFocus
	agentSkillRow   int
	confirmQuit     bool
	confirmAction   string
	confirmMessage  string
	actionOpen      bool
	actionTitle     string
	actionChoices   []string
	actionIndex     int
	actionRow       skills.TableRow
	actionTarget    string
	inputOpen       bool
	inputTitle      string
	inputAction     string
	inputError      string
	inputValue      string
	inputSource     config.NamedPath
	pendingRuleEdit *agent.RuleEdit
	errorMessage    string
	pagerOpen       bool
	pagerTitle      string
	pager           viewport.Model
	usageSnapshot   usage.Snapshot
	usageError      error
	usageAgentID    string
	usageLoading    bool
	usageGeneration int
	tableStarts     map[tableID]int
	width           int
	height          int
}

func NewModel(agency *app.Agency, statePath string) *Model {
	model := &Model{
		agency:      agency,
		statePath:   statePath,
		tableStarts: make(map[tableID]int),
		width:       defaultWidth,
		height:      defaultHeight,
	}
	model.restoreState()
	return model
}

func Run(agency *app.Agency) error {
	statePath := ""
	if configDirectory, err := os.UserConfigDir(); err == nil {
		statePath = filepath.Join(configDirectory, "agency", "ui-state.json")
	}
	_, err := tea.NewProgram(NewModel(agency, statePath)).Run()
	return err
}

func (model *Model) Init() tea.Cmd {
	return nil
}

func (model *Model) Update(message tea.Msg) (tea.Model, tea.Cmd) {
	switch message := message.(type) {
	case tea.WindowSizeMsg:
		model.width = max(1, message.Width)
		model.height = max(1, message.Height)
		if model.pagerOpen {
			model.pager.SetWidth(max(1, model.width-2))
			model.pager.SetHeight(max(1, model.height-pagerViewportChromeHeight))
		}
	case tea.KeyPressMsg:
		if message.String() == "ctrl+c" {
			return model, tea.Quit
		}
		if model.errorMessage != "" {
			model.errorMessage = ""
			return model, nil
		}
		if model.pagerOpen {
			switch message.String() {
			case "q", "esc", "enter":
				model.pagerOpen = false
				return model, nil
			}
			var command tea.Cmd
			model.pager, command = model.pager.Update(message)
			return model, command
		}
		if model.inputOpen {
			switch message.String() {
			case "esc":
				model.inputOpen = false
				model.inputError = ""
				return model, nil
			case "enter":
				return model, model.submitInput()
			case "backspace", "ctrl+h":
				value := []rune(model.inputValue)
				if len(value) > 0 {
					model.inputValue = string(value[:len(value)-1])
				}
				return model, nil
			}
			value := []rune(message.String())
			if len(value) == 1 && value[0] >= ' ' {
				model.inputValue += string(value[0])
			}
			return model, nil
		}
		if model.confirmQuit {
			model.confirmQuit = false
			if message.String() == "y" || message.String() == "Y" {
				return model, tea.Quit
			}
			return model, nil
		}
		if model.confirmAction != "" {
			action := model.confirmAction
			model.confirmAction = ""
			if message.String() == "y" || message.String() == "Y" {
				model.executeConfirmedAction(action)
			}
			return model, nil
		}
		if model.actionOpen {
			return model.handleActionKey(message)
		}
		switch message.String() {
		case "q":
			model.confirmQuit = true
		case "l":
			return model, model.moveTab(1)
		case "h":
			return model, model.moveTab(-1)
		case "down", "j":
			model.moveDown()
		case "up", "k":
			model.moveUp()
		case "enter":
			if model.activeTab == agentTab && !model.detailOpen && model.selectedAgentExists() {
				model.detailOpen = true
				model.detailTab = rulesTab
				model.ruleRow = 0
			} else if model.activeTab == agentTab && model.detailOpen && model.detailTab == rulesTab {
				model.openSelectedRule()
			} else if model.activeTab == agentTab && model.detailOpen && model.detailTab == agentSkillsTab {
				model.openAgentSkillAction()
			} else if model.activeTab == ruleSourcesTab {
				if model.ruleFocus == ruleSetFocus {
					if len(model.selectedRuleSetRules()) > 0 {
						model.ruleFocus = ruleListFocus
						model.sourceRuleRow = 0
					}
				} else {
					return model, model.beginRuleSourceEdit()
				}
			} else if model.activeTab == skillsTab {
				if model.skillFocus == skillSetFocus {
					if len(model.selectedSkillSetRows()) > 0 {
						model.skillFocus = skillListFocus
						model.skillRow = 0
					}
				} else {
					model.openSkillSourceAction()
				}
			}
		case "esc":
			if model.activeTab == ruleSourcesTab && model.ruleFocus == ruleListFocus {
				model.ruleFocus = ruleSetFocus
			} else if model.activeTab == skillsTab && model.skillFocus == skillListFocus {
				model.skillFocus = skillSetFocus
			} else if model.detailOpen {
				if model.detailTab == usageTab {
					model.usageGeneration++
				}
				model.detailOpen = false
			} else {
				model.confirmQuit = true
			}
		case "r", "R":
			if err := model.agency.Reload(); err != nil {
				model.errorMessage = err.Error()
				break
			}
			model.clampSelections()
			if model.activeTab == agentTab && model.detailOpen && model.detailTab == usageTab {
				return model, model.loadUsage()
			}
		case "v":
			if model.activeTab == agentTab && model.detailOpen && model.detailTab == rulesTab {
				model.openSelectedAgentInstructions()
			} else if model.activeTab != skillsTab || model.skillFocus == skillListFocus {
				model.openSelectedContent()
			}
		case "n":
			if model.activeTab == skillsTab {
				model.beginSourceCreate()
			}
		case "d":
			if model.activeTab == ruleSourcesTab && model.ruleFocus == ruleListFocus {
				if rule := model.selectedSourceRule(); rule != nil {
					model.confirmAction = "delete rule source"
					model.confirmMessage = "Delete Rule source " + rule.SourcePath + "?"
				}
			}
		}
	case usageLoadedMsg:
		if message.agentID != model.selectedAgentID() || message.generation != model.usageGeneration {
			return model, nil
		}
		model.usageLoading = false
		model.usageSnapshot = message.snapshot
		model.usageError = message.err
		model.usageAgentID = message.agentID
		if model.usageOpen() {
			return model, scheduleUsageRefresh(message.generation)
		}
		return model, nil
	case usageRefreshMsg:
		if message.generation != model.usageGeneration || !model.usageOpen() {
			return model, nil
		}
		return model, model.loadUsage()
	case editorFinishedMsg:
		if model.pendingRuleEdit != nil {
			edit := model.pendingRuleEdit
			model.pendingRuleEdit = nil
			if message.err != nil {
				if rollbackErr := model.agency.CancelRuleEdit(edit); rollbackErr != nil {
					model.errorMessage = message.err.Error() + "; rollback Rule edit: " + rollbackErr.Error()
				} else {
					model.errorMessage = message.err.Error()
				}
				return model, nil
			}
			if err := model.agency.CompleteRuleEdit(edit); err != nil {
				model.errorMessage = err.Error()
				return model, nil
			}
			model.clampSelections()
			return model, nil
		}
		if message.err != nil {
			model.errorMessage = message.err.Error()
			return model, nil
		}
		if err := model.agency.Reload(); err != nil {
			model.errorMessage = err.Error()
			return model, nil
		}
		model.clampSelections()
	}
	return model, nil
}

func (model *Model) moveTab(direction int) tea.Cmd {
	if model.detailOpen {
		leavingUsage := model.detailTab == usageTab
		next := (int(model.detailTab) + direction + detailTabCount) % detailTabCount
		model.detailTab = detailTab(next)
		if leavingUsage {
			model.usageGeneration++
		}
		if model.detailTab == usageTab {
			return model.loadUsage()
		}
		return nil
	}

	next := (int(model.activeTab) + direction + primaryTabCount) % primaryTabCount
	model.activeTab = primaryTab(next)
	model.persistState()
	return nil
}

func (model *Model) View() tea.View {
	if model.pagerOpen {
		panel := bordered(model.pagerTitle, model.pager.View(), model.width)
		view := tea.NewView(panel + "\n" + model.renderKeyHints())
		view.AltScreen = true
		return view
	}
	header := model.renderHeader()
	var content string
	switch model.activeTab {
	case agentTab:
		content = model.renderAgent()
	case ruleSourcesTab:
		content = model.renderRuleSources()
	default:
		content = model.renderSkillSources()
	}
	background := header + "\n" + content + "\n" + model.renderKeyHints()
	modal := ""
	if model.errorMessage != "" {
		modal = bordered("Error", model.errorMessage, min(model.width, max(50, model.width*70/100)))
	} else if model.inputOpen {
		content := "> " + model.inputValue + "█"
		if model.inputError != "" {
			content += "\n\n" + lipgloss.NewStyle().Foreground(lipgloss.Color("#ff5f5f")).Render(model.inputError)
		}
		modal = bordered(model.inputTitle, content, min(model.width, max(50, model.width*70/100)))
	} else if model.confirmQuit {
		modal = bordered(
			"Confirm",
			"Exit Agency?",
			min(model.width, max(30, model.width*65/100)),
		)
	} else if model.confirmAction != "" {
		modal = bordered(
			"Confirm",
			model.confirmMessage,
			min(model.width, max(30, model.width*65/100)),
		)
	} else if model.actionOpen {
		modal = model.renderActionMenu()
	}
	if modal != "" {
		background = centeredOverlay(background, modal, model.width, model.height)
	}
	view := tea.NewView(background)
	view.AltScreen = true
	return view
}

func (model *Model) renderKeyHints() string {
	hints := model.keyHints()
	keyStyle := lipgloss.NewStyle().Bold(true)
	labelStyle := lipgloss.NewStyle().Foreground(lipgloss.Color("#aeb0b8"))
	line := ""
	for _, hint := range hints {
		segment := keyStyle.Render(hint.key) + " " + labelStyle.Render(hint.label)
		candidate := segment
		if line != "" {
			candidate = line + "    " + segment
		}
		if lipgloss.Width(candidate) > model.width {
			break
		}
		line = candidate
	}
	if line == "" && len(hints) > 0 {
		line = keyStyle.Render(hints[0].key) + " " + labelStyle.Render(hints[0].label)
	}
	return ansi.Truncate(line, model.width, "")
}

func (model *Model) keyHints() []keyHint {
	if model.pagerOpen {
		return []keyHint{
			{key: "↑↓", label: "Scroll"},
			{key: "PgUp/PgDn", label: "Page"},
			{key: "Enter/Esc/Q", label: "Close"},
		}
	}
	if model.errorMessage != "" {
		return []keyHint{{key: "Any key", label: "Close"}}
	}
	if model.confirmQuit || model.confirmAction != "" {
		return []keyHint{
			{key: "Y", label: "Confirm"},
			{key: "Any other key", label: "Cancel"},
		}
	}
	if model.inputOpen {
		return []keyHint{
			{key: "Enter", label: "Submit"},
			{key: "Esc", label: "Cancel"},
		}
	}
	if model.actionOpen {
		return []keyHint{
			{key: "←→", label: "Navigate"},
			{key: "Enter", label: "Select"},
			{key: "Esc/Q", label: "Close"},
		}
	}
	if model.activeTab == agentTab && model.detailOpen {
		if model.detailTab == usageTab {
			return []keyHint{
				{key: "H/L", label: "Tabs"},
				{key: "Esc", label: "Back"},
				{key: "R", label: "Refresh"},
				{key: "Q", label: "Quit"},
			}
		}
		hints := []keyHint{
			{key: "↑↓", label: "Navigate"},
			{key: "Enter", label: "Actions"},
		}
		if model.detailTab == rulesTab {
			if filename := model.selectedAgentInstructionFilename(); filename != "" {
				hints = append(hints, keyHint{key: "V", label: "Show " + filename})
			}
		} else {
			hints = append(hints, keyHint{key: "V", label: "View"})
		}
		return append(hints,
			keyHint{key: "H/L", label: "Tabs"},
			keyHint{key: "Esc", label: "Back"},
			keyHint{key: "R", label: "Refresh"},
			keyHint{key: "Q", label: "Quit"},
		)
	}
	if model.activeTab == skillsTab {
		if model.skillFocus == skillListFocus {
			return []keyHint{
				{key: "↑↓", label: "Navigate"},
				{key: "Enter", label: "Actions"},
				{key: "V", label: "View"},
				{key: "N", label: "New"},
				{key: "Esc", label: "Back"},
				{key: "H/L", label: "Tabs"},
				{key: "R", label: "Refresh"},
				{key: "Q", label: "Quit"},
			}
		}
		return []keyHint{
			{key: "↑↓", label: "Navigate"},
			{key: "Enter", label: "Skills"},
			{key: "N", label: "New"},
			{key: "H/L", label: "Tabs"},
			{key: "R", label: "Refresh"},
			{key: "Q", label: "Quit"},
		}
	}
	if model.activeTab == ruleSourcesTab {
		if model.ruleFocus == ruleListFocus {
			return []keyHint{
				{key: "↑↓", label: "Navigate"},
				{key: "Enter", label: "Edit"},
				{key: "V", label: "View"},
				{key: "D", label: "Delete"},
				{key: "Esc", label: "Back"},
				{key: "H/L", label: "Tabs"},
				{key: "R", label: "Refresh"},
				{key: "Q", label: "Quit"},
			}
		}
		return []keyHint{
			{key: "↑↓", label: "Navigate"},
			{key: "Enter", label: "Rules"},
			{key: "H/L", label: "Tabs"},
			{key: "R", label: "Refresh"},
			{key: "Q", label: "Quit"},
		}
	}
	return []keyHint{
		{key: "↑↓", label: "Navigate"},
		{key: "Enter", label: "Open"},
		{key: "H/L", label: "Tabs"},
		{key: "R", label: "Refresh"},
		{key: "Q", label: "Quit"},
	}
}

func centeredOverlay(background, modal string, width, height int) string {
	background = lipgloss.Place(width, height, lipgloss.Left, lipgloss.Top, background)
	x := max(0, (width-lipgloss.Width(modal))/2)
	y := max(0, (height-lipgloss.Height(modal))/2)
	return lipgloss.NewCompositor(
		lipgloss.NewLayer(background),
		lipgloss.NewLayer(modal).X(x).Y(y).Z(1),
	).Render()
}

func (model *Model) renderHeader() string {
	activeStyle := lipgloss.NewStyle().
		Foreground(lipgloss.Color("#f5f5f7")).
		Background(lipgloss.Color("#393c46")).
		Bold(true)
	inactiveStyle := lipgloss.NewStyle().Foreground(lipgloss.Color("#aeb0b8"))
	var tabs string
	if model.detailOpen {
		name := "Agent"
		if selected := model.selectedAgent(); selected != nil {
			name = selected.Name
		}
		rulesStyle := inactiveStyle
		skillsStyle := inactiveStyle
		usageStyle := inactiveStyle
		switch model.detailTab {
		case rulesTab:
			rulesStyle = activeStyle
		case agentSkillsTab:
			skillsStyle = activeStyle
		case usageTab:
			usageStyle = activeStyle
		}
		tabs = inactiveStyle.Bold(true).Render(" "+name+" ") +
			rulesStyle.Render(" Rules ") +
			skillsStyle.Render(" Skills ") +
			usageStyle.Render(" Usage ")
	} else {
		agentsStyle := inactiveStyle
		rulesStyle := inactiveStyle
		skillsStyle := inactiveStyle
		switch model.activeTab {
		case agentTab:
			agentsStyle = activeStyle
		case ruleSourcesTab:
			rulesStyle = activeStyle
		case skillsTab:
			skillsStyle = activeStyle
		}
		tabs = agentsStyle.Render(" Agents ") +
			rulesStyle.Render(" Rules ") +
			skillsStyle.Render(" Skills ")
	}
	if lipgloss.Width(tabs)+headerMinimumGap+lipgloss.Width(appLabel) > model.width {
		return tabs
	}
	gap := strings.Repeat(" ", model.width-lipgloss.Width(tabs)-lipgloss.Width(appLabel))
	return tabs + gap + inactiveStyle.Render(appLabel)
}

func (model *Model) renderActionMenu() string {
	selectedStyle := lipgloss.NewStyle().
		Foreground(lipgloss.Black).
		Background(lipgloss.White).
		Bold(true)
	buttons := make([]string, 0, len(model.actionChoices))
	for index, choice := range model.actionChoices {
		label := " " + choice + " "
		if index == model.actionIndex {
			label = selectedStyle.Render(label)
		}
		buttons = append(buttons, label)
	}
	content := "Choose an action\n\n" + strings.Join(buttons, " ")
	return bordered(model.actionTitle, content, min(model.width, max(30, model.width*70/100)))
}

func (model *Model) renderAgent() string {
	if model.detailOpen {
		return model.renderAgentDetail()
	}
	columns := []table.Column{
		{Title: "Agent", Width: 12},
		{Title: "Rule Path", Width: 32},
		{Title: "Rules", Width: 10},
		{Title: "Status", Width: 14},
	}
	rows := make([]table.Row, 0, len(model.agency.Agents.Items))
	for _, agent := range model.agency.Agents.Items {
		sectionCount := ""
		status := ""
		ruleIndicator := ruleAbsent
		if agent.Rule.Exists {
			ruleIndicator = ruleFound
			sectionCount = fmt.Sprint(agent.SectionCount)
			status = "-"
			if agent.StaleSectionCount > 0 {
				status = fmt.Sprintf("%d Stale", agent.StaleSectionCount)
			}
		}
		rows = append(rows, table.Row{
			agent.Name,
			ruleIndicator + " " + displayPath(agent.Rule.Path),
			sectionCount,
			status,
		})
	}
	return model.renderTable(agentTableID, "", columns, rows, model.agentRow, model.width, model.height-2)
}

func (model *Model) renderRuleSources() string {
	setColumns := []table.Column{
		{Title: "Name", Width: 16},
		{Title: "Path", Width: max(12, model.width-52)},
		{Title: "Rules", Width: 7},
		{Title: "Invalid", Width: 9},
	}
	setRows := make([]table.Row, 0, len(model.agency.Config.RuleSources))
	for _, source := range model.agency.Config.RuleSources {
		ruleCount, invalidCount := model.ruleSetCounts(source.Name)
		setRows = append(setRows, table.Row{
			source.Name,
			displayPath(source.Path),
			fmt.Sprint(ruleCount),
			fmt.Sprint(invalidCount),
		})
	}
	setHeight := min(max(6, len(setRows)+4), max(6, model.height/3))
	sets := model.renderTableWithFocus(
		ruleSetTableID,
		"Rule Sets",
		setColumns,
		setRows,
		model.ruleSetRow,
		model.width,
		setHeight,
		model.ruleFocus == ruleSetFocus,
	)

	selectedSet := model.selectedRuleSet()
	rules := model.selectedRuleSetRules()
	relativePaths := make([]string, len(rules))
	for index, rule := range rules {
		relativePaths[index] = rule.Filename
		if selectedSet != nil {
			if relative, err := filepath.Rel(selectedSet.Path, rule.SourcePath); err == nil {
				relativePaths[index] = relative
			}
		}
	}
	titleWidth, pathWidth, descriptionWidth := ruleListColumnWidths(rules, relativePaths, model.width)
	ruleColumns := []table.Column{
		{Title: "Title", Width: titleWidth},
		{Title: "Relative Path", Width: pathWidth},
		{Title: "Status", Width: ruleListStatusWidth},
		{Title: "Description", Width: descriptionWidth},
	}
	ruleRows := make([]table.Row, 0, len(rules))
	for index, rule := range rules {
		title := rule.Heading
		if title == "" {
			title = rule.Filename
		}
		status := "Valid"
		if rule.Status == agent.Invalid {
			title = invalidTextStyle.Render(title)
			status = invalidTextStyle.Render(string(agent.Invalid))
		}
		ruleRows = append(ruleRows, table.Row{
			title,
			relativePaths[index],
			status,
			truncateDescription(rule.Description, descriptionWidth),
		})
	}
	title := "Rules"
	if selectedSet != nil {
		title += " — " + selectedSet.Name
	}
	ruleHeight := max(6, model.height-2-lipgloss.Height(sets)-1)
	return sets + "\n" + model.renderTableWithFocus(
		sourceRuleTableID,
		title,
		ruleColumns,
		ruleRows,
		model.sourceRuleRow,
		model.width,
		ruleHeight,
		model.ruleFocus == ruleListFocus,
	)
}

func ruleListColumnWidths(rules []agent.RuleSummary, relativePaths []string, terminalWidth int) (int, int, int) {
	minimumTitleWidth := len("Title")
	titleWidth := minimumTitleWidth
	for _, rule := range rules {
		title := rule.Heading
		if title == "" {
			title = rule.Filename
		}
		titleWidth = max(titleWidth, lipgloss.Width(title))
	}
	titleWidth = min(titleWidth, ruleListTitleMaxWidth)

	minimumPathWidth := len("Relative Path")
	pathWidth := minimumPathWidth
	for _, relativePath := range relativePaths {
		pathWidth = max(pathWidth, lipgloss.Width(relativePath))
	}
	pathWidth = min(pathWidth, ruleListPathMaxWidth)

	availableWidth := max(
		minimumTitleWidth+minimumPathWidth+ruleListStatusWidth+ruleListDescriptionMinWidth,
		terminalWidth-ruleListTableOverhead,
	)
	descriptionWidth := availableWidth - titleWidth - pathWidth - ruleListStatusWidth
	if descriptionWidth < ruleListDescriptionMinWidth {
		shortage := ruleListDescriptionMinWidth - descriptionWidth
		pathReduction := min(shortage, pathWidth-minimumPathWidth)
		pathWidth -= pathReduction
		shortage -= pathReduction
		titleWidth -= min(shortage, titleWidth-minimumTitleWidth)
		descriptionWidth = availableWidth - titleWidth - pathWidth - ruleListStatusWidth
	}
	return titleWidth, pathWidth, descriptionWidth
}

func (model *Model) ruleSetCounts(sourceName string) (int, int) {
	count := 0
	invalid := 0
	for _, rule := range model.agency.Rules {
		if rule.SourceName != sourceName {
			continue
		}
		count++
		if rule.Status == agent.Invalid {
			invalid++
		}
	}
	return count, invalid
}

func (model *Model) skillSetCounts(sourceName string) (int, int) {
	count := 0
	invalid := 0
	for _, row := range model.agency.Skills.SourceRows() {
		if row.SourceName != sourceName {
			continue
		}
		count++
		if row.ValidationError != "" {
			invalid++
		}
	}
	return count, invalid
}

func truncateDescription(description string, width int) string {
	value := strings.Join(strings.Fields(description), " ")
	return ansi.Truncate(value, width, ruleTruncationTail)
}

func (model *Model) renderAgentDetail() string {
	selected := model.selectedAgent()
	if selected == nil {
		return ""
	}
	switch model.detailTab {
	case usageTab:
		return model.renderUsage(selected.Name)
	case agentSkillsTab:
		return model.renderAgentSkills(selected.Name)
	}
	columns := []table.Column{
		{Title: ruleColumnTitle, Width: ruleColumnWidth(selected.Summaries, model.width)},
		{Title: "Status", Width: ruleStatusWidth},
	}
	ruleWidth := columns[0].Width
	rows := make([]table.Row, 0, len(selected.Summaries))
	for _, rule := range selected.Summaries {
		name := ruleDisplayName(rule)
		heading := ansi.Truncate(
			name,
			max(len(ruleTruncationTail), ruleWidth-ruleTextPadding),
			ruleTruncationTail,
		)
		status := displayRuleStatus(rule)
		if rule.Status == agent.Invalid {
			heading = invalidTextStyle.Render(heading)
			status = invalidTextStyle.Render(status)
		}
		rows = append(rows, table.Row{
			heading,
			status,
		})
	}
	return model.renderTable(agentRuleTableID, "", columns, rows, model.ruleRow, model.width, model.height-2)
}

func (model *Model) loadUsage() tea.Cmd {
	agentID := model.selectedAgentID()
	if agentID == "" || model.agency.Usage == nil {
		return nil
	}
	model.usageLoading = true
	model.usageError = nil
	model.usageAgentID = agentID
	model.usageGeneration++
	generation := model.usageGeneration
	return func() tea.Msg {
		snapshot, err := model.agency.Usage.Read(context.Background(), agentID)
		return usageLoadedMsg{agentID: agentID, generation: generation, snapshot: snapshot, err: err}
	}
}

func (model *Model) usageOpen() bool {
	return model.activeTab == agentTab && model.detailOpen && model.detailTab == usageTab
}

func scheduleUsageRefresh(generation int) tea.Cmd {
	return tea.Tick(usageRefreshInterval, func(time.Time) tea.Msg {
		return usageRefreshMsg{generation: generation}
	})
}

func (model *Model) renderUsage(agentName string) string {
	if model.usageLoading {
		return model.renderUsageFrame("Loading Usage…")
	}
	if model.usageError != nil {
		return model.renderUsageFrameWithFooter("Usage unavailable\n"+model.usageError.Error(), "Auto refresh 1m")
	}
	if model.usageAgentID != model.selectedAgentID() || len(model.usageSnapshot.Limits) == 0 {
		return model.renderUsageFrameWithFooter("No quota windows returned.", "Auto refresh 1m")
	}
	sections := make([]string, 0, len(model.usageSnapshot.Limits))
	barWidth := max(usageBarMinimumWidth, model.width*usageBarWidthPercent/percentageTotal)
	account := usageAccountLabel(model.usageSnapshot.AccountEmail, model.usageSnapshot.AccountPlan)
	for _, limit := range model.usageSnapshot.Limits {
		name := limit.Name
		if name == "" {
			name = limit.ID
		}
		header := agentName + " · " + name
		lines := []string{header}
		for _, window := range limit.Windows {
			remaining := clampPercentage(percentageTotal - window.UsedPercent)
			line := fmt.Sprintf(
				"%-8s %s  %6s left",
				usageWindowLabel(window),
				renderUsageBar(remaining, barWidth),
				formatPercentage(remaining)+"%",
			)
			if reset := relativeReset(window.ResetsAt, time.Now()); reset != "" {
				line += "   " + reset
			}
			lines = append(lines, line)
		}
		sections = append(sections, strings.Join(lines, "\n"))
	}
	content := strings.Join(sections, "\n\n")
	if account != "" {
		content = alignUsageHeader("", account, model.width-4) + "\n" + content
	} else {
		content = "\n" + content
	}
	footer := "Auto refresh 1m"
	if synced := usageSyncLabel(model.usageSnapshot.UpdatedAt, time.Now()); synced != "" {
		footer = synced + " · " + footer
	}
	return model.renderUsageFrameWithFooter(content, footer)
}

func usageAccountLabel(email, plan string) string {
	if plan == "" {
		return email
	}
	plan = strings.ToUpper(plan[:1]) + plan[1:]
	if email == "" {
		return plan
	}
	return email + " · " + plan
}

func usageSyncLabel(updatedAt, now time.Time) string {
	if updatedAt.IsZero() {
		return ""
	}
	age := max(time.Duration(0), now.Sub(updatedAt))
	switch {
	case age < time.Minute:
		return "Synced just now"
	case age < time.Hour:
		return fmt.Sprintf("Synced %dm ago", int(age/time.Minute))
	case age < 24*time.Hour:
		return fmt.Sprintf("Synced %dh ago", int(age/time.Hour))
	default:
		return fmt.Sprintf("Synced %dd ago", int(age/(24*time.Hour)))
	}
}

func (model *Model) renderUsageFrame(content string) string {
	return lipgloss.NewStyle().
		Border(lipgloss.NormalBorder()).
		Width(max(1, model.width-2)).
		Height(max(1, model.height-2)).
		Render(content)
}

func (model *Model) renderUsageFrameWithFooter(content, footer string) string {
	contentHeight := strings.Count(content, "\n") + 1
	innerHeight := max(1, model.height-usageFrameChromeHeight)
	footerOffset := max(1, innerHeight-contentHeight)
	return model.renderUsageFrame(content + strings.Repeat("\n", footerOffset) + footer)
}

func alignUsageHeader(title, account string, width int) string {
	if account == "" {
		return title
	}
	availableTitleWidth := width - lipgloss.Width(account) - 1
	if availableTitleWidth < 1 {
		return ansi.Truncate(account, width, "")
	}
	title = ansi.Truncate(title, availableTitleWidth, ruleTruncationTail)
	gap := max(1, width-lipgloss.Width(title)-lipgloss.Width(account))
	return title + strings.Repeat(" ", gap) + account
}

func renderUsageBar(remaining float64, width int) string {
	remaining = clampPercentage(remaining)
	totalParts := int(math.Round(remaining * float64(width*fractionalBlockParts) / percentageTotal))
	fullBlocks := totalParts / fractionalBlockParts
	partialParts := totalParts % fractionalBlockParts
	partialBlocks := []string{"", "▏", "▎", "▍", "▌", "▋", "▊", "▉"}
	bar := strings.Repeat("█", fullBlocks)
	if partialParts > 0 {
		bar += partialBlocks[partialParts]
	}
	visibleBlocks := fullBlocks
	if partialParts > 0 {
		visibleBlocks++
	}
	return bar + strings.Repeat("░", width-visibleBlocks)
}

func usageWindowLabel(window usage.Window) string {
	switch window.Duration {
	case 7 * 24 * time.Hour:
		return "Weekly"
	case 30 * 24 * time.Hour:
		return "Monthly"
	case 0:
		return window.Kind
	}
	if window.Duration%(24*time.Hour) == 0 {
		return fmt.Sprintf("%dd", int(window.Duration/(24*time.Hour)))
	}
	if window.Duration%time.Hour == 0 {
		return fmt.Sprintf("%dh", int(window.Duration/time.Hour))
	}
	return window.Duration.String()
}

func relativeReset(reset, now time.Time) string {
	if reset.IsZero() {
		return ""
	}
	remaining := reset.Sub(now)
	if remaining <= 0 {
		return "reset due"
	}
	remaining = remaining.Round(time.Minute)
	days := int(remaining / (24 * time.Hour))
	remaining -= time.Duration(days) * 24 * time.Hour
	hours := int(remaining / time.Hour)
	remaining -= time.Duration(hours) * time.Hour
	minutes := int(remaining / time.Minute)
	parts := make([]string, 0, 3)
	if days > 0 {
		parts = append(parts, fmt.Sprintf("%dd", days))
	}
	if hours > 0 {
		parts = append(parts, fmt.Sprintf("%dh", hours))
	}
	if minutes > 0 && days == 0 {
		parts = append(parts, fmt.Sprintf("%dm", minutes))
	}
	if len(parts) == 0 {
		parts = append(parts, "<1m")
	}
	return "resets in " + strings.Join(parts, " ")
}

func formatPercentage(value float64) string {
	formatted := fmt.Sprintf("%.2f", clampPercentage(value))
	return strings.TrimRight(strings.TrimRight(formatted, "0"), ".")
}

func clampPercentage(value float64) float64 {
	return min(percentageTotal, max(0, value))
}

func (model *Model) renderAgentSkills(targetName string) string {
	sourceRows, err := model.agency.Skills.RowsForTarget(targetName)
	if err != nil {
		return "failed to build Agent skill rows"
	}
	columns := []table.Column{
		{Title: "Skill", Width: max(10, model.width-skillStatusColumnWidth-ruleTableOverhead)},
		{Title: "Status", Width: skillStatusColumnWidth},
	}
	rows := make([]table.Row, 0, len(sourceRows))
	for _, row := range sourceRows {
		name := row.DisplayName
		status := row.Cells[1]
		if row.ValidationError != "" {
			name = invalidTextStyle.Render(name)
			status = invalidTextStyle.Render(status)
		}
		rows = append(rows, table.Row{name, status})
	}
	return model.renderTable(agentSkillTableID, "", columns, rows, model.agentSkillRow, model.width, model.height-2)
}

func displayRuleStatus(rule agent.RuleSummary) string {
	if rule.Status == agent.Invalid {
		return string(agent.Invalid)
	}
	switch rule.Registration {
	case agent.Available:
		return "Missing"
	case agent.Custom:
		return "Custom"
	default:
		return string(rule.Status)
	}
}

func ruleColumnWidth(rules []agent.RuleSummary, terminalWidth int) int {
	width := ruleMinimumWidth
	for _, rule := range rules {
		width = max(width, lipgloss.Width(ruleDisplayName(rule))+ruleTextPadding)
	}
	available := max(ruleTruncatedWidth, terminalWidth-ruleStatusWidth-ruleTableOverhead)
	return min(width, available)
}

func ruleDisplayName(rule agent.RuleSummary) string {
	heading := rule.Heading
	if heading == "" {
		heading = rule.Filename
	}
	if rule.SourceName == "" {
		return heading
	}
	return rule.SourceName + ruleNamespace + heading
}

func (model *Model) renderSkillSources() string {
	setColumns := []table.Column{
		{Title: "Name", Width: 16},
		{Title: "Path", Width: max(12, model.width-52)},
		{Title: "Skills", Width: 7},
		{Title: "Invalid", Width: 9},
	}
	setRows := make([]table.Row, 0, len(model.agency.Config.SkillSources))
	for _, source := range model.agency.Config.SkillSources {
		skillCount, invalidCount := model.skillSetCounts(source.Name)
		setRows = append(setRows, table.Row{
			source.Name,
			displayPath(source.Path),
			fmt.Sprint(skillCount),
			fmt.Sprint(invalidCount),
		})
	}
	setHeight := min(max(6, len(setRows)+4), max(6, model.height/3))
	sets := model.renderTableWithFocus(
		skillSetTableID,
		"Skill Sets",
		setColumns,
		setRows,
		model.skillSetRow,
		model.width,
		setHeight,
		model.skillFocus == skillSetFocus,
	)

	availableWidth := max(
		skillColumnMinimumWidth+skillPathMinimumWidth,
		model.width-skillStatusColumnWidth-skillSourceTableOverhead,
	)
	skillWidth := max(skillColumnMinimumWidth, availableWidth*skillColumnWidthPercent/percentageTotal)
	pathWidth := availableWidth - skillWidth
	columns := []table.Column{
		{Title: skillColumnTitle, Width: skillWidth},
		{Title: skillPathColumnTitle, Width: pathWidth},
		{Title: "Status", Width: skillStatusColumnWidth},
	}
	sourceRows := model.selectedSkillSetRows()
	rows := make([]table.Row, 0, len(sourceRows))
	for _, row := range sourceRows {
		name := row.DisplayName
		relativePath := row.RelativePath
		status := row.Cells[1]
		if row.ValidationError != "" {
			name = invalidTextStyle.Render(name)
			relativePath = invalidTextStyle.Render(relativePath)
			status = invalidTextStyle.Render(status)
		}
		rows = append(rows, table.Row{name, relativePath, status})
	}
	title := "Skills"
	if selectedSet := model.selectedSkillSet(); selectedSet != nil {
		title += " — " + selectedSet.Name
	}
	skillHeight := max(6, model.height-2-lipgloss.Height(sets)-1)
	return sets + "\n" + model.renderTableWithFocus(
		skillSourceTableID,
		title,
		columns,
		rows,
		model.skillRow,
		model.width,
		skillHeight,
		model.skillFocus == skillListFocus,
	)
}

func (model *Model) renderTable(id tableID, title string, columns []table.Column, rows []table.Row, selected, width, height int) string {
	return model.renderTableWithFocus(id, title, columns, rows, selected, width, height, true)
}

func (model *Model) renderTableWithFocus(id tableID, title string, columns []table.Column, rows []table.Row, selected, width, height int, focused bool) string {
	styles := table.DefaultStyles()
	styles.Header = styles.Header.Foreground(lipgloss.Cyan).Bold(true)
	if focused {
		styles.Selected = lipgloss.NewStyle().Reverse(true)
	} else {
		styles.Selected = lipgloss.NewStyle()
	}
	tableHeight := max(2, height-tableBorderHeight)
	rows, selected, model.tableStarts[id] = windowTableRows(
		rows,
		selected,
		max(1, tableHeight-tableHeaderHeight),
		model.tableStarts[id],
	)
	tableModel := table.New(
		table.WithColumns(columns),
		table.WithRows(rows),
		table.WithWidth(max(1, width-2)),
		table.WithHeight(tableHeight),
		table.WithFocused(focused),
		table.WithStyles(styles),
	)
	tableModel.SetCursor(selected)
	return bordered(title, tableModel.View(), width)
}

func windowTableRows(rows []table.Row, selected, visibleCount, start int) ([]table.Row, int, int) {
	if len(rows) <= visibleCount {
		return rows, selected, 0
	}
	selected = min(max(selected, 0), len(rows)-1)
	start = min(max(start, 0), len(rows)-visibleCount)
	if selected < start {
		start = selected
	} else if selected >= start+visibleCount {
		start = selected - visibleCount + 1
	}
	return rows[start : start+visibleCount], selected - start, start
}

func bordered(title, content string, width int) string {
	body := content
	if title != "" {
		titleLine := lipgloss.NewStyle().Bold(true).Render(title)
		body = titleLine + "\n" + content
	}
	return lipgloss.NewStyle().
		Border(lipgloss.NormalBorder()).
		Width(max(1, width-2)).
		Render(body)
}

func displayPath(path string) string {
	home, err := os.UserHomeDir()
	if err != nil {
		return path
	}
	relative, err := filepath.Rel(home, path)
	if err == nil && relative != ".." && !strings.HasPrefix(relative, ".."+string(filepath.Separator)) {
		if relative == "." {
			return "~"
		}
		return filepath.Join("~", relative)
	}
	return path
}

func (model *Model) selectedAgent() *agent.Agent {
	if model.agentRow < 0 || model.agentRow >= len(model.agency.Agents.Items) {
		return nil
	}
	return &model.agency.Agents.Items[model.agentRow]
}

func (model *Model) selectedAgentExists() bool {
	return model.agentRow >= 0 && model.agentRow < len(model.agency.Agents.Items)
}

func (model *Model) selectedAgentInstructionFilename() string {
	selected := model.selectedAgent()
	if selected == nil || selected.Rule.Path == "" {
		return ""
	}
	return filepath.Base(selected.Rule.Path)
}

func (model *Model) selectedAgentID() string {
	if model.agentRow < 0 || model.agentRow >= len(model.agency.Config.Agents) {
		return ""
	}
	return model.agency.Config.Agents[model.agentRow].ID
}

func (model *Model) selectedSourceRule() *agent.RuleSummary {
	rules := model.selectedRuleSetRules()
	if model.sourceRuleRow < 0 || model.sourceRuleRow >= len(rules) {
		return nil
	}
	return &rules[model.sourceRuleRow]
}

func (model *Model) selectedRuleSet() *config.NamedPath {
	if model.ruleSetRow < 0 || model.ruleSetRow >= len(model.agency.Config.RuleSources) {
		return nil
	}
	return &model.agency.Config.RuleSources[model.ruleSetRow]
}

func (model *Model) selectedRuleSetRules() []agent.RuleSummary {
	selected := model.selectedRuleSet()
	if selected == nil {
		return nil
	}
	rules := make([]agent.RuleSummary, 0)
	for _, rule := range model.agency.Rules {
		if rule.SourceName == selected.Name {
			rules = append(rules, rule)
		}
	}
	return rules
}

func (model *Model) selectedSkillSet() *config.NamedPath {
	if model.skillSetRow < 0 || model.skillSetRow >= len(model.agency.Config.SkillSources) {
		return nil
	}
	return &model.agency.Config.SkillSources[model.skillSetRow]
}

func (model *Model) selectedSkillSetRows() []skills.TableRow {
	selected := model.selectedSkillSet()
	if selected == nil {
		return nil
	}
	rows := make([]skills.TableRow, 0)
	for _, row := range model.agency.Skills.SourceRows() {
		if row.SourceName == selected.Name {
			rows = append(rows, row)
		}
	}
	return rows
}

func (model *Model) openSkillSourceAction() {
	rows := model.selectedSkillSetRows()
	if model.skillRow < 0 || model.skillRow >= len(rows) {
		return
	}
	model.actionOpen = true
	model.actionTitle = rows[model.skillRow].DisplayName
	model.actionChoices = []string{"edit source", "view source", "rename", "delete source", "cancel"}
	model.actionIndex = 0
}

func (model *Model) selectedSourceSkill() *skills.TableRow {
	rows := model.selectedSkillSetRows()
	if model.skillRow < 0 || model.skillRow >= len(rows) {
		return nil
	}
	return &rows[model.skillRow]
}

func (model *Model) openAgentSkillAction() {
	selected := model.selectedAgent()
	if selected == nil {
		return
	}
	rows, err := model.agency.Skills.RowsForTarget(selected.Name)
	if err != nil || model.agentSkillRow >= len(rows) {
		return
	}
	row := rows[model.agentSkillRow]
	status := row.Cells[1]
	choices := []string{"view runtime", "delete", "cancel"}
	if status == "missing" {
		choices = []string{"copy", "view source", "cancel"}
	} else if status == "invalid" {
		choices = []string{"view source", "cancel"}
	} else if status == "overwrite" {
		choices = []string{"overwrite", "view runtime", "diff", "view source", "delete", "cancel"}
	} else if status == "ok" {
		choices = []string{"view runtime", "diff", "view source", "delete", "cancel"}
	}
	model.actionOpen = true
	model.actionTitle = status + " skill"
	model.actionChoices = choices
	model.actionIndex = 0
	model.actionRow = row
	model.actionTarget = selected.Name
}

func (model *Model) handleActionKey(message tea.KeyPressMsg) (tea.Model, tea.Cmd) {
	var command tea.Cmd
	switch message.String() {
	case "esc", "q":
		model.actionOpen = false
	case "left", "h":
		model.actionIndex = max(0, model.actionIndex-1)
	case "right", "l":
		model.actionIndex = nextIndex(model.actionIndex, len(model.actionChoices))
	case "enter":
		choice := model.actionChoices[model.actionIndex]
		model.actionOpen = false
		command = model.executeAction(choice)
	}
	return model, command
}

func (model *Model) executeAction(choice string) tea.Cmd {
	if model.activeTab == skillsTab {
		return model.executeSkillSourceAction(choice)
	}
	if model.activeTab == agentTab && model.detailOpen && model.detailTab == rulesTab {
		model.executeRuleAction(choice)
		return nil
	}
	switch choice {
	case "copy":
		_, _ = model.agency.Skills.Copy(model.actionRow, model.actionTarget, false)
		model.clampSelections()
	case "overwrite", "delete":
		destination := model.actionRow.TargetPaths[model.actionTarget]
		if destination == "" {
			destination = model.actionRow.Skill
		}
		model.confirmAction = choice
		if choice == "overwrite" {
			model.confirmMessage = "Overwrite " + model.actionTarget + ":" + model.actionRow.Skill + " with " + model.actionRow.DisplayName + "?"
		} else {
			model.confirmMessage = "delete " + destination + "?"
		}
	case "diff":
		model.openSkillDiff(
			model.actionRow.SourcePath,
			model.actionRow.TargetPaths[model.actionTarget],
			model.actionRow.Skill+" diff",
		)
	case "view source", "view runtime":
		path := model.actionRow.SourcePath
		title := "source"
		if choice == "view runtime" {
			path = model.actionRow.TargetPaths[model.actionTarget]
			title = "runtime"
		}
		model.openSkillPager(path, title)
	}
	return nil
}

func (model *Model) beginSourceCreate() {
	if model.activeTab != skillsTab {
		return
	}
	selected := model.selectedSkillSet()
	if selected == nil {
		return
	}
	model.openSkillCreateInput(*selected)
}

func (model *Model) openSkillCreateInput(source config.NamedPath) {
	model.inputSource = source
	model.openInput("Create Skill source in "+source.Name, "create skill", "")
}

func (model *Model) executeSkillSourceAction(choice string) tea.Cmd {
	row := model.selectedSourceSkill()
	if row == nil {
		return nil
	}
	switch choice {
	case "edit source":
		return model.openEditor(filepath.Join(row.SourcePath, "SKILL.md"))
	case "view source":
		model.openSkillPager(row.SourcePath, row.DisplayName)
	case "rename":
		model.openInput("Rename Skill source (current: "+row.Skill+")", "rename skill", "")
	case "delete source":
		model.confirmAction = "delete skill source"
		model.confirmMessage = "Delete Skill source " + row.SourcePath + "?"
	}
	return nil
}

func (model *Model) openEditor(path string) tea.Cmd {
	command := editor.Open(path)
	return tea.Exec(command, func(err error) tea.Msg {
		return editorFinishedMsg{err: err}
	})
}

func (model *Model) beginRuleSourceEdit() tea.Cmd {
	rule := model.selectedSourceRule()
	if rule == nil {
		return nil
	}
	edit, err := model.agency.BeginRuleEdit(*rule)
	if err != nil {
		model.errorMessage = err.Error()
		return nil
	}
	model.pendingRuleEdit = edit
	return model.openEditor(rule.SourcePath)
}

func (model *Model) openInput(title, action, value string) {
	model.inputOpen = true
	model.inputTitle = title
	model.inputAction = action
	model.inputError = ""
	model.inputValue = value
}

func (model *Model) submitInput() tea.Cmd {
	value := strings.TrimSpace(model.inputValue)
	var err error
	switch model.inputAction {
	case "rename skill":
		if row := model.selectedSourceSkill(); row != nil {
			_, err = model.agency.Skills.RenameSourceSkill(*row, value)
		}
	case "create skill":
		_, err = model.agency.Skills.CreateSourceSkill(model.inputSource.Name, value)
	}
	if err != nil {
		model.inputError = err.Error()
		return nil
	}
	model.inputOpen = false
	model.inputError = ""
	if err := model.agency.Reload(); err != nil {
		model.errorMessage = err.Error()
		return nil
	}
	model.clampSelections()
	return nil
}

func (model *Model) executeRuleAction(choice string) {
	selected := model.selectedAgent()
	rule := model.selectedRule()
	if selected == nil || rule == nil {
		return
	}
	switch choice {
	case "Copy":
		if agent.SyncRule(*selected, *rule, false) == nil {
			_ = model.agency.Reload()
			model.clampSelections()
		}
	case "Overwrite":
		model.confirmAction = overwriteRuleAction
		model.confirmMessage = "Overwrite " + rule.Heading + " in Agent?"
	case "Delete":
		if rule.Registration != agent.Registered && rule.Registration != agent.Custom {
			return
		}
		model.confirmAction = deleteRuleAction
		model.confirmMessage = "Delete " + rule.Heading + " from Agent?"
	case "View":
		if rule.SourcePath == "" {
			model.openSelectedAgentRule()
		} else {
			model.openSyntaxHighlightedPager(rule.SourceContent, rule.Heading+" · Home")
		}
	case "Diff":
		model.openContentPager(renderUnifiedRuleDiff(*rule), rule.Heading+" · "+displayRuleStatus(*rule))
	}
}

func (model *Model) executeConfirmedAction(action string) {
	switch action {
	case deleteRuleAction:
		selected := model.selectedAgent()
		rule := model.selectedRule()
		if selected != nil && rule != nil {
			if agent.DeleteRule(*selected, *rule) == nil {
				_ = model.agency.Reload()
			}
		}
	case overwriteRuleAction:
		selected := model.selectedAgent()
		rule := model.selectedRule()
		if selected != nil && rule != nil {
			if agent.SyncRule(*selected, *rule, true) == nil {
				_ = model.agency.Reload()
			}
		}
	case "overwrite":
		_, _ = model.agency.Skills.Copy(model.actionRow, model.actionTarget, true)
	case "delete":
		_, _ = model.agency.Skills.Delete(model.actionRow, model.actionTarget)
	case "delete rule source":
		if rule := model.selectedSourceRule(); rule != nil {
			if err := agent.DeleteSourceRule(*rule); err != nil {
				model.errorMessage = err.Error()
				break
			}
			if err := model.agency.Reload(); err != nil {
				model.errorMessage = err.Error()
			}
		}
	case "delete skill source":
		if row := model.selectedSourceSkill(); row != nil {
			if err := model.agency.Skills.DeleteSourceSkill(*row); err != nil {
				model.errorMessage = err.Error()
				break
			}
			if err := model.agency.Reload(); err != nil {
				model.errorMessage = err.Error()
			}
		}
	}
	model.clampSelections()
}

func (model *Model) openSelectedContent() {
	switch model.activeTab {
	case agentTab:
		selected := model.selectedAgent()
		if selected == nil {
			return
		}
		if !model.detailOpen {
			model.openPager(selected.Rule.Path, selected.Name)
			return
		}
		if model.detailTab == rulesTab {
			rule := model.selectedRule()
			if rule == nil {
				return
			}
			if rule.RuntimeContent != "" {
				model.openSyntaxHighlightedPager(rule.RuntimeContent, rule.Heading+" · Agent")
			} else {
				model.openSyntaxHighlightedPager(rule.SourceContent, rule.Heading+" · Source")
			}
			return
		}
		if model.detailTab == agentSkillsTab {
			rows, err := model.agency.Skills.RowsForTarget(selected.Name)
			if err != nil || model.agentSkillRow >= len(rows) {
				return
			}
			row := rows[model.agentSkillRow]
			path := row.TargetPaths[selected.Name]
			if path == "" {
				path = row.SourcePath
			}
			model.openSkillPager(path, row.DisplayName)
		}
	case ruleSourcesTab:
		if rule := model.selectedSourceRule(); rule != nil {
			model.openSyntaxHighlightedPager(rule.SourceContent, ruleDisplayName(*rule))
		}
	case skillsTab:
		if row := model.selectedSourceSkill(); row != nil {
			model.openSkillPager(row.SourcePath, row.DisplayName)
		}
	}
}

func (model *Model) openSkillPager(directory, title string) {
	if directory == "" {
		return
	}
	model.openPager(filepath.Join(directory, "SKILL.md"), title)
}

func (model *Model) openPager(path, title string) {
	content, err := os.ReadFile(path)
	if err != nil {
		return
	}
	model.openContentPager(string(content), title)
}

func (model *Model) openContentPager(content, title string) {
	model.pager = viewport.New(
		viewport.WithWidth(max(1, model.width-2)),
		viewport.WithHeight(max(1, model.height-pagerViewportChromeHeight)),
	)
	model.pager.SoftWrap = false
	model.pager.SetContent(content)
	model.pagerTitle = title
	model.pagerOpen = true
}

func (model *Model) openSyntaxHighlightedPager(content, title string) {
	var rendered bytes.Buffer
	if err := quick.Highlight(
		&rendered,
		content,
		markdownLexer,
		syntaxHighlightFormatter,
		syntaxHighlightTheme,
	); err == nil {
		content = strings.TrimSuffix(rendered.String(), "\n")
	}
	model.openContentPager(content, title)
}

func (model *Model) openSelectedRule() {
	rule := model.selectedRule()
	if rule == nil {
		return
	}
	model.actionOpen = true
	model.actionTitle = rule.Heading + " · " + displayRuleStatus(*rule)
	model.actionIndex = 0
	if rule.Status == agent.Invalid {
		model.actionChoices = []string{"View", "Cancel"}
		return
	}
	switch rule.Registration {
	case agent.Available:
		model.actionChoices = []string{"Copy", "View", "Cancel"}
	case agent.Custom:
		model.actionChoices = []string{"View", "Delete", "Cancel"}
	case agent.Registered:
		if rule.Status == agent.Stale {
			model.actionChoices = []string{"Overwrite", "Diff", "View", "Delete", "Cancel"}
		} else {
			model.actionChoices = []string{"View", "Delete", "Cancel"}
		}
	default:
		model.actionOpen = false
	}
}

func (model *Model) selectedRule() *agent.RuleSummary {
	selected := model.selectedAgent()
	if selected == nil || model.ruleRow < 0 || model.ruleRow >= len(selected.Summaries) {
		return nil
	}
	return &selected.Summaries[model.ruleRow]
}

func (model *Model) openSelectedAgentRule() {
	rule := model.selectedRule()
	if rule == nil || (rule.Registration != agent.Custom && rule.Registration != agent.Registered) {
		return
	}
	model.openSyntaxHighlightedPager(rule.RuntimeContent, rule.Heading+" · "+displayRuleStatus(*rule))
}

func (model *Model) openSelectedAgentInstructions() {
	selected := model.selectedAgent()
	if selected == nil || selected.Rule.Path == "" {
		return
	}
	model.openPager(selected.Rule.Path, filepath.Base(selected.Rule.Path))
}

func renderUnifiedRuleDiff(rule agent.RuleSummary) string {
	homeContent := rule.ExpectedContent
	if homeContent == "" {
		homeContent = rule.SourceContent
	}
	agentLines := strings.Split(rule.RuntimeContent, "\n")
	homeLines := strings.Split(homeContent, "\n")
	deleted := lipgloss.NewStyle().Foreground(lipgloss.Red)
	inserted := lipgloss.NewStyle().Foreground(lipgloss.Green)
	hunk := lipgloss.NewStyle().Foreground(lipgloss.Cyan)
	lines := []string{
		deleted.Render("--- Agent"),
		inserted.Render("+++ Home"),
		hunk.Render(fmt.Sprintf("@@ -1,%d +1,%d @@", len(agentLines), len(homeLines))),
	}
	for _, row := range BuildDiffRows(agentLines, homeLines) {
		switch row.Kind {
		case DiffDelete:
			lines = append(lines, deleted.Render("-"+row.Left))
		case DiffInsert:
			lines = append(lines, inserted.Render("+"+row.Right))
		case DiffChange:
			lines = append(lines, deleted.Render("-"+row.Left), inserted.Render("+"+row.Right))
		default:
			lines = append(lines, " "+row.Left)
		}
	}
	return strings.Join(lines, "\n")
}

func (model *Model) openSkillDiff(leftDirectory, rightDirectory, title string) {
	left, err := readLines(filepath.Join(leftDirectory, "SKILL.md"))
	if err != nil {
		return
	}
	right, err := readLines(filepath.Join(rightDirectory, "SKILL.md"))
	if err != nil {
		return
	}
	model.pager = viewport.New(
		viewport.WithWidth(max(1, model.width-2)),
		viewport.WithHeight(max(1, model.height-pagerViewportChromeHeight)),
	)
	model.pager.SoftWrap = false
	model.pager.SetContent(renderDiff(BuildDiffRows(left, right), model.width))
	model.pagerTitle = title
	model.pagerOpen = true
}

func readLines(path string) ([]string, error) {
	content, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	if len(content) == 0 {
		return nil, nil
	}
	lines := strings.Split(string(content), "\n")
	if lines[len(lines)-1] == "" {
		lines = lines[:len(lines)-1]
	}
	for index := range lines {
		lines[index] = strings.TrimSuffix(lines[index], "\r")
	}
	return lines, nil
}

func renderDiff(rows []DiffRow, width int) string {
	columnWidth := max(12, (width-5)/2)
	header := fmt.Sprintf("%-*s │ %-*s", columnWidth, "--- source", columnWidth, "+++ runtime")
	green := lipgloss.NewStyle().Foreground(lipgloss.Green)
	red := lipgloss.NewStyle().Foreground(lipgloss.Red)
	dim := lipgloss.NewStyle().Faint(true)
	lines := make([]string, 0, len(rows)+1)
	lines = append(lines, header)
	for _, row := range rows {
		left := diffCell(row.LeftNumber, row.Left, columnWidth)
		right := diffCell(row.RightNumber, row.Right, columnWidth)
		switch row.Kind {
		case DiffDelete:
			left = green.Render(left)
			right = dim.Render(right)
		case DiffInsert:
			left = dim.Render(left)
			right = red.Render(right)
		case DiffChange:
			left = green.Render(left)
			right = red.Render(right)
		}
		lines = append(lines, left+" │ "+right)
	}
	return strings.Join(lines, "\n")
}

func diffCell(number int, content string, width int) string {
	lineNumber := "    "
	if number > 0 {
		lineNumber = fmt.Sprintf("%4d", number)
	}
	cell := lineNumber + " " + content
	return fmt.Sprintf("%-*s", width, cell)
}

func (model *Model) moveDown() {
	if model.activeTab == agentTab {
		if model.detailOpen && model.detailTab == rulesTab {
			selected := model.selectedAgent()
			if selected != nil {
				model.ruleRow = nextIndex(model.ruleRow, len(selected.Summaries))
			}
		} else if model.detailOpen && model.detailTab == agentSkillsTab {
			selected := model.selectedAgent()
			if selected != nil {
				if rows, err := model.agency.Skills.RowsForTarget(selected.Name); err == nil {
					model.agentSkillRow = nextIndex(model.agentSkillRow, len(rows))
				}
			}
		} else if !model.detailOpen {
			model.agentRow = nextIndex(model.agentRow, len(model.agency.Agents.Items))
		}
		return
	}
	if model.activeTab == ruleSourcesTab {
		if model.ruleFocus == ruleSetFocus {
			model.ruleSetRow = nextIndex(model.ruleSetRow, len(model.agency.Config.RuleSources))
			model.sourceRuleRow = 0
		} else {
			model.sourceRuleRow = nextIndex(model.sourceRuleRow, len(model.selectedRuleSetRules()))
		}
		return
	}
	if model.activeTab == skillsTab {
		if model.skillFocus == skillSetFocus {
			model.skillSetRow = nextIndex(model.skillSetRow, len(model.agency.Config.SkillSources))
			model.skillRow = 0
		} else {
			model.skillRow = nextIndex(model.skillRow, len(model.selectedSkillSetRows()))
		}
	}
}

func (model *Model) moveUp() {
	if model.activeTab == agentTab {
		if model.detailOpen && model.detailTab == rulesTab {
			model.ruleRow = max(0, model.ruleRow-1)
		} else if model.detailOpen && model.detailTab == agentSkillsTab {
			model.agentSkillRow = max(0, model.agentSkillRow-1)
		} else if !model.detailOpen {
			model.agentRow = max(0, model.agentRow-1)
		}
		return
	}
	if model.activeTab == ruleSourcesTab {
		if model.ruleFocus == ruleSetFocus {
			model.ruleSetRow = max(0, model.ruleSetRow-1)
			model.sourceRuleRow = 0
		} else {
			model.sourceRuleRow = max(0, model.sourceRuleRow-1)
		}
		return
	}
	if model.activeTab == skillsTab {
		if model.skillFocus == skillSetFocus {
			model.skillSetRow = max(0, model.skillSetRow-1)
			model.skillRow = 0
		} else {
			model.skillRow = max(0, model.skillRow-1)
		}
	}
}

func (model *Model) clampSelections() {
	model.agentRow = clampIndex(model.agentRow, len(model.agency.Agents.Items))
	if selected := model.selectedAgent(); selected != nil {
		model.ruleRow = clampIndex(model.ruleRow, len(selected.Summaries))
		if rows, err := model.agency.Skills.RowsForTarget(selected.Name); err == nil {
			model.agentSkillRow = clampIndex(model.agentSkillRow, len(rows))
		}
	}
	model.ruleSetRow = clampIndex(model.ruleSetRow, len(model.agency.Config.RuleSources))
	model.sourceRuleRow = clampIndex(model.sourceRuleRow, len(model.selectedRuleSetRules()))
	model.skillSetRow = clampIndex(model.skillSetRow, len(model.agency.Config.SkillSources))
	model.skillRow = clampIndex(model.skillRow, len(model.selectedSkillSetRows()))
}

func nextIndex(current, count int) int {
	return min(current+1, max(0, count-1))
}

func clampIndex(current, count int) int {
	return min(current, max(0, count-1))
}

func (model *Model) restoreState() {
	if model.statePath == "" {
		return
	}
	content, err := os.ReadFile(model.statePath)
	if err != nil {
		return
	}
	var state uiState
	if json.Unmarshal(content, &state) != nil {
		return
	}
	switch state.PrimaryTab {
	case "rules":
		model.activeTab = ruleSourcesTab
	case "skills":
		model.activeTab = skillsTab
	}
}

func (model *Model) persistState() {
	if model.statePath == "" {
		return
	}
	state := uiState{PrimaryTab: "agents"}
	switch model.activeTab {
	case ruleSourcesTab:
		state.PrimaryTab = "rules"
	case skillsTab:
		state.PrimaryTab = "skills"
	}
	content, err := json.MarshalIndent(state, "", "  ")
	if err != nil {
		return
	}
	if err := os.MkdirAll(filepath.Dir(model.statePath), 0o755); err != nil {
		return
	}
	_ = os.WriteFile(model.statePath, content, 0o644)
}
