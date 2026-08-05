package skills

import (
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"unicode/utf8"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

const skillFilename = "SKILL.md"
const upstreamLocalFolder = "matt-pocock"

type SkillSet struct {
	Root       string
	Skills     map[string]string
	Duplicates map[string][]string
	Exists     bool
}

type NamedSkillSet struct {
	Name   string
	Skills SkillSet
}

type TableRow struct {
	Skill       string
	Folder      string
	SourcePath  string
	TargetPaths map[string]string
	Cells       []string
	Origin      string
}

type snapshotFile struct {
	Path string
	Hash [sha256.Size]byte
}

func Collect(root string, useFrontmatterName bool) (SkillSet, error) {
	expandedRoot, err := config.ExpandPath(root)
	if err != nil {
		return SkillSet{}, err
	}
	_, err = os.Stat(expandedRoot)
	if errors.Is(err, fs.ErrNotExist) {
		return SkillSet{
			Root:       expandedRoot,
			Skills:     map[string]string{},
			Duplicates: map[string][]string{},
		}, nil
	}
	if err != nil {
		return SkillSet{}, err
	}

	collected := SkillSet{
		Root:       expandedRoot,
		Skills:     map[string]string{},
		Duplicates: map[string][]string{},
		Exists:     true,
	}
	err = filepath.WalkDir(expandedRoot, func(path string, entry fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if path != expandedRoot && entry.IsDir() && strings.HasPrefix(entry.Name(), ".") {
			return filepath.SkipDir
		}
		if entry.IsDir() || entry.Name() != skillFilename {
			return nil
		}

		parent := filepath.Dir(path)
		name := filepath.Base(parent)
		if useFrontmatterName {
			frontmatterName, found, err := readFrontmatterName(path)
			if err != nil {
				return err
			}
			if found {
				name = frontmatterName
			}
		}
		relative, err := filepath.Rel(expandedRoot, parent)
		if err != nil {
			return err
		}
		if existing, found := collected.Skills[name]; found {
			if _, recorded := collected.Duplicates[name]; !recorded {
				collected.Duplicates[name] = []string{filepath.ToSlash(existing)}
			}
			collected.Duplicates[name] = append(collected.Duplicates[name], filepath.ToSlash(relative))
			return nil
		}
		collected.Skills[name] = relative
		return nil
	})
	if err != nil {
		return SkillSet{}, err
	}
	return collected, nil
}

func readFrontmatterName(path string) (string, bool, error) {
	content, err := os.ReadFile(path)
	if err != nil {
		return "", false, fmt.Errorf("read skill frontmatter %s: %w", path, err)
	}
	if !utf8.Valid(content) {
		return "", false, fmt.Errorf("read skill frontmatter %s: invalid UTF-8", path)
	}

	lines := strings.Split(string(content), "\n")
	if len(lines) == 0 || strings.TrimSpace(strings.TrimSuffix(lines[0], "\r")) != "---" {
		return "", false, nil
	}
	for _, rawLine := range lines[1:] {
		line := strings.TrimSpace(strings.TrimSuffix(rawLine, "\r"))
		if line == "---" {
			return "", false, nil
		}
		if name, found := strings.CutPrefix(line, "name:"); found {
			return strings.Trim(strings.TrimSpace(name), "\"'"), true, nil
		}
	}
	return "", false, nil
}

func DirectoriesEqual(left, right string) (bool, error) {
	leftSnapshot, err := snapshot(left)
	if err != nil {
		return false, err
	}
	rightSnapshot, err := snapshot(right)
	if err != nil {
		return false, err
	}
	return slices.Equal(leftSnapshot, rightSnapshot), nil
}

func snapshot(root string) ([]snapshotFile, error) {
	info, err := os.Stat(root)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil, nil
		}
		return nil, err
	}
	if !info.IsDir() {
		return nil, nil
	}

	var files []snapshotFile
	err = filepath.WalkDir(root, func(path string, entry fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if entry.Type()&os.ModeSymlink != 0 {
			return fmt.Errorf("symlink inside skill directory is not supported: %s", path)
		}
		if !entry.Type().IsRegular() {
			return nil
		}
		content, err := os.ReadFile(path)
		if err != nil {
			return fmt.Errorf("hash file %s: %w", path, err)
		}
		relative, err := filepath.Rel(root, path)
		if err != nil {
			return err
		}
		files = append(files, snapshotFile{
			Path: filepath.ToSlash(relative),
			Hash: sha256.Sum256(content),
		})
		return nil
	})
	return files, err
}

