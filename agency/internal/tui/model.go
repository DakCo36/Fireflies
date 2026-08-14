package tui

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"charm.land/bubbles/v2/table"
	"charm.land/bubbles/v2/viewport"
	tea "charm.land/bubbletea/v2"
	"charm.land/lipgloss/v2"
	"github.com/alecthomas/chroma/v2/quick"
	"github.com/charmbracelet/x/ansi"

	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/skills"
)

const (
	appVersion                 = "0.0.1"
	appLabel                   = "Agency (" + appVersion + ")"
	headerMinimumGap           = 2
	defaultWidth               = 80
	defaultHeight              = 24
	instructionFound           = "✓"
	instructionAbsent          = "✗"
	instructionColumnTitle     = "Instruction"
	instructionNamespace       = "::"
	instructionTruncationTail  = "..."
	instructionTextPadding     = 2
	instructionMinimumWidth    = len(instructionColumnTitle) + instructionTextPadding
	instructionTruncatedWidth  = len(instructionTruncationTail) + instructionTextPadding
	instructionTableOverhead   = 6
	instructionStatusWidth     = 10
	deleteInstructionAction    = "delete instruction"
	overwriteInstructionAction = "overwrite instruction"
	markdownLexer              = "markdown"
	syntaxHighlightFormatter   = "terminal256"
	syntaxHighlightTheme       = "dracula"
)

type primaryTab int

const (
	agentTab primaryTab = iota
	skillsTab
)

type detailTab int

const (
	instructionsTab detailTab = iota
	usageTab
)

type uiState struct {
	PrimaryTab string `json:"primary_tab"`
}

type Model struct {
	agency         *app.Agency
	statePath      string
	activeTab      primaryTab
	detailOpen     bool
	detailTab      detailTab
	agentRow       int
	instructionRow int
	skillRow       int
	skillColumn    int
	confirmQuit    bool
	confirmAction  string
	confirmMessage string
	actionOpen     bool
	actionTitle    string
	actionChoices  []string
	actionIndex    int
	actionRow      skills.TableRow
	actionTarget   string
	pagerOpen      bool
	pagerTitle     string
	pager          viewport.Model
	width          int
	height         int
}

func NewModel(agency *app.Agency, statePath string) *Model {
	model := &Model{
		agency:    agency,
		statePath: statePath,
		width:     defaultWidth,
		height:    defaultHeight,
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
			model.pager.SetHeight(max(1, model.height-2))
		}
	case tea.KeyPressMsg:
		if message.String() == "ctrl+c" {
			return model, tea.Quit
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
		case "tab":
			if model.detailOpen {
				model.detailTab = (model.detailTab + 1) % 2
			} else {
				model.activeTab = (model.activeTab + 1) % 2
				model.persistState()
			}
		case "down", "j":
			model.moveDown()
		case "up", "k":
			model.moveUp()
		case "right", "l":
			model.moveRight()
		case "left", "h":
			model.moveLeft()
		case "enter":
			if model.activeTab == agentTab && !model.detailOpen && model.selectedAgentExists() {
				model.detailOpen = true
				model.detailTab = instructionsTab
				model.instructionRow = 0
			} else if model.activeTab == agentTab && model.detailOpen && model.detailTab == instructionsTab {
				model.openSelectedInstruction()
			} else if model.activeTab == skillsTab {
				model.openSkillsAction()
			}
		case "esc":
			if model.detailOpen {
				model.detailOpen = false
			} else {
				model.confirmQuit = true
			}
		case "r", "R":
			if model.agency.Reload() == nil {
				model.clampSelections()
			}
		case "v":
			model.openSelectedContent()
		}
	}
	return model, nil
}

