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
	managedBlockStart = "<!-- agency:rules:start -->"
	managedBlockEnd   = "<!-- agency:rules:end -->"
	legacyMetadata    = "Metadata: Copied from NightWatch/Settings/AI/AGENTS.md"
	ruleTemplate      = "---\ntitle: \ndescription: \n---\n"
)

var ruleFilenamePattern = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*\.md$`)

type RuleStatus string

const (
	Synced   RuleStatus = "Synced"
	Stale    RuleStatus = "Stale"
	Invalid  RuleStatus = "Invalid"
	NoStatus RuleStatus = "-"
)

type RuleRegistration string

const (
	Registered RuleRegistration = "Registered"
	Available  RuleRegistration = "Available"
	Custom     RuleRegistration = "Custom"
)

type RuleSection struct {
	Heading string
	Content string
}

type RuleSummary struct {
	SourceName       string
	Filename         string
	Heading          string
	Description      string
	Registration     RuleRegistration
	Status           RuleStatus
	SourcePath       string
	SourceContent    string
	ExpectedContent  string
	RuntimeContent   string
	Managed          bool
	ValidationErrors []string
}

type Rule struct {
	Path     string
	Exists   bool
	Sections []RuleSection
}

type Agent struct {
	Name              string
	Rule              Rule
	Summaries         []RuleSummary
	SectionCount      int
	StaleSectionCount int
}

type Collection struct {
	Items []Agent
}

func LoadRuleSources(sourceConfigs []config.NamedPath) ([]RuleSummary, error) {
	sources, err := loadSources(sourceConfigs)
	if err != nil {
		return nil, err
	}
	summaries := make([]RuleSummary, 0, len(sources))
	for _, source := range sources {
		summary := sourceSummary(source)
		if len(summary.ValidationErrors) > 0 {
			summary.Status = Invalid
		}
		summaries = append(summaries, summary)
	}
	return summaries, nil
}

func CreateSourceRule(source config.NamedPath, filename string) (string, error) {
	if !ruleFilenamePattern.MatchString(filename) || filepath.Base(filename) != filename {
		return "", fmt.Errorf("invalid Rule filename %q", filename)
	}
	path := filepath.Join(source.Path, filename)
	file, err := os.OpenFile(path, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o644)
	if err != nil {
		return "", fmt.Errorf("create Rule source %s: %w", path, err)
	}
	_, writeErr := file.WriteString(ruleTemplate)
	closeErr := file.Close()
	if writeErr != nil {
		_ = os.Remove(path)
		return "", fmt.Errorf("write Rule source %s: %w", path, writeErr)
	}
	if closeErr != nil {
		_ = os.Remove(path)
		return "", fmt.Errorf("close Rule source %s: %w", path, closeErr)
	}
	return path, nil
}

func RenameSourceRule(rule RuleSummary, filename string) (string, error) {
	if rule.SourcePath == "" {
		return "", errors.New("Rule source path is required")
	}
	if !ruleFilenamePattern.MatchString(filename) || filepath.Base(filename) != filename {
		return "", fmt.Errorf("invalid Rule filename %q", filename)
	}
	destination := filepath.Join(filepath.Dir(rule.SourcePath), filename)
	if destination == rule.SourcePath {
		return destination, nil
	}
	if _, err := os.Lstat(destination); err == nil {
		return "", fmt.Errorf("Rule source already exists: %s", destination)
	} else if !errors.Is(err, fs.ErrNotExist) {
		return "", err
	}
	if err := os.Rename(rule.SourcePath, destination); err != nil {
		return "", fmt.Errorf("rename Rule source %s to %s: %w", rule.SourcePath, destination, err)
	}
	return destination, nil
}

func DeleteSourceRule(rule RuleSummary) error {
	if rule.SourcePath == "" {
		return errors.New("Rule source path is required")
	}
	if err := os.Remove(rule.SourcePath); err != nil {
		return fmt.Errorf("delete Rule source %s: %w", rule.SourcePath, err)
	}
	return nil
}

type sourceRule struct {
	sourceName       string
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
	section    RuleSection
	sourcePath string
}

type managedBlock struct {
	prefix  string
	content string
	suffix  string
	found   bool
}

func Load(sourceConfigs, targets []config.NamedPath) (Collection, error) {
	sources, err := loadSources(sourceConfigs)
	if err != nil {
		return Collection{}, err
	}

	items := make([]Agent, 0, len(targets))
	for _, target := range targets {
		loaded, err := loadIndexTarget(sources, target)
		if err != nil {
			return Collection{}, err
		}
		items = append(items, loaded)
	}
	return Collection{Items: items}, nil
}

func loadSources(configs []config.NamedPath) ([]sourceRule, error) {
	var rules []sourceRule
	for _, source := range configs {
		info, err := os.Stat(source.Path)
		if err != nil {
			return nil, err
		}
		if !info.IsDir() {
			return nil, fmt.Errorf("Rule source must be a directory: %s", source.Path)
		}
		entries, err := os.ReadDir(source.Path)
		if err != nil {
			return nil, fmt.Errorf("read Rule source directory %s: %w", source.Path, err)
		}
		for _, entry := range entries {
			if entry.IsDir() || filepath.Ext(entry.Name()) != ".md" {
				continue
			}
			rules = append(rules, loadSource(
				filepath.Join(source.Path, entry.Name()),
				source.Name,
				entry.Name(),
			))
		}
	}
	markDuplicateTitles(rules)
	sort.Slice(rules, func(left, right int) bool {
		if rules[left].sourceName == rules[right].sourceName {
			return rules[left].filename < rules[right].filename
		}
		return rules[left].sourceName < rules[right].sourceName
	})
	return rules, nil
}

func loadSource(path, sourceName, filename string) sourceRule {
	rule := sourceRule{
		sourceName: sourceName,
		filename:   filename,
		path:       path,
		title:      strings.TrimSuffix(filename, filepath.Ext(filename)),
	}
	if !ruleFilenamePattern.MatchString(filename) {
		rule.validationErrors = append(rule.validationErrors,
			"filename must match ^[A-Za-z0-9][A-Za-z0-9._-]*\\.md$")
	}
	content, err := readText(path)
	if err != nil {
		rule.validationErrors = append(rule.validationErrors, err.Error())
		return rule
	}
	rule.content = content
	header, _, err := splitFrontmatter(normalize(content))
	if err != nil {
		rule.validationErrors = append(rule.validationErrors, err.Error())
		return rule
	}
	var metadata frontmatter
	decoder := yaml.NewDecoder(strings.NewReader(header))
	decoder.KnownFields(true)
	if err := decoder.Decode(&metadata); err != nil {
		rule.validationErrors = append(rule.validationErrors, "invalid frontmatter: "+err.Error())
		return rule
	}
	rule.title = metadata.Title
	rule.description = metadata.Description
	rule.validationErrors = append(rule.validationErrors, validateMetadata(header, metadata)...)
	return rule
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

func markDuplicateTitles(rules []sourceRule) {
	byTitle := make(map[string][]int)
	for index, rule := range rules {
		if rule.title != "" {
			byTitle[rule.title] = append(byTitle[rule.title], index)
		}
	}
	for title, indexes := range byTitle {
		if len(indexes) < 2 {
			continue
		}
		for _, index := range indexes {
			rules[index].validationErrors = append(
				rules[index].validationErrors,
				fmt.Sprintf("title %q is duplicated", title),
			)
		}
	}
}

func loadIndexTarget(sources []sourceRule, target config.NamedPath) (Agent, error) {
	path := target.Path
	content, exists, err := readOptionalText(path)
	if err != nil {
		return Agent{}, err
	}
	block, err := parseManagedBlock(content)
	if err != nil {
		return Agent{}, fmt.Errorf("load %s Rules: %w", target.Name, err)
	}
	entries, err := parseManagedEntries(block.content)
	if err != nil {
		return Agent{}, fmt.Errorf("load %s managed Rules: %w", target.Name, err)
	}
	entryByPath := make(map[string]managedEntry, len(entries))
	for _, entry := range entries {
		entryByPath[filepath.Clean(entry.sourcePath)] = entry
	}

	summaries := make([]RuleSummary, 0, len(sources)+len(entries))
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
		summaries = append(summaries, RuleSummary{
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
		summaries = append(summaries, RuleSummary{
			Heading:        section.Heading,
			Registration:   Custom,
			Status:         NoStatus,
			RuntimeContent: renderSection(section),
		})
	}
	return Agent{
		Name: target.Name,
		Rule: Rule{
			Path:     path,
			Exists:   exists,
			Sections: outsideSections,
		},
		Summaries:         summaries,
		SectionCount:      len(entries) + len(outsideSections),
		StaleSectionCount: countStale(summaries),
	}, nil
}

func sourceSummary(source sourceRule) RuleSummary {
	return RuleSummary{
		SourceName:       source.sourceName,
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

func countStale(summaries []RuleSummary) int {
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
		return managedBlock{}, errors.New("managed Rule markers must appear exactly once")
	}
	start := strings.Index(content, managedBlockStart)
	end := strings.Index(content, managedBlockEnd)
	if end < start {
		return managedBlock{}, errors.New("managed Rule markers are out of order")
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

func readLinkPath(section RuleSection) (string, error) {
	lines := strings.Split(section.Content, "\n")
	if len(lines) == 0 {
		return "", fmt.Errorf("Rule %q is missing Read link", section.Heading)
	}
	line := lines[len(lines)-1]
	const prefix = "Read ["
	const suffix = ")."
	open := strings.LastIndex(line, "](")
	if !strings.HasPrefix(line, prefix) || open < len(prefix) || !strings.HasSuffix(line, suffix) {
		return "", fmt.Errorf("Rule %q has invalid Read link", section.Heading)
	}
	escapedPath := line[open+2 : len(line)-len(suffix)]
	path, err := url.PathUnescape(escapedPath)
	if err != nil {
		return "", fmt.Errorf("Rule %q Read link: %w", section.Heading, err)
	}
	return filepath.FromSlash(path), nil
}

func renderIndexEntry(source sourceRule) string {
	title := escapeLinkLabel(source.title)
	path := (&url.URL{Path: filepath.ToSlash(source.path)}).EscapedPath()
	return "# " + source.title + "\n\n" + source.description + "\nRead [" + title + "](" + path + ")."
}

func escapeLinkLabel(value string) string {
	replacer := strings.NewReplacer(`\`, `\\`, `[`, `\[`, `]`, `\]`)
	return replacer.Replace(value)
}

func renderSection(section RuleSection) string {
	content := "# " + section.Heading
	if section.Content != "" {
		content += "\n\n" + section.Content
	}
	return content
}

func SyncRule(target Agent, rule RuleSummary, overwrite bool) error {
	if len(rule.ValidationErrors) > 0 || rule.Status == Invalid {
		return fmt.Errorf("invalid rule %s: %s", rule.Filename, strings.Join(rule.ValidationErrors, "; "))
	}
	if rule.SourcePath == "" {
		return errors.New("Rule source path is required")
	}
	if rule.Registration == Registered && !overwrite {
		return fmt.Errorf("Rule is already registered: %s", rule.Heading)
	}
	return syncIndexRule(target, rule)
}

func syncIndexRule(target Agent, rule RuleSummary) error {
	content, _, err := readOptionalText(target.Rule.Path)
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
	selected[filepath.Clean(rule.SourcePath)] = true
	return writeManagedIndex(target, block, selected)
}

func DeleteRule(target Agent, rule RuleSummary) error {
	if rule.Registration != Registered && rule.Registration != Custom {
		return fmt.Errorf("Rule is not registered: %s", rule.Heading)
	}
	if rule.Registration == Custom {
		if rule.Managed {
			return deleteManagedIndexRule(target, rule)
		}
		return deleteCustomIndexSection(target.Rule.Path, rule.Heading)
	}
	return deleteManagedIndexRule(target, rule)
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
	if err := os.MkdirAll(filepath.Dir(target.Rule.Path), 0o755); err != nil {
		return fmt.Errorf("create Rule directory %s: %w", filepath.Dir(target.Rule.Path), err)
	}
	if err := os.WriteFile(target.Rule.Path, []byte(content), 0o644); err != nil {
		return fmt.Errorf("write Rule index %s: %w", target.Rule.Path, err)
	}
	return nil
}

func deleteManagedIndexRule(target Agent, rule RuleSummary) error {
	content, _, err := readOptionalText(target.Rule.Path)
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
	delete(selected, filepath.Clean(rule.SourcePath))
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
		return fmt.Errorf("RuleSection does not exist: %s", heading)
	}
	managed := managedBlockStart + "\n"
	if block.content != "" {
		managed += block.content + "\n"
	}
	managed += managedBlockEnd
	if err := os.WriteFile(path, []byte(prefix+managed+suffix), 0o644); err != nil {
		return fmt.Errorf("delete RuleSection %s from %s: %w", heading, path, err)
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

func parseSections(content string) ([]RuleSection, error) {
	var sections []RuleSection
	heading := ""
	var lines []string
	for _, line := range strings.Split(content, "\n") {
		if value, found := strings.CutPrefix(line, "# "); found {
			value = strings.TrimSpace(value)
			if value == "" {
				return nil, errors.New("RuleSection heading cannot be empty")
			}
			if heading != "" {
				sections = append(sections, RuleSection{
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
		sections = append(sections, RuleSection{
			Heading: heading,
			Content: strings.TrimSpace(strings.Join(lines, "\n")),
		})
	}
	return sections, nil
}

func DeleteSection(path, heading string) error {
	if strings.TrimSpace(heading) == "" {
		return errors.New("RuleSection heading cannot be empty")
	}
	content, err := readText(path)
	if err != nil {
		return err
	}
	updated, found := deleteSectionContent(content, heading)
	if !found {
		return fmt.Errorf("RuleSection does not exist: %s", heading)
	}
	if err := os.WriteFile(path, []byte(updated), 0o644); err != nil {
		return fmt.Errorf("delete RuleSection %s from %s: %w", heading, path, err)
	}
	return nil
}
