package skills

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

type Manager struct {
	sourcePaths []config.NamedPath
	targetPaths []config.NamedPath
	sources     []NamedSkillSet
	targets     []NamedSkillSet
}

func LoadManager(sourcePaths, targetPaths []config.NamedPath) (*Manager, error) {
	manager := &Manager{
		sourcePaths: append([]config.NamedPath(nil), sourcePaths...),
		targetPaths: append([]config.NamedPath(nil), targetPaths...),
	}
	if err := manager.Reload(); err != nil {
		return nil, err
	}
	return manager, nil
}

func (manager *Manager) Sources() []NamedSkillSet {
	return manager.sources
}

func (manager *Manager) Targets() []NamedSkillSet {
	return manager.targets
}

func (manager *Manager) Reload() error {
	sources, err := collectNamed(manager.sourcePaths)
	if err != nil {
		return err
	}
	targets, err := collectNamed(manager.targetPaths)
	if err != nil {
		return err
	}
	manager.sources = sources
	manager.targets = targets
	return nil
}

func (manager *Manager) SourceRows() []TableRow {
	var rows []TableRow
	for _, source := range manager.sources {
		for _, skill := range source.Skills.Skills {
			displayName := source.Name + ":" + skill.Name
			status := "Valid"
			if skill.ValidationError != "" {
				status = "Invalid"
			}
			rows = append(rows, TableRow{
				Skill:           skill.Name,
				DisplayName:     displayName,
				SourceName:      source.Name,
				SourcePath:      skill.Path,
				RelativePath:    filepath.ToSlash(skill.Folder),
				Cells:           []string{displayName, status},
				Origin:          "source",
				ValidationError: skill.ValidationError,
			})
		}
	}
	sort.Slice(rows, func(left, right int) bool { return rows[left].DisplayName < rows[right].DisplayName })
	return rows
}

func (manager *Manager) Rows() ([]string, []TableRow, error) {
	headers := []string{"Skill"}
	for _, target := range manager.targets {
		headers = append(headers, target.Name)
	}

	var rows []TableRow
	sourceNames := make(map[string]struct{})
	for _, source := range manager.sources {
		for _, skill := range source.Skills.Skills {
			sourceNames[skill.Name] = struct{}{}
			displayName := source.Name + ":" + skill.Name
			row := TableRow{
				Skill:           skill.Name,
				DisplayName:     displayName,
				SourceName:      source.Name,
				SourcePath:      skill.Path,
				TargetPaths:     make(map[string]string, len(manager.targets)),
				Cells:           []string{displayName},
				Origin:          "source",
				ValidationError: skill.ValidationError,
			}
			for _, target := range manager.targets {
				path := targetPath(target.Skills, skill.Name)
				row.TargetPaths[target.Name] = path
				status := "missing"
				if skill.ValidationError != "" {
					status = "invalid"
				} else if _, found := findSkill(target.Skills, skill.Name); found {
					equal, err := DirectoriesEqual(skill.Path, path)
					if err != nil {
						return nil, nil, err
					}
					if equal {
						status = "synced"
					} else {
						status = "overwrite"
					}
				}
				row.Cells = append(row.Cells, status)
			}
			rows = append(rows, row)
		}
	}
	sort.Slice(rows, func(left, right int) bool { return rows[left].DisplayName < rows[right].DisplayName })

	extraNames := make(map[string]struct{})
	for _, target := range manager.targets {
		for _, skill := range target.Skills.Skills {
			if _, found := sourceNames[skill.Name]; !found {
				extraNames[skill.Name] = struct{}{}
			}
		}
	}
	orderedExtras := make([]string, 0, len(extraNames))
	for name := range extraNames {
		orderedExtras = append(orderedExtras, name)
	}
	sort.Strings(orderedExtras)
	for _, name := range orderedExtras {
		row := TableRow{
			Skill:       name,
			DisplayName: name,
			TargetPaths: make(map[string]string, len(manager.targets)),
			Cells:       []string{name},
			Origin:      "runtime",
		}
		for _, target := range manager.targets {
			if skill, found := findSkill(target.Skills, name); found {
				row.TargetPaths[target.Name] = skill.Path
				row.Cells = append(row.Cells, "extra")
			} else {
				row.Cells = append(row.Cells, "-")
			}
		}
		rows = append(rows, row)
	}
	return headers, rows, nil
}

func (manager *Manager) RowsForTarget(targetName string) ([]TableRow, error) {
	headers, rows, err := manager.Rows()
	if err != nil {
		return nil, err
	}
	targetColumn := -1
	for index, header := range headers {
		if header == targetName {
			targetColumn = index
			break
		}
	}
	if targetColumn < 0 {
		return nil, fmt.Errorf("unknown skill target: %s", targetName)
	}
	filtered := make([]TableRow, 0, len(rows))
	for _, row := range rows {
		status := row.Cells[targetColumn]
		if status == "-" {
			continue
		}
		row.Cells = []string{row.DisplayName, status}
		filtered = append(filtered, row)
	}
	return filtered, nil
}

