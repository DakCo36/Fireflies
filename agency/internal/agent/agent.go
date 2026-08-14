package agent

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

const legacyMetadata = "Metadata: Copied from NightWatch/Settings/AI/AGENTS.md"

type InstructionStatus string

const (
	Synced   InstructionStatus = "Synced"
	Stale    InstructionStatus = "Stale"
	NoStatus InstructionStatus = "-"
)

type InstructionRegistration string

const (
	Registered InstructionRegistration = "Registered"
	Available  InstructionRegistration = "Available"
	Custom     InstructionRegistration = "Custom"
)

type InstructionSection struct {
	Heading string
	Content string
}

type InstructionSummary struct {
	Heading        string
	Registration   InstructionRegistration
	Status         InstructionStatus
	SourceContent  string
	RuntimeContent string
}

type Instruction struct {
	Path     string
	Exists   bool
	Sections []InstructionSection
}

type Agent struct {
	Name              string
	Installed         bool
	Instruction       Instruction
	Summaries         []InstructionSummary
	SectionCount      int
	StaleSectionCount int
}

type Collection struct {
	Source  string
	Configs []config.NamedPath
	Items   []Agent
}

func Load(source string, configs []config.NamedPath) (Collection, error) {
	expandedSource, err := config.ExpandPath(source)
	if err != nil {
		return Collection{}, err
	}
	sections, err := loadSourceSections(expandedSource)
	if err != nil {
		return Collection{}, err
	}

	items := make([]Agent, 0, len(configs))
	for _, agentConfig := range configs {
		path, err := config.ExpandPath(agentConfig.Path)
		if err != nil {
			return Collection{}, err
		}
		runtimeContent := ""
		instructionExists := false
		if _, err := os.Stat(path); err == nil {
			instructionExists = true
			runtimeContent, err = readText(path)
			if err != nil {
				return Collection{}, err
			}
		} else if !errors.Is(err, fs.ErrNotExist) {
			return Collection{}, err
		}
		runtimeSections, err := parseSections(normalize(runtimeContent))
		if err != nil {
			return Collection{}, err
		}

		summaries := make([]InstructionSummary, 0, len(sections)+len(runtimeSections))
		for _, sourceSection := range sections {
			runtimeSection, found := findSection(runtimeSections, sourceSection.Heading)
			if !found {
				summaries = append(summaries, InstructionSummary{
					Heading:       sourceSection.Heading,
					Registration:  Available,
					Status:        NoStatus,
					SourceContent: sourceSection.Content,
				})
				continue
			}
			status := Stale
			if sourceSection.Content == runtimeSection.Content {
				status = Synced
			}
			summaries = append(summaries, InstructionSummary{
				Heading:        sourceSection.Heading,
				Registration:   Registered,
				Status:         status,
				SourceContent:  sourceSection.Content,
				RuntimeContent: runtimeSection.Content,
			})
		}
		for _, runtimeSection := range runtimeSections {
			if _, found := findSection(sections, runtimeSection.Heading); found {
				continue
			}
			summaries = append(summaries, InstructionSummary{
				Heading:        runtimeSection.Heading,
				Registration:   Custom,
				Status:         NoStatus,
				RuntimeContent: runtimeSection.Content,
			})
		}
		staleCount := 0
		for _, summary := range summaries {
			if summary.Status == Stale {
				staleCount++
			}
		}
		items = append(items, Agent{
			Name:      agentConfig.Name,
			Installed: isInstalled(agentConfig.Name),
			Instruction: Instruction{
				Path:     path,
				Exists:   instructionExists,
				Sections: append([]InstructionSection(nil), sections...),
			},
			Summaries:         summaries,
			SectionCount:      len(runtimeSections),
			StaleSectionCount: staleCount,
		})
	}
	return Collection{
		Source:  expandedSource,
		Configs: append([]config.NamedPath(nil), configs...),
		Items:   items,
	}, nil
}

func loadSourceSections(source string) ([]InstructionSection, error) {
	info, err := os.Stat(source)
	if errors.Is(err, fs.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if !info.IsDir() {
		content, err := readText(source)
		if err != nil {
			return nil, err
		}
		sections, err := parseSections(normalize(content))
		if err != nil {
			return nil, err
		}
		if len(sections) == 0 {
			return nil, errors.New("Instruction source requires at least one H1")
		}
		return sections, nil
	}

	entries, err := os.ReadDir(source)
	if err != nil {
		return nil, fmt.Errorf("read Instruction source directory %s: %w", source, err)
	}
	var sections []InstructionSection
	for _, entry := range entries {
		if entry.IsDir() || filepath.Ext(entry.Name()) != ".md" {
			continue
		}
		section, valid, err := parseInstructionFile(filepath.Join(source, entry.Name()))
		if err != nil {
			return nil, err
		}
		if valid {
			sections = append(sections, section)
		}
	}
	return sections, nil
}

func parseInstructionFile(path string) (InstructionSection, bool, error) {
	content, err := readText(path)
	if err != nil {
		return InstructionSection{}, false, err
	}
	content = normalize(content)
	expectedHeading := strings.TrimSuffix(filepath.Base(path), filepath.Ext(path))
	expectedLine := "# " + expectedHeading
	h1Count := 0
	firstH1 := ""
	for _, line := range strings.Split(content, "\n") {
		if strings.HasPrefix(line, "# ") {
			if h1Count == 0 {
				firstH1 = line
			}
			h1Count++
		}
	}
	if firstH1 != expectedLine || h1Count != 1 {
		return InstructionSection{}, false, nil
	}
	sections, err := parseSections(content)
	if err != nil || len(sections) != 1 {
		return InstructionSection{}, false, nil
	}
	return sections[0], true, nil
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

func findSection(sections []InstructionSection, heading string) (InstructionSection, bool) {
	for _, section := range sections {
		if section.Heading == heading {
			return section, true
		}
	}
	return InstructionSection{}, false
}

func DeleteSection(path, heading string) error {
	if strings.TrimSpace(heading) == "" {
		return errors.New("InstructionSection heading cannot be empty")
	}
	content, err := readText(path)
	if err != nil {
		return err
	}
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
		if err := os.WriteFile(path, []byte(content[:section.start]+content[end:]), 0o644); err != nil {
			return fmt.Errorf("delete InstructionSection %s from %s: %w", heading, path, err)
		}
		return nil
	}
	return fmt.Errorf("InstructionSection does not exist: %s", heading)
}

func isInstalled(name string) bool {
	command := map[string]string{
		"Claude":   "claude",
		"Codex":    "codex",
		"Gemini":   "gemini",
		"OpenCode": "opencode",
		"Pi.dev":   "pi",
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