func LocalRows(source SkillSet, targets []NamedSkillSet) ([]string, []TableRow, error) {
	headers := []string{"Skill", "Folder"}
	for _, target := range targets {
		headers = append(headers, target.Name)
	}

	var rows []TableRow
	for _, skill := range sortedSkillNames(source.Skills) {
		folder := source.Skills[skill]
		sourcePath := filepath.Join(source.Root, folder)
		targetPaths := make(map[string]string, len(targets))
		cells := []string{skill, filepath.ToSlash(folder)}
		for _, target := range targets {
			path := TargetPath(target.Skills, skill)
			targetPaths[target.Name] = path
			status := "missing"
			if _, found := target.Skills.Skills[skill]; found {
				equal, err := DirectoriesEqual(sourcePath, path)
				if err != nil {
					return nil, nil, err
				}
				if equal {
					status = "ok"
				} else {
					status = "stale"
				}
			}
			cells = append(cells, status)
		}
		rows = append(rows, TableRow{
			Skill:       skill,
			Folder:      filepath.ToSlash(folder),
			SourcePath:  sourcePath,
			TargetPaths: targetPaths,
			Cells:       cells,
			Origin:      "local",
		})
	}

	sourceNames := make(map[string]struct{}, len(source.Skills))
	for skill := range source.Skills {
		sourceNames[skill] = struct{}{}
	}
	targetNames := make(map[string]struct{})
	for _, target := range targets {
		for skill := range target.Skills.Skills {
			targetNames[skill] = struct{}{}
		}
	}
	var extraNames []string
	for skill := range targetNames {
		if _, found := sourceNames[skill]; !found {
			extraNames = append(extraNames, skill)
		}
	}
	sort.Strings(extraNames)
	for _, skill := range extraNames {
		var folders []string
		targetPaths := make(map[string]string, len(targets))
		for _, target := range targets {
			if folder, found := target.Skills.Skills[skill]; found {
				folders = append(folders, target.Name+":"+filepath.ToSlash(folder))
			}
		}
		folder := strings.Join(folders, ", ")
		cells := []string{skill, folder}
		for _, target := range targets {
			if _, found := target.Skills.Skills[skill]; found {
				targetPaths[target.Name] = TargetPath(target.Skills, skill)
				cells = append(cells, "extra")
			} else {
				cells = append(cells, "-")
			}
		}
		rows = append(rows, TableRow{
			Skill:       skill,
			Folder:      folder,
			TargetPaths: targetPaths,
			Cells:       cells,
			Origin:      "runtime",
		})
	}
	return headers, rows, nil
}

func UpstreamRows(source SkillSet, upstreamSources []NamedSkillSet) ([]string, []TableRow, error) {
	headers := []string{"Skill", "Folder", "Local"}
	var rows []TableRow
	for _, upstream := range upstreamSources {
		for _, skill := range sortedSkillNames(upstream.Skills.Skills) {
			folder := upstream.Skills.Skills[skill]
			sourcePath := filepath.Join(upstream.Skills.Root, folder)
			localPath := filepath.Join(source.Root, upstreamLocalFolder, skill)
			status := "missing"
			if _, err := os.Lstat(localPath); err == nil {
				equal, err := DirectoriesEqual(sourcePath, localPath)
				if err != nil {
					return nil, nil, err
				}
				if equal {
					status = "ok"
				} else {
					status = "stale"
				}
			} else if !errors.Is(err, fs.ErrNotExist) {
				return nil, nil, err
			}
			displayFolder := "upstream/" + upstream.Name + "/" + filepath.ToSlash(folder)
			rows = append(rows, TableRow{
				Skill:       skill,
				Folder:      displayFolder,
				SourcePath:  sourcePath,
				TargetPaths: map[string]string{"Local": localPath},
				Cells:       []string{skill, displayFolder, status},
				Origin:      "upstream",
			})
		}
	}
	return headers, rows, nil
}

func SourcePath(source SkillSet, skill string) (string, bool) {
	relative, found := source.Skills[skill]
	if !found {
		return "", false
	}
	return filepath.Join(source.Root, relative), true
}

func TargetPath(target SkillSet, skill string) string {
	if relative, found := target.Skills[skill]; found {
		return filepath.Join(target.Root, relative)
	}
	return filepath.Join(target.Root, skill)
}

func sortedSkillNames(values map[string]string) []string {
	names := make([]string, 0, len(values))
	for name := range values {
		names = append(names, name)
	}
	sort.Strings(names)
	return names
}

func CopyDirectory(source, destination string) error {
	if _, err := os.Lstat(destination); err == nil {
		return fmt.Errorf("destination already exists: %s", destination)
	} else if !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	if err := os.MkdirAll(destination, 0o755); err != nil {
		return fmt.Errorf("create destination %s: %w", destination, err)
	}

	return filepath.WalkDir(source, func(path string, entry fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		relative, err := filepath.Rel(source, path)
		if err != nil {
			return err
		}
		if relative == "." {
			return nil
		}
		target := filepath.Join(destination, relative)
		if entry.Type()&os.ModeSymlink != 0 {
			return fmt.Errorf("symlink inside skill directory is not supported: %s", path)
		}
		if entry.IsDir() {
			if err := os.MkdirAll(target, 0o755); err != nil {
				return fmt.Errorf("create directory %s: %w", target, err)
			}
			return nil
		}
		if !entry.Type().IsRegular() {
			return nil
		}
		if err := copyFile(path, target); err != nil {
			return fmt.Errorf("copy %s to %s: %w", path, target, err)
		}
		return nil
	})
}

func RemovePath(path string) error {
	metadata, err := os.Lstat(path)
	if err != nil {
		return fmt.Errorf("read path metadata %s: %w", path, err)
	}
	if metadata.Mode()&os.ModeSymlink != 0 || !metadata.IsDir() {
		if err := os.Remove(path); err != nil {
			return fmt.Errorf("remove file %s: %w", path, err)
		}
		return nil
	}
	if err := os.RemoveAll(path); err != nil {
		return fmt.Errorf("remove directory %s: %w", path, err)
	}
	return nil
}

func copyFile(source, destination string) error {
	input, err := os.Open(source)
	if err != nil {
		return err
	}
	defer input.Close()

	metadata, err := input.Stat()
	if err != nil {
		return err
	}
	output, err := os.OpenFile(destination, os.O_CREATE|os.O_EXCL|os.O_WRONLY, metadata.Mode().Perm())
	if err != nil {
		return err
	}
	_, copyErr := io.Copy(output, input)
	closeErr := output.Close()
	if copyErr != nil {
		return copyErr
	}
	if closeErr != nil {
		return closeErr
	}
	return os.Chmod(destination, metadata.Mode().Perm())
}