func (manager *Manager) CreateSourceSkill(sourceName, name string) (string, error) {
	if !skillNamePattern.MatchString(name) {
		return "", fmt.Errorf("invalid skill name %q", name)
	}
	source, found := findNamedSkillSet(manager.sources, sourceName)
	if !found {
		return "", fmt.Errorf("unknown skill source: %s", sourceName)
	}
	path := filepath.Join(source.Root, name)
	if err := os.Mkdir(path, 0o755); err != nil {
		return "", fmt.Errorf("create skill source %s: %w", path, err)
	}
	template := "---\nname: " + name + "\ndescription: \n---\n"
	if err := os.WriteFile(filepath.Join(path, skillFilename), []byte(template), 0o644); err != nil {
		_ = os.Remove(path)
		return "", fmt.Errorf("write skill source %s: %w", path, err)
	}
	if err := manager.Reload(); err != nil {
		return "", err
	}
	return path, nil
}

func (manager *Manager) RenameSourceSkill(row TableRow, name string) (string, error) {
	if row.SourcePath == "" {
		return "", fmt.Errorf("skill has no configured source: %s", row.Skill)
	}
	if !skillNamePattern.MatchString(name) {
		return "", fmt.Errorf("invalid skill name %q", name)
	}
	destination := filepath.Join(filepath.Dir(row.SourcePath), name)
	if destination == row.SourcePath {
		return destination, nil
	}
	if _, err := os.Lstat(destination); err == nil {
		return "", fmt.Errorf("skill source already exists: %s", destination)
	} else if !errors.Is(err, fs.ErrNotExist) {
		return "", err
	}
	manifest := filepath.Join(row.SourcePath, skillFilename)
	content, err := os.ReadFile(manifest)
	if err != nil {
		return "", fmt.Errorf("read skill source %s: %w", manifest, err)
	}
	updated, err := replaceSkillName(content, name)
	if err != nil {
		return "", err
	}
	if err := os.Rename(row.SourcePath, destination); err != nil {
		return "", fmt.Errorf("rename skill source %s to %s: %w", row.SourcePath, destination, err)
	}
	if err := os.WriteFile(filepath.Join(destination, skillFilename), updated, 0o644); err != nil {
		_ = os.Rename(destination, row.SourcePath)
		return "", fmt.Errorf("update skill source name: %w", err)
	}
	if err := manager.Reload(); err != nil {
		return "", err
	}
	return destination, nil
}

func (manager *Manager) DeleteSourceSkill(row TableRow) error {
	if row.SourcePath == "" {
		return fmt.Errorf("skill has no configured source: %s", row.Skill)
	}
	if err := RemovePath(row.SourcePath); err != nil {
		return err
	}
	return manager.Reload()
}

func (manager *Manager) Copy(row TableRow, targetName string, overwrite bool) (string, error) {
	if row.SourcePath == "" {
		return "", fmt.Errorf("skill has no configured source: %s", row.Skill)
	}
	if row.ValidationError != "" {
		return "", fmt.Errorf("invalid skill %s: %s", row.DisplayName, row.ValidationError)
	}
	target, found := findNamedSkillSet(manager.targets, targetName)
	if !found {
		return "", fmt.Errorf("unknown skill target: %s", targetName)
	}
	destination := filepath.Join(target.Root, row.Skill)
	if err := replaceDirectory(row.SourcePath, destination, overwrite); err != nil {
		return "", err
	}
	if err := manager.Reload(); err != nil {
		return "", err
	}
	return destination, nil
}

func (manager *Manager) Delete(row TableRow, targetName string) (string, error) {
	target, found := findNamedSkillSet(manager.targets, targetName)
	if !found {
		return "", fmt.Errorf("unknown skill target: %s", targetName)
	}
	destination := row.TargetPaths[targetName]
	if destination == "" {
		destination = filepath.Join(target.Root, row.Skill)
	}
	if _, err := os.Lstat(destination); err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return "", fmt.Errorf("skill does not exist: %s", destination)
		}
		return "", err
	}
	if err := RemovePath(destination); err != nil {
		return "", err
	}
	if err := manager.Reload(); err != nil {
		return "", err
	}
	return destination, nil
}

func collectNamed(paths []config.NamedPath) ([]NamedSkillSet, error) {
	collected := make([]NamedSkillSet, 0, len(paths))
	for _, namedPath := range paths {
		skillSet, err := Collect(namedPath.Path)
		if err != nil {
			return nil, err
		}
		collected = append(collected, NamedSkillSet{Name: namedPath.Name, Skills: skillSet})
	}
	return collected, nil
}

func findNamedSkillSet(values []NamedSkillSet, name string) (SkillSet, bool) {
	for _, value := range values {
		if value.Name == name {
			return value.Skills, true
		}
	}
	return SkillSet{}, false
}

func findSkill(set SkillSet, name string) (Skill, bool) {
	for _, skill := range set.Skills {
		if skill.Name == name {
			return skill, true
		}
	}
	return Skill{}, false
}

func targetPath(target SkillSet, skill string) string {
	if existing, found := findSkill(target, skill); found {
		return existing.Path
	}
	return filepath.Join(target.Root, skill)
}

func replaceDirectory(source, destination string, overwrite bool) error {
	if _, err := os.Lstat(destination); err == nil {
		if !overwrite {
			return fmt.Errorf("destination already exists: %s", destination)
		}
		if err := RemovePath(destination); err != nil {
			return err
		}
	} else if !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return CopyDirectory(source, destination)
}
