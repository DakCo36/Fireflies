package skills

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

type Manager struct {
	sourcePath         string
	upstreamPaths      []config.NamedPath
	targetPaths        []config.NamedPath
	useFrontmatterName bool
	source             SkillSet
	upstreamSources    []NamedSkillSet
	targets            []NamedSkillSet
}

func LoadManager(
	sourcePath string,
	upstreamPaths []config.NamedPath,
	targetPaths []config.NamedPath,
	useFrontmatterName bool,
) (*Manager, error) {
	manager := &Manager{
		sourcePath:         sourcePath,
		upstreamPaths:      append([]config.NamedPath(nil), upstreamPaths...),
		targetPaths:        append([]config.NamedPath(nil), targetPaths...),
		useFrontmatterName: useFrontmatterName,
	}
	if err := manager.Reload(); err != nil {
		return nil, err
	}
	return manager, nil
}

func (manager *Manager) Source() SkillSet {
	return manager.source
}

func (manager *Manager) Targets() []NamedSkillSet {
	return manager.targets
}

func (manager *Manager) UpstreamSources() []NamedSkillSet {
	return manager.upstreamSources
}

func (manager *Manager) LocalUpstreamCopyPath(skill string) string {
	return filepath.Join(manager.source.Root, upstreamLocalFolder, skill)
}

func (manager *Manager) UpstreamSkillPath(skill string) (string, bool) {
	for _, source := range manager.upstreamSources {
		folder, found := source.Skills.Skills[skill]
		if found {
			return filepath.Join(source.Skills.Root, folder), true
		}
	}
	return "", false
}

func (manager *Manager) LocalRows() ([]string, []TableRow, error) {
	return LocalRows(manager.source, manager.targets)
}

func (manager *Manager) UpstreamRows() ([]string, []TableRow, error) {
	return UpstreamRows(manager.source, manager.upstreamSources)
}

func (manager *Manager) Reload() error {
	source, err := Collect(manager.sourcePath, manager.useFrontmatterName)
	if err != nil {
		return err
	}
	upstreamSources, err := collectNamed(manager.upstreamPaths, manager.useFrontmatterName)
	if err != nil {
		return err
	}
	targets, err := collectNamed(manager.targetPaths, manager.useFrontmatterName)
	if err != nil {
		return err
	}
	manager.source = source
	manager.upstreamSources = upstreamSources
	manager.targets = targets
	return nil
}

func (manager *Manager) Copy(row TableRow, targetName string, overwrite bool) (string, error) {
	if row.SourcePath == "" {
		return "", fmt.Errorf("skill has no source: %s", row.Skill)
	}
	target, found := findNamedSkillSet(manager.targets, targetName)
	if !found {
		return "", fmt.Errorf("unknown skill target: %s", targetName)
	}
	if err := validateSkillName(row.Skill); err != nil {
		return "", err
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

func (manager *Manager) CopyUpstream(row TableRow, overwrite bool) (string, error) {
	if row.SourcePath == "" {
		return "", fmt.Errorf("upstream skill has no source: %s", row.Skill)
	}
	if err := validateSkillName(row.Skill); err != nil {
		return "", err
	}
	destination := manager.LocalUpstreamCopyPath(row.Skill)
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
	destination, found := row.TargetPaths[targetName]
	if !found {
		if err := validateSkillName(row.Skill); err != nil {
			return "", err
		}
		destination = TargetPath(target, row.Skill)
	}
	if err := ensureWithinRoot(target.Root, destination); err != nil {
		return "", err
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

func collectNamed(paths []config.NamedPath, useFrontmatterName bool) ([]NamedSkillSet, error) {
	collected := make([]NamedSkillSet, 0, len(paths))
	for _, namedPath := range paths {
		skillSet, err := Collect(namedPath.Path, useFrontmatterName)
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

func validateSkillName(name string) error {
	if name == "" || name == "." || name == ".." || filepath.Base(name) != name || filepath.IsAbs(name) {
		return fmt.Errorf("unsafe skill name: %q", name)
	}
	return nil
}

func ensureWithinRoot(root, path string) error {
	relative, err := filepath.Rel(root, path)
	if err != nil {
		return err
	}
	if relative == ".." || strings.HasPrefix(relative, ".."+string(filepath.Separator)) || filepath.IsAbs(relative) {
		return fmt.Errorf("skill path escapes target root: %s", path)
	}
	return nil
}
