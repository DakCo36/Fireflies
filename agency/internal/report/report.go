package report

import (
	"encoding/json"
	"fmt"
	"path/filepath"
	"sort"
	"strings"

	"gitlab.com/wonjaek36/fireflies/agency/internal/skills"
)

type Report struct {
	Source  SourceReport            `json:"source"`
	Targets map[string]TargetReport `json:"targets"`
}

type SourceReport struct {
	Path       string              `json:"path"`
	Exists     bool                `json:"exists"`
	SkillCount int                 `json:"skill_count"`
	Duplicates map[string][]string `json:"duplicates"`
}

type TargetReport struct {
	Path           string              `json:"path"`
	Exists         bool                `json:"exists"`
	InstalledCount int                 `json:"installed_count"`
	MatchingCount  int                 `json:"matching_count"`
	StaleCount     int                 `json:"stale_count"`
	MissingCount   int                 `json:"missing_count"`
	ExtraCount     int                 `json:"extra_count"`
	Stale          []string            `json:"stale"`
	Missing        []string            `json:"missing"`
	Extra          []string            `json:"extra"`
	Duplicates     map[string][]string `json:"duplicates"`
}

func Build(source skills.SkillSet, targets []skills.NamedSkillSet) (Report, error) {
	reportTargets := make(map[string]TargetReport, len(targets))
	for _, target := range targets {
		stale := make([]string, 0)
		missing := make([]string, 0)
		matchingCount := 0
		for _, skill := range sortedNames(source.Skills) {
			sourcePath, _ := skills.SourcePath(source, skill)
			if _, found := target.Skills.Skills[skill]; !found {
				missing = append(missing, skill)
				continue
			}
			equal, err := skills.DirectoriesEqual(sourcePath, skills.TargetPath(target.Skills, skill))
			if err != nil {
				return Report{}, err
			}
			if equal {
				matchingCount++
			} else {
				stale = append(stale, skill)
			}
		}

		extra := make([]string, 0)
		for _, skill := range sortedNames(target.Skills.Skills) {
			if _, found := source.Skills[skill]; !found {
				extra = append(extra, skill)
			}
		}
		reportTargets[target.Name] = TargetReport{
			Path:           target.Skills.Root,
			Exists:         target.Skills.Exists,
			InstalledCount: len(target.Skills.Skills),
			MatchingCount:  matchingCount,
			StaleCount:     len(stale),
			MissingCount:   len(missing),
			ExtraCount:     len(extra),
			Stale:          stale,
			Missing:        missing,
			Extra:          extra,
			Duplicates:     target.Skills.Duplicates,
		}
	}
	return Report{
		Source: SourceReport{
			Path:       source.Root,
			Exists:     source.Exists,
			SkillCount: len(source.Skills),
			Duplicates: source.Duplicates,
		},
		Targets: reportTargets,
	}, nil
}

func JSON(value Report) (string, error) {
	encoded, err := json.MarshalIndent(value, "", "  ")
	if err != nil {
		return "", err
	}
	return string(encoded) + "\n", nil
}

func List(value Report, source skills.SkillSet, targets []skills.NamedSkillSet, showPaths bool) string {
	var output strings.Builder
	fmt.Fprintf(&output, "Source: %s\n", value.Source.Path)
	if !value.Source.Exists {
		output.WriteString("Source directory does not exist.\n")
		return output.String()
	}
	fmt.Fprintf(&output, "Source skills: %d\n", value.Source.SkillCount)
	for _, target := range targets {
		targetReport := value.Targets[target.Name]
		fmt.Fprintf(&output, "\n%s: %s\n", target.Name, targetReport.Path)
		if !targetReport.Exists {
			output.WriteString("  directory: missing\n")
			writeItems(&output, "missing", sortedNames(source.Skills), showPaths, source.Skills)
			output.WriteString("  extra: -\n")
			continue
		}
		fmt.Fprintf(
			&output,
			"  counts: installed=%d, matching=%d, stale=%d, missing=%d, extra=%d\n",
			targetReport.InstalledCount,
			targetReport.MatchingCount,
			targetReport.StaleCount,
			targetReport.MissingCount,
			targetReport.ExtraCount,
		)
		writeItems(&output, "stale", targetReport.Stale, showPaths, source.Skills)
		writeItems(&output, "missing", targetReport.Missing, showPaths, source.Skills)
		writeItems(&output, "extra", targetReport.Extra, showPaths, target.Skills.Skills)
	}
	return output.String()
}

func Markdown(headers []string, rows []skills.TableRow) string {
	var output strings.Builder
	fmt.Fprintf(&output, "| %s |\n", strings.Join(headers, " | "))
	separators := make([]string, len(headers))
	for index := range separators {
		separators[index] = "---"
	}
	fmt.Fprintf(&output, "| %s |\n", strings.Join(separators, " | "))
	for _, row := range rows {
		cells := make([]string, len(row.Cells))
		for index, cell := range row.Cells {
			cells[index] = strings.ReplaceAll(cell, "|", "\\|")
		}
		fmt.Fprintf(&output, "| %s |\n", strings.Join(cells, " | "))
	}
	return output.String()
}

func ASCII(headers []string, rows []skills.TableRow) string {
	widths := make([]int, len(headers))
	for index, header := range headers {
		widths[index] = len(header)
	}
	for _, row := range rows {
		for index, cell := range row.Cells {
			widths[index] = max(widths[index], len(cell))
		}
	}
	segments := make([]string, len(widths))
	for index, width := range widths {
		segments[index] = strings.Repeat("-", width)
	}
	border := "+-" + strings.Join(segments, "-+-") + "-+\n"
	var output strings.Builder
	output.WriteString(border)
	writeASCIIRow(&output, headers, widths)
	output.WriteString(border)
	for _, row := range rows {
		writeASCIIRow(&output, row.Cells, widths)
	}
	output.WriteString(border)
	return output.String()
}

func writeASCIIRow(output *strings.Builder, cells []string, widths []int) {
	padded := make([]string, len(cells))
	for index, cell := range cells {
		padded[index] = fmt.Sprintf("%-*s", widths[index], cell)
	}
	fmt.Fprintf(output, "| %s |\n", strings.Join(padded, " | "))
}

func writeItems(output *strings.Builder, title string, items []string, showPaths bool, paths map[string]string) {
	if len(items) == 0 {
		fmt.Fprintf(output, "  %s: -\n", title)
		return
	}
	fmt.Fprintf(output, "  %s:\n", title)
	for _, item := range items {
		suffix := ""
		if showPaths {
			if path, found := paths[item]; found {
				suffix = " (" + filepath.ToSlash(path) + ")"
			}
		}
		fmt.Fprintf(output, "    - %s%s\n", item, suffix)
	}
}

func sortedNames(values map[string]string) []string {
	names := make([]string, 0, len(values))
	for name := range values {
		names = append(names, name)
	}
	sort.Strings(names)
	return names
}
