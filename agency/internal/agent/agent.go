package agent

import (
	"errors"
	"fmt"
	"io/fs"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"unicode/utf8"

	"go.yaml.in/yaml/v3"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

const (
	managedBlockStart = "<!-- agency:instructions:start -->"
	managedBlockEnd   = "<!-- agency:instructions:end -->"
	legacyMetadata    = "Metadata: Copied from NightWatch/Settings/AI/AGENTS.md"
)

var instructionFilenamePattern = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*\.md$`)

type InstructionStatus string

const (
	Synced   InstructionStatus = "Synced"
	Stale    InstructionStatus = "Stale"
	Invalid  InstructionStatus = "Invalid"
	NoStatus InstructionStatus = "-"
)

type InstructionRegistration string

const (
	Registered InstructionRegistration = "Registered"
	Available  InstructionRegistration = "Available"
	Custom     InstructionRegistration = "Custom"
)

type SyncMode string

const (
	IndexFile   SyncMode = "IndexFile"
	CursorRules SyncMode = "CursorRules"
)

type InstructionSection struct {
	Heading string
	Content string
}

type InstructionSummary struct {
	Filename         string
	Heading          string
	Description      string
	Registration     InstructionRegistration
	Status           InstructionStatus
	SourcePath       string
	SourceContent    string
	ExpectedContent  string
	RuntimePath      string
	RuntimeContent   string
	Managed          bool
	ValidationErrors []string
}

type Instruction struct {
	Path     string
	Exists   bool
	Sections []InstructionSection
}

type Agent struct {
	Name              string
	Installed         bool
	Mode              SyncMode
	Instruction       Instruction
	Summaries         []InstructionSummary
	SectionCount      int
	StaleSectionCount int
}

type Collection struct {
	Source        string
	Configs       []config.NamedPath
	CursorConfigs []config.NamedPath
	Items         []Agent
}

type sourceInstruction struct {
	filename         string
	title            string
	description      string
	path             string
	content          string
	validationErrors []string
}

type frontmatter struct {
	Title       string `yaml:"title"`
	Description string `yaml:"description"`
}

type managedEntry struct {
	section    InstructionSection
	sourcePath string
}

type managedBlock struct {
	prefix  string
	content string
	suffix  string
	found   bool
}

func Load(source string, configs, cursorConfigs []config.NamedPath) (Collection, error) {
	expandedSource, err := config.ExpandPath(source)
	if err != nil {
		return Collection{}, err
	}
	sources, err := loadSources(expandedSource)
	if err != nil {
		return Collection{}, err
	}

	items := make([]Agent, 0, len(configs)+len(cursorConfigs))
	for _, target := range configs {
		loaded, err := loadIndexTarget(sources, target)
		if err != nil {
			return Collection{}, err
		}
		items = append(items, loaded)
	}
	for _, target := range cursorConfigs {
		loaded, err := loadCursorTarget(sources, target)
		if err != nil {
			return Collection{}, err
		}
		items = append(items, loaded)
	}

	return Collection{
		Source:        expandedSource,
		Configs:       append([]config.NamedPath(nil), configs...),
		CursorConfigs: append([]config.NamedPath(nil), cursorConfigs...),
		Items:         items,
	}, nil
}

func loadSources(source string) ([]sourceInstruction, error) {
	info, err := os.Stat(source)
	if errors.Is(err, fs.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if !info.IsDir() {
		return nil, fmt.Errorf("Instruction source must be a directory: %s", source)
	}

	entries, err := os.ReadDir(source)
	if err != nil {
		return nil, fmt.Errorf("read Instruction source directory %s: %w", source, err)
	}
	var instructions []sourceInstruction
	for _, entry := range entries {
		if entry.IsDir() || filepath.Ext(entry.Name()) != ".md" {
			continue
		}
		instructions = append(instructions, loadSource(filepath.Join(source, entry.Name()), entry.Name()))
	}
	markDuplicateTitles(instructions)
	return instructions, nil
}

func loadSource(path, filename string) sourceInstruction {
	instruction := sourceInstruction{
		filename: filename,
		path:     path,
		title:    strings.TrimSuffix(filename, filepath.Ext(filename)),
	}
	if !instructionFilenamePattern.MatchString(filename) {
		instruction.validationErrors = append(instruction.validationErrors,
			"filename must match ^[A-Za-z0-9][A-Za-z0-9._-]*\\.md$")
	}
	content, err := readText(path)
	if err != nil {
		instruction.validationErrors = append(instruction.validationErrors, err.Error())
		return instruction
	}
	instruction.content = content
	header, _, err := splitFrontmatter(normalize(content))
	if err != nil {
		instruction.validationErrors = append(instruction.validationErrors, err.Error())
		return instruction
	}
	var metadata frontmatter
	decoder := yaml.NewDecoder(strings.NewReader(header))
	decoder.KnownFields(true)
	if err := decoder.Decode(&metadata); err != nil {
		instruction.validationErrors = append(instruction.validationErrors, "invalid frontmatter: "+err.Error())
		return instruction
	}
	instruction.title = metadata.Title
	instruction.description = metadata.Description
	instruction.validationErrors = append(instruction.validationErrors, validateMetadata(header, metadata)...)
	return instruction
}

func splitFrontmatter(content string) (string, string, error) {
	const delimiter = "---"
	lines := strings.Split(content, "\n")
	if len(lines) < 3 || lines[0] != delimiter {
		return "", "", errors.New("frontmatter must start with '---'")
	}
	for index := 1; index < len(lines); index++ {
		if lines[index] != delimiter {
			continue
		}
		return strings.Join(lines[1:index], "\n"), strings.Join(lines[index+1:], "\n"), nil
	}
	return "", "", errors.New("frontmatter closing '---' is missing")
}

func validateMetadata(raw string, metadata frontmatter) []string {
	var validationErrors []string
	if metadata.Title == "" {
		validationErrors = append(validationErrors, "title is required")
	} else {
		if strings.ContainsAny(metadata.Title, "\r\n") {
			validationErrors = append(validationErrors, "title must be a single line")
		}
		if strings.TrimSpace(metadata.Title) != metadata.Title {
			validationErrors = append(validationErrors, "title must not have leading or trailing whitespace")
		}
		if strings.Contains(metadata.Title, "#") || frontmatterFieldContainsHash(raw, "title") {
			validationErrors = append(validationErrors, "title must not contain '#'")
		}
	}
	if strings.TrimSpace(metadata.Description) == "" {
		validationErrors = append(validationErrors, "description is required")
	}
	if strings.Contains(metadata.Description, "#") || frontmatterFieldContainsHash(raw, "description") {
		validationErrors = append(validationErrors, "description must not contain '#'")
	}
	return validationErrors
}

func frontmatterFieldContainsHash(raw, field string) bool {
	lines := strings.Split(raw, "\n")
	prefix := field + ":"
	for index, line := range lines {
		if !strings.HasPrefix(line, prefix) {
			continue
		}
		value := strings.TrimSpace(strings.TrimPrefix(line, prefix))
		if strings.Contains(value, "#") {
			return true
		}
		if value != "|" && value != ">" && value != "|-" && value != ">-" {
			return false
		}
		for _, continuation := range lines[index+1:] {
			if continuation != "" && continuation[0] != ' ' && continuation[0] != '\t' {
				break
			}
			if strings.Contains(continuation, "#") {
				return true
			}
		}
		return false
	}
	return false
}

func markDuplicateTitles(instructions []sourceInstruction) {
	byTitle := make(map[string][]int)
	for index, instruction := range instructions {
		if instruction.title != "" {
			byTitle[instruction.title] = append(byTitle[instruction.title], index)
		}
	}
	for title, indexes := range byTitle {
		if len(indexes) < 2 {
			continue
		}
		for _, index := range indexes {
			instructions[index].validationErrors = append(
				instructions[index].validationErrors,
				fmt.Sprintf("title %q is duplicated", title),
			)
		}
	}
}

func loadIndexTarget(sources []sourceInstruction, target config.NamedPath) (Agent, error) {
	path, err := config.ExpandPath(target.Path)
	if err != nil {
		return Agent{}, err
	}
	content, exists, err := readOptionalText(path)
	if err != nil {
		return Agent{}, err
	}
	block, err := parseManagedBlock(content)
	if err != nil {
		return Agent{}, fmt.Errorf("load %s Instructions: %w", target.Name, err)
	}
	entries, err := parseManagedEntries(block.content)
	if err != nil {
		return Agent{}, fmt.Errorf("load %s managed Instructions: %w", target.Name, err)
	}
	entryByPath := make(map[string]managedEntry, len(entries))
	for _, entry := range entries {
		entryByPath[filepath.Clean(entry.sourcePath)] = entry
	}

	summaries := make([]InstructionSummary, 0, len(sources)+len(entries))
	knownPaths := make(map[string]bool, len(sources))
	for _, source := range sources {
		knownPaths[filepath.Clean(source.path)] = true
		summary := sourceSummary(source)
		summary.ExpectedContent = renderIndexEntry(source)
		entry, found := entryByPath[filepath.Clean(source.path)]
		if len(source.validationErrors) > 0 {
			if found {
				summary.Registration = Registered
				summary.RuntimeContent = renderSection(entry.section)
				summary.Managed = true
			}
			summary.Status = Invalid
			summaries = append(summaries, summary)
			continue
		}
		if !found {
			summaries = append(summaries, summary)
			continue
		}
		summary.Registration = Registered
		summary.RuntimeContent = renderSection(entry.section)
		summary.Managed = true
		summary.Status = Stale
		if normalize(summary.ExpectedContent) == normalize(summary.RuntimeContent) {
			summary.Status = Synced
		}
		summaries = append(summaries, summary)
	}
	for _, entry := range entries {
		if knownPaths[filepath.Clean(entry.sourcePath)] {
			continue
		}
		summaries = append(summaries, InstructionSummary{
			Heading:        entry.section.Heading,
			Registration:   Custom,
			Status:         NoStatus,
			SourcePath:     entry.sourcePath,
			RuntimeContent: renderSection(entry.section),
			Managed:        true,
		})
	}
	outside := block.prefix + block.suffix
	outsideSections, err := parseSections(normalize(outside))
	if err != nil {
		return Agent{}, err
	}
	for _, section := range outsideSections {
		summaries = append(summaries, InstructionSummary{
			Heading:        section.Heading,
			Registration:   Custom,
			Status:         NoStatus,
			RuntimeContent: renderSection(section),
		})
	}
	return Agent{
		Name:      target.Name,
		Installed: isInstalled(target.Name),
		Mode:      IndexFile,
		Instruction: Instruction{
			Path:     path,
			Exists:   exists,
			Sections: outsideSections,
		},
		Summaries:         summaries,
		SectionCount:      len(entries) + len(outsideSections),
		StaleSectionCount: countStale(summaries),
	}, nil
}

func loadCursorTarget(sources []sourceInstruction, target config.NamedPath) (Agent, error) {
	path, err := config.ExpandPath(target.Path)
	if err != nil {
		return Agent{}, err
	}
	info, err := os.Stat(path)
	exists := err == nil && info.IsDir()
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return Agent{}, err
	}
	runtimeFiles := make(map[string]string)
	if exists {
		entries, err := os.ReadDir(path)
		if err != nil {
			return Agent{}, err
		}
		for _, entry := range entries {
			if entry.IsDir() || filepath.Ext(entry.Name()) != ".mdc" {
				continue
			}
			runtimeFiles[entry.Name()] = filepath.Join(path, entry.Name())
		}
	}

	summaries := make([]InstructionSummary, 0, len(sources)+len(runtimeFiles))
	knownRuntimeFiles := make(map[string]bool, len(sources))
	for _, source := range sources {
		summary := sourceSummary(source)
		runtimeFilename := strings.TrimSuffix(source.filename, filepath.Ext(source.filename)) + ".mdc"
		knownRuntimeFiles[runtimeFilename] = true
		summary.RuntimePath = filepath.Join(path, runtimeFilename)
		if len(source.validationErrors) > 0 {
			summary.Status = Invalid
			summaries = append(summaries, summary)
			continue
		}
		runtimePath, found := runtimeFiles[runtimeFilename]
		if !found {
			summaries = append(summaries, summary)
			continue
		}
		runtimeContent, err := readText(runtimePath)
		if err != nil {
			return Agent{}, err
		}
		summary.Registration = Registered
		summary.RuntimeContent = runtimeContent
		summary.Status = Stale
		if summary.SourceContent == runtimeContent {
			summary.Status = Synced
		}
		summaries = append(summaries, summary)
	}
	var extraFilenames []string
	for filename := range runtimeFiles {
		if !knownRuntimeFiles[filename] {
			extraFilenames = append(extraFilenames, filename)
		}
	}
	sort.Strings(extraFilenames)
	for _, filename := range extraFilenames {
		content, err := readText(runtimeFiles[filename])
		if err != nil {
			return Agent{}, err
		}
		summaries = append(summaries, InstructionSummary{
			Filename:       filename,
			Heading:        strings.TrimSuffix(filename, filepath.Ext(filename)),
			Registration:   Custom,
			Status:         NoStatus,
			RuntimePath:    runtimeFiles[filename],
			RuntimeContent: content,
		})
	}
	return Agent{
		Name:      target.Name,
		Installed: isInstalled(target.Name),
		Mode:      CursorRules,
		Instruction: Instruction{
			Path:   path,
			Exists: exists,
		},
		Summaries:         summaries,
		SectionCount:      len(runtimeFiles),
		StaleSectionCount: countStale(summaries),
	}, nil
}

func sourceSummary(source sourceInstruction) InstructionSummary {
	return InstructionSummary{
		Filename:         source.filename,
		Heading:          source.title,
		Description:      source.description,
		Registration:     Available,
		Status:           NoStatus,
		SourcePath:       source.path,
		SourceContent:    source.content,
		ValidationErrors: append([]string(nil), source.validationErrors...),
	}
}

func countStale(summaries []InstructionSummary) int {
	count := 0
	for _, summary := range summaries {
		if summary.Status == Stale {
			count++
		}
	}
	return count
}

func parseManagedBlock(content string) (managedBlock, error) {
	startCount := strings.Count(content, managedBlockStart)
	endCount := strings.Count(content, managedBlockEnd)
	if startCount == 0 && endCount == 0 {
		return managedBlock{prefix: content}, nil
	}
	if startCount != 1 || endCount != 1 {
		return managedBlock{}, errors.New("managed Instruction markers must appear exactly once")
	}
	start := strings.Index(content, managedBlockStart)
	end := strings.Index(content, managedBlockEnd)
	if end < start {
		return managedBlock{}, errors.New("managed Instruction markers are out of order")
	}
	managedStart := start + len(managedBlockStart)
	return managedBlock{
		prefix:  content[:start],
		content: strings.Trim(content[managedStart:end], "\r\n"),
		suffix:  content[end+len(managedBlockEnd):],
		found:   true,
	}, nil
}

func parseManagedEntries(content string) ([]managedEntry, error) {
	sections, err := parseSections(normalize(content))
	if err != nil {
		return nil, err
	}
	entries := make([]managedEntry, 0, len(sections))
	for _, section := range sections {
		path, err := readLinkPath(section)
		if err != nil {
			return nil, err
		}
		entries = append(entries, managedEntry{section: section, sourcePath: path})
	}
	return entries, nil
}

func readLinkPath(section InstructionSection) (string, error) {
	lines := strings.Split(section.Content, "\n")
	if len(lines) == 0 {
		return "", fmt.Errorf("Instruction %q is missing Read link", section.Heading)
	}
	line := lines[len(lines)-1]
	const prefix = "Read ["
	const suffix = ")."
	open := strings.LastIndex(line, "](")
	if !strings.HasPrefix(line, prefix) || open < len(prefix) || !strings.HasSuffix(line, suffix) {
		return "", fmt.Errorf("Instruction %q has invalid Read link", section.Heading)
	}
	escapedPath := line[open+2 : len(line)-len(suffix)]
	path, err := url.PathUnescape(escapedPath)
	if err != nil {
		return "", fmt.Errorf("Instruction %q Read link: %w", section.Heading, err)
	}
	return filepath.FromSlash(path), nil
}

func renderIndexEntry(source sourceInstruction) string {
	title := escapeLinkLabel(source.title)
	path := (&url.URL{Path: filepath.ToSlash(source.path)}).EscapedPath()
	return "# " + source.title + "\n\n" + source.description + "\n\nRead [" + title + "](" + path + ")."
}

func escapeLinkLabel(value string) string {
	replacer := strings.NewReplacer(`\`, `\\`, `[`, `\[`, `]`, `\]`)
	return replacer.Replace(value)
}

func renderSection(section InstructionSection) string {
	content := "# " + section.Heading
	if section.Content != "" {
		content += "\n\n" + section.Content
	}
	return content
}

func SyncInstruction(target Agent, instruction InstructionSummary, overwrite bool) error {
	if len(instruction.ValidationErrors) > 0 || instruction.Status == Invalid {
		return fmt.Errorf("invalid instruction %s: %s", instruction.Filename, strings.Join(instruction.ValidationErrors, "; "))
	}
	if instruction.SourcePath == "" {
		return errors.New("Instruction source path is required")
	}
	if instruction.Registration == Registered && !overwrite {
		return fmt.Errorf("Instruction is already registered: %s", instruction.Heading)
	}
	switch target.Mode {
	case IndexFile:
		return syncIndexInstruction(target, instruction)
	case CursorRules:
		return syncCursorInstruction(target, instruction)
	default:
		return fmt.Errorf("unsupported Instruction sync mode: %s", target.Mode)
	}
}

func syncIndexInstruction(target Agent, instruction InstructionSummary) error {
	content, _, err := readOptionalText(target.Instruction.Path)
	if err != nil {
		return err
	}
	block, err := parseManagedBlock(content)
	if err != nil {
		return err
	}
	entries, err := parseManagedEntries(block.content)
	if err != nil {
		return err
	}
	selected := make(map[string]bool, len(entries)+1)
	for _, entry := range entries {
		selected[filepath.Clean(entry.sourcePath)] = true
	}
	selected[filepath.Clean(instruction.SourcePath)] = true
	return writeManagedIndex(target, block, selected)
}

func syncCursorInstruction(target Agent, instruction InstructionSummary) error {
	if err := os.MkdirAll(target.Instruction.Path, 0o755); err != nil {
		return fmt.Errorf("create Cursor rules directory %s: %w", target.Instruction.Path, err)
	}
	runtimePath := cursorRuntimePath(target, instruction)
	if err := os.WriteFile(runtimePath, []byte(instruction.SourceContent), 0o644); err != nil {
		return fmt.Errorf("write Cursor rule %s: %w", runtimePath, err)
	}
	return nil
}

func DeleteInstruction(target Agent, instruction InstructionSummary) error {
	if instruction.Registration != Registered && instruction.Registration != Custom {
		return fmt.Errorf("Instruction is not registered: %s", instruction.Heading)
	}
	if instruction.Registration == Custom {
		if target.Mode == CursorRules {
			return removeFile(instruction.RuntimePath)
		}
		if instruction.Managed {
			return deleteManagedIndexInstruction(target, instruction)
		}
		return deleteCustomIndexSection(target.Instruction.Path, instruction.Heading)
	}
	switch target.Mode {
	case CursorRules:
		return removeFile(cursorRuntimePath(target, instruction))
	case IndexFile:
		return deleteManagedIndexInstruction(target, instruction)
	default:
		return fmt.Errorf("unsupported Instruction sync mode: %s", target.Mode)
	}
}

func writeManagedIndex(target Agent, block managedBlock, selected map[string]bool) error {
	var entries []string
	for _, summary := range target.Summaries {
		if summary.SourcePath == "" || !selected[filepath.Clean(summary.SourcePath)] {
			continue
		}
		if len(summary.ValidationErrors) > 0 || summary.Registration == Custom {
			if summary.RuntimeContent != "" {
				entries = append(entries, summary.RuntimeContent)
			}
			continue
		}
		entries = append(entries, summary.ExpectedContent)
	}
	body := strings.Join(entries, "\n\n")
	managed := managedBlockStart + "\n"
	if body != "" {
		managed += body + "\n"
	}
	managed += managedBlockEnd
	var content string
	if block.found {
		content = block.prefix + managed + block.suffix
	} else {
		content = strings.TrimRight(block.prefix, "\r\n")
		if content != "" {
			content += "\n\n"
		}
		content += managed + "\n"
	}
	if err := os.MkdirAll(filepath.Dir(target.Instruction.Path), 0o755); err != nil {
		return fmt.Errorf("create Instruction directory %s: %w", filepath.Dir(target.Instruction.Path), err)
	}
	if err := os.WriteFile(target.Instruction.Path, []byte(content), 0o644); err != nil {
		return fmt.Errorf("write Instruction index %s: %w", target.Instruction.Path, err)
	}
	return nil
}

func deleteManagedIndexInstruction(target Agent, instruction InstructionSummary) error {
	content, _, err := readOptionalText(target.Instruction.Path)
	if err != nil {
		return err
	}
	block, err := parseManagedBlock(content)
	if err != nil {
		return err
	}
	entries, err := parseManagedEntries(block.content)
	if err != nil {
		return err
	}
	selected := make(map[string]bool, len(entries))
	for _, entry := range entries {
		selected[filepath.Clean(entry.sourcePath)] = true
	}
	delete(selected, filepath.Clean(instruction.SourcePath))
	return writeManagedIndex(target, block, selected)
}

func deleteCustomIndexSection(path, heading string) error {
	content, err := readText(path)
	if err != nil {
		return err
	}
	block, err := parseManagedBlock(content)
	if err != nil {
		return err
	}
	if !block.found {
		return DeleteSection(path, heading)
	}
	prefix, found := deleteSectionContent(block.prefix, heading)
	suffix := block.suffix
	if !found {
		suffix, found = deleteSectionContent(block.suffix, heading)
	}
	if !found {
		return fmt.Errorf("InstructionSection does not exist: %s", heading)
	}
	managed := managedBlockStart + "\n"
	if block.content != "" {
		managed += block.content + "\n"
	}
	managed += managedBlockEnd
	if err := os.WriteFile(path, []byte(prefix+managed+suffix), 0o644); err != nil {
		return fmt.Errorf("delete InstructionSection %s from %s: %w", heading, path, err)
	}
	return nil
}

func deleteSectionContent(content, heading string) (string, bool) {
	type sectionOffset struct {
		heading string
		start   int
	}
	var offsets []sectionOffset
	offset := 0
	for _, line := range strings.SplitAfter(content, "\n") {
		text := strings.TrimSuffix(strings.TrimSuffix(line, "\n"), "\r")
		if value, found := strings.CutPrefix(text, "# "); found {
			offsets = append(offsets, sectionOffset{
				heading: strings.TrimSpace(value),
				start:   offset,
			})
		}
		offset += len(line)
	}
	for index, section := range offsets {
		if section.heading != heading {
			continue
		}
		end := len(content)
		if index+1 < len(offsets) {
			end = offsets[index+1].start
		}
		return content[:section.start] + content[end:], true
	}
	return content, false
}

func cursorRuntimePath(target Agent, instruction InstructionSummary) string {
	if instruction.RuntimePath != "" {
		return instruction.RuntimePath
	}
	filename := strings.TrimSuffix(instruction.Filename, filepath.Ext(instruction.Filename)) + ".mdc"
	return filepath.Join(target.Instruction.Path, filename)
}

func removeFile(path string) error {
	if err := os.Remove(path); err != nil {
		return fmt.Errorf("delete Instruction %s: %w", path, err)
	}
	return nil
}

func normalize(content string) string {
	content = strings.ReplaceAll(content, "\r\n", "\n")
	lines := strings.Split(strings.TrimSpace(content), "\n")
	if len(lines) == 1 && lines[0] == "" {
		return ""
	}
	if strings.TrimSpace(lines[len(lines)-1]) == legacyMetadata {
		lines = lines[:len(lines)-1]
	}
	return strings.TrimSpace(strings.Join(lines, "\n"))
}

func readText(path string) (string, error) {
	content, err := os.ReadFile(path)
	if err != nil {
		return "", fmt.Errorf("read text file %s: %w", path, err)
	}
	if !utf8.Valid(content) {
		return "", fmt.Errorf("read text file %s: invalid UTF-8", path)
	}
	return string(content), nil
}

func readOptionalText(path string) (string, bool, error) {
	content, err := readText(path)
	if errors.Is(err, fs.ErrNotExist) {
		return "", false, nil
	}
	if err != nil {
		return "", false, err
	}
	return content, true, nil
}

func parseSections(content string) ([]InstructionSection, error) {
	var sections []InstructionSection
	heading := ""
	var lines []string
	for _, line := range strings.Split(content, "\n") {
		if value, found := strings.CutPrefix(line, "# "); found {
			value = strings.TrimSpace(value)
			if value == "" {
				return nil, errors.New("InstructionSection heading cannot be empty")
			}
			if heading != "" {
				sections = append(sections, InstructionSection{
					Heading: heading,
					Content: strings.TrimSpace(strings.Join(lines, "\n")),
				})
				lines = nil
			}
			heading = value
			continue
		}
		if heading != "" {
			lines = append(lines, line)
		}
	}
	if heading != "" {
		sections = append(sections, InstructionSection{
			Heading: heading,
			Content: strings.TrimSpace(strings.Join(lines, "\n")),
		})
	}
	return sections, nil
}

func DeleteSection(path, heading string) error {
	if strings.TrimSpace(heading) == "" {
		return errors.New("InstructionSection heading cannot be empty")
	}
	content, err := readText(path)
	if err != nil {
		return err
	}
	updated, found := deleteSectionContent(content, heading)
	if !found {
		return fmt.Errorf("InstructionSection does not exist: %s", heading)
	}
	if err := os.WriteFile(path, []byte(updated), 0o644); err != nil {
		return fmt.Errorf("delete InstructionSection %s from %s: %w", heading, path, err)
	}
	return nil
}

func isInstalled(name string) bool {
	command := map[string]string{
		"Claude":   "claude",
		"Codex":    "codex",
		"Gemini":   "gemini",
		"OpenCode": "opencode",
		"Pi.dev":   "pi",
		"Cursor":   "cursor",
	}[name]
	if command == "" {
		return false
	}
	for _, directory := range filepath.SplitList(os.Getenv("PATH")) {
		if info, err := os.Stat(filepath.Join(directory, command)); err == nil && !info.IsDir() {
			return true
		}
	}
	return false
}