func (model *Model) View() tea.View {
	if model.pagerOpen {
		view := tea.NewView(bordered(
			model.pagerTitle+"  j/k scroll  PgUp/PgDn  q close",
			model.pager.View(),
			model.width,
		))
		view.AltScreen = true
		return view
	}
	header := model.renderHeader()
	var content string
	if model.activeTab == agentTab {
		content = model.renderAgent()
	} else {
		content = model.renderSkills()
	}
	background := header + "\n" + content
	modal := ""
	if model.confirmQuit {
		modal = bordered(
			"Confirm",
			"Exit Agency?\n\nPress y to confirm, any other key to cancel",
			min(model.width, max(30, model.width*65/100)),
		)
	} else if model.confirmAction != "" {
		modal = bordered(
			"Confirm",
			model.confirmMessage+"\n\nPress y to confirm, any other key to cancel",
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
		instructionsStyle := inactiveStyle
		usageStyle := inactiveStyle
		if model.detailTab == instructionsTab {
			instructionsStyle = activeStyle
		} else {
			usageStyle = activeStyle
		}
		tabs = inactiveStyle.Bold(true).Render(" "+name+" ") +
			instructionsStyle.Render(" Instructions ") +
			usageStyle.Render(" Usage ")
	} else {
		agentStyle := inactiveStyle
		skillsStyle := inactiveStyle
		if model.activeTab == agentTab {
			agentStyle = activeStyle
		} else {
			skillsStyle = activeStyle
		}
		tabs = agentStyle.Render(" Agent ") + skillsStyle.Render(" Skills ")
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
	content := "Choose an action\nh/l move  Enter select  Esc cancel\n\n" + strings.Join(buttons, " ")
	return bordered(model.actionTitle, content, min(model.width, max(30, model.width*70/100)))
}

func (model *Model) renderAgent() string {
	if model.detailOpen {
		return model.renderAgentDetail()
	}
	columns := []table.Column{
		{Title: "Agent", Width: 12},
		{Title: "Instruction Path", Width: 32},
		{Title: "Sections", Width: 10},
		{Title: "Status", Width: 14},
	}
	rows := make([]table.Row, 0, len(model.agency.Agents.Items))
	for _, agent := range model.agency.Agents.Items {
		sectionCount := ""
		status := ""
		instructionIndicator := instructionAbsent
		if agent.Instruction.Exists {
			instructionIndicator = instructionFound
			sectionCount = fmt.Sprint(agent.SectionCount)
			status = "-"
			if agent.StaleSectionCount > 0 {
				status = fmt.Sprintf("%d Stale", agent.StaleSectionCount)
			}
		}
		rows = append(rows, table.Row{
			agent.Name,
			instructionIndicator + " " + displayPath(agent.Instruction.Path),
			sectionCount,
			status,
		})
	}
	return renderTable("", columns, rows, model.agentRow, model.width, model.height-2)
}

func (model *Model) renderAgentDetail() string {
	selected := model.selectedAgent()
	if selected == nil {
		return ""
	}
	if model.detailTab == usageTab {
		return bordered("", "Usage data is not available yet.", model.width)
	}
	columns := []table.Column{
		{Title: instructionColumnTitle, Width: instructionColumnWidth(selected.Summaries, model.width)},
		{Title: "Status", Width: instructionStatusWidth},
	}
	instructionWidth := columns[0].Width
	rows := make([]table.Row, 0, len(selected.Summaries))
	for _, instruction := range selected.Summaries {
		name := instructionDisplayName(instruction)
		heading := ansi.Truncate(
			name,
			max(len(instructionTruncationTail), instructionWidth-instructionTextPadding),
			instructionTruncationTail,
		)
		status := displayInstructionStatus(instruction)
		if instruction.Status == agent.Invalid {
			invalidStyle := lipgloss.NewStyle().Foreground(lipgloss.Color("#ff5f5f"))
			heading = invalidStyle.Render(heading)
			status = invalidStyle.Render(status)
		}
		rows = append(rows, table.Row{
			heading,
			status,
		})
	}
	return renderTable("", columns, rows, model.instructionRow, model.width, model.height-2)
}

func displayInstructionStatus(instruction agent.InstructionSummary) string {
	if instruction.Status == agent.Invalid {
		return string(agent.Invalid)
	}
	switch instruction.Registration {
	case agent.Available:
		return "Missing"
	case agent.Custom:
		return "Custom"
	default:
		return string(instruction.Status)
	}
}

func instructionColumnWidth(instructions []agent.InstructionSummary, terminalWidth int) int {
	width := instructionMinimumWidth
	for _, instruction := range instructions {
		width = max(width, lipgloss.Width(instructionDisplayName(instruction))+instructionTextPadding)
	}
	available := max(instructionTruncatedWidth, terminalWidth-instructionStatusWidth-instructionTableOverhead)
	return min(width, available)
}

func instructionDisplayName(instruction agent.InstructionSummary) string {
	if instruction.SourceName == "" {
		return instruction.Heading
	}
	return instruction.SourceName + instructionNamespace + instruction.Heading
}

func (model *Model) renderSkills() string {
	headers, rows, err := model.agency.Skills.Rows()
	if err != nil {
		return "failed to build skill rows"
	}
	columns := makeColumns(headers, model.width)
	title := fmt.Sprintf("Skills — %d sources", len(model.agency.Skills.Sources()))
	return renderSkillRows(title, columns, rows, model.skillRow, model.skillColumn, true, model.width, model.height-2)
}

func renderSkillRows(
	title string,
	columns []table.Column,
	sourceRows []skills.TableRow,
	selectedRow, selectedColumn int,
	cellSelection bool,
	width, height int,
) string {
	rows := make([]table.Row, len(sourceRows))
	for rowIndex, row := range sourceRows {
		cells := make([]string, len(row.Cells))
		for columnIndex, cell := range row.Cells {
			style := lipgloss.NewStyle()
			if columnIndex >= 2 {
				style = skillStatusStyle(cell)
			}
			if cellSelection && rowIndex == selectedRow && columnIndex == selectedColumn {
				style = style.Reverse(true)
			}
			cells[columnIndex] = style.Render(cell)
		}
		rows[rowIndex] = table.Row(cells)
	}
	if !cellSelection {
		return renderTable(title, columns, rows, selectedRow, width, height)
	}
	styles := table.DefaultStyles()
	styles.Header = styles.Header.Foreground(lipgloss.Cyan).Bold(true)
	styles.Selected = lipgloss.NewStyle().Bold(true)
	tableModel := table.New(
		table.WithColumns(columns),
		table.WithRows(rows),
		table.WithWidth(max(1, width-2)),
		table.WithHeight(max(2, height-2)),
		table.WithFocused(true),
		table.WithStyles(styles),
	)
	tableModel.SetCursor(selectedRow)
	return bordered(title, tableModel.View(), width)
}

func skillStatusStyle(status string) lipgloss.Style {
	switch status {
	case "ok":
		return lipgloss.NewStyle().Foreground(lipgloss.Green)
	case "missing":
		return lipgloss.NewStyle().Foreground(lipgloss.Yellow)
	case "overwrite":
		return lipgloss.NewStyle().Foreground(lipgloss.Magenta)
	case "extra":
		return lipgloss.NewStyle().Foreground(lipgloss.Blue)
	case "invalid":
		return lipgloss.NewStyle().Foreground(lipgloss.Color("#ff5f5f"))
	default:
		return lipgloss.NewStyle()
	}
}

func makeColumns(headers []string, width int) []table.Column {
	columns := make([]table.Column, len(headers))
	remaining := max(10, width-4)
	for index, header := range headers {
		columnWidth := 10
		if index == 0 {
			columnWidth = max(20, remaining-10*max(1, len(headers)-1))
		}
		columns[index] = table.Column{Title: header, Width: columnWidth}
	}
	return columns
}

func renderTable(title string, columns []table.Column, rows []table.Row, selected, width, height int) string {
	styles := table.DefaultStyles()
	styles.Header = styles.Header.Foreground(lipgloss.Cyan).Bold(true)
	styles.Selected = lipgloss.NewStyle().Reverse(true)
	model := table.New(
		table.WithColumns(columns),
		table.WithRows(rows),
		table.WithWidth(max(1, width-2)),
		table.WithHeight(max(2, height-2)),
		table.WithFocused(true),
		table.WithStyles(styles),
	)
	model.SetCursor(selected)
	return bordered(title, model.View(), width)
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

func (model *Model) openSkillsAction() {
	headers, rows, err := model.agency.Skills.Rows()
	if err != nil || model.skillRow >= len(rows) {
		return
	}
	row := rows[model.skillRow]
	if model.skillColumn < 1 {
		path := row.SourcePath
		if path == "" {
			for _, target := range model.agency.Skills.Targets() {
				if candidate := row.TargetPaths[target.Name]; candidate != "" {
					path = candidate
					break
				}
			}
		}
		model.openSkillPager(path, row.Skill)
		return
	}
	if model.skillColumn >= len(headers) {
		return
	}
	status := row.Cells[model.skillColumn]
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
	model.actionTarget = headers[model.skillColumn]
}

func (model *Model) handleActionKey(message tea.KeyPressMsg) (tea.Model, tea.Cmd) {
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
		model.executeAction(choice)
	}
	return model, nil
}

func (model *Model) executeAction(choice string) {
	if model.activeTab == agentTab && model.detailOpen && model.detailTab == instructionsTab {
		model.executeInstructionAction(choice)
		return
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
}

func (model *Model) executeInstructionAction(choice string) {
	selected := model.selectedAgent()
	instruction := model.selectedInstruction()
	if selected == nil || instruction == nil {
		return
	}
	switch choice {
	case "copy":
		if agent.SyncInstruction(*selected, *instruction, false) == nil {
			_ = model.agency.Reload()
			model.clampSelections()
		}
	case "overwrite":
		model.confirmAction = overwriteInstructionAction
		model.confirmMessage = "Overwrite " + instruction.Heading + " in Agent?"
	case "delete from agent":
		if instruction.Registration != agent.Registered && instruction.Registration != agent.Custom {
			return
		}
		model.confirmAction = deleteInstructionAction
		model.confirmMessage = "Delete " + instruction.Heading + " from Agent?"
	case "view source":
		model.openSyntaxHighlightedPager(instruction.SourceContent, instruction.Heading+" · Home")
	case "view agent":
		model.openSelectedAgentInstruction()
	case "diff":
		model.openContentPager(renderUnifiedInstructionDiff(*instruction), instruction.Heading+" · "+displayInstructionStatus(*instruction))
	}
}

func (model *Model) executeConfirmedAction(action string) {
	switch action {
	case deleteInstructionAction:
		selected := model.selectedAgent()
		instruction := model.selectedInstruction()
		if selected != nil && instruction != nil {
			if agent.DeleteInstruction(*selected, *instruction) == nil {
				_ = model.agency.Reload()
			}
		}
	case overwriteInstructionAction:
		selected := model.selectedAgent()
		instruction := model.selectedInstruction()
		if selected != nil && instruction != nil {
			if agent.SyncInstruction(*selected, *instruction, true) == nil {
				_ = model.agency.Reload()
			}
		}
	case "overwrite":
		_, _ = model.agency.Skills.Copy(model.actionRow, model.actionTarget, true)
	case "delete":
		_, _ = model.agency.Skills.Delete(model.actionRow, model.actionTarget)
	}
	model.clampSelections()
}

func (model *Model) openSelectedContent() {
	if model.activeTab == agentTab {
		if selected := model.selectedAgent(); selected != nil {
			model.openPager(selected.Instruction.Path, selected.Name)
		}
		return
	}
	headers, rows, err := model.agency.Skills.Rows()
	if err != nil || model.skillRow >= len(rows) {
		return
	}
	row := rows[model.skillRow]
	path := row.SourcePath
	if model.skillColumn >= 1 && model.skillColumn < len(headers) {
		if runtime := row.TargetPaths[headers[model.skillColumn]]; runtime != "" {
			path = runtime
		}
	}
	if path == "" {
		for _, target := range model.agency.Skills.Targets() {
			if candidate := row.TargetPaths[target.Name]; candidate != "" {
				path = candidate
				break
			}
		}
	}
	model.openSkillPager(path, row.Skill)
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
		viewport.WithHeight(max(1, model.height-2)),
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

func (model *Model) openSelectedInstruction() {
	instruction := model.selectedInstruction()
	if instruction == nil {
		return
	}
	model.actionOpen = true
	model.actionTitle = instruction.Heading + " · " + displayInstructionStatus(*instruction)
	model.actionIndex = 0
	if instruction.Status == agent.Invalid {
		model.actionChoices = []string{"view source", "cancel"}
		return
	}
	switch instruction.Registration {
	case agent.Available:
		model.actionChoices = []string{"copy", "view source", "cancel"}
	case agent.Custom:
		model.actionChoices = []string{"view agent", "delete from agent", "cancel"}
	case agent.Registered:
		if instruction.Status == agent.Stale {
			model.actionChoices = []string{"overwrite", "diff", "view source", "view agent", "delete from agent", "cancel"}
		} else {
			model.actionChoices = []string{"view source", "view agent", "delete from agent", "cancel"}
		}
	default:
		model.actionOpen = false
	}
}

func (model *Model) selectedInstruction() *agent.InstructionSummary {
	selected := model.selectedAgent()
	if selected == nil || model.instructionRow < 0 || model.instructionRow >= len(selected.Summaries) {
		return nil
	}
	return &selected.Summaries[model.instructionRow]
}

func (model *Model) openSelectedAgentInstruction() {
	instruction := model.selectedInstruction()
	if instruction == nil || (instruction.Registration != agent.Custom && instruction.Registration != agent.Registered) {
		return
	}
	model.openSyntaxHighlightedPager(instruction.RuntimeContent, instruction.Heading+" · "+displayInstructionStatus(*instruction))
}

func renderUnifiedInstructionDiff(instruction agent.InstructionSummary) string {
	homeContent := instruction.ExpectedContent
	if homeContent == "" {
		homeContent = instruction.SourceContent
	}
	agentLines := strings.Split(instruction.RuntimeContent, "\n")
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
		viewport.WithHeight(max(1, model.height-2)),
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
		if model.detailOpen && model.detailTab == instructionsTab {
			selected := model.selectedAgent()
			if selected != nil {
				model.instructionRow = nextIndex(model.instructionRow, len(selected.Summaries))
			}
		} else if !model.detailOpen {
			model.agentRow = nextIndex(model.agentRow, len(model.agency.Agents.Items))
		}
		return
	}
	_, rows, err := model.agency.Skills.Rows()
	if err == nil {
		model.skillRow = nextIndex(model.skillRow, len(rows))
	}
}

func (model *Model) moveUp() {
	if model.activeTab == agentTab {
		if model.detailOpen && model.detailTab == instructionsTab {
			model.instructionRow = max(0, model.instructionRow-1)
		} else if !model.detailOpen {
			model.agentRow = max(0, model.agentRow-1)
		}
		return
	}
	model.skillRow = max(0, model.skillRow-1)
}

func (model *Model) moveRight() {
	if model.activeTab != skillsTab {
		return
	}
	headers, _, err := model.agency.Skills.Rows()
	if err == nil {
		model.skillColumn = nextIndex(model.skillColumn, len(headers))
	}
}

func (model *Model) moveLeft() {
	if model.activeTab == skillsTab {
		model.skillColumn = max(0, model.skillColumn-1)
	}
}

func (model *Model) clampSelections() {
	model.agentRow = clampIndex(model.agentRow, len(model.agency.Agents.Items))
	if selected := model.selectedAgent(); selected != nil {
		model.instructionRow = clampIndex(model.instructionRow, len(selected.Summaries))
	}
	if headers, rows, err := model.agency.Skills.Rows(); err == nil {
		model.skillRow = clampIndex(model.skillRow, len(rows))
		model.skillColumn = clampIndex(model.skillColumn, len(headers))
	}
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
	if state.PrimaryTab == "skills" {
		model.activeTab = skillsTab
	}
}

func (model *Model) persistState() {
	if model.statePath == "" {
		return
	}
	state := uiState{PrimaryTab: "agent"}
	if model.activeTab == skillsTab {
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
