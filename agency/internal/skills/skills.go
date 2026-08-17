package skills

import (
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strings"
	"unicode/utf8"

	"go.yaml.in/yaml/v3"
)

const skillFilename = "SKILL.md"

var skillNamePattern = regexp.MustCompile(`^[a-z0-9]+(?:-[a-z0-9]+)*$`)

type Skill struct {
	Name            string
	Folder          string
	Path            string
	ValidationError string
}

type SkillSet struct {
	Root   string
	Skills []Skill
	Exists bool
}

type NamedSkillSet struct {
	Name   string
	Skills SkillSet
}

type TableRow struct {
	Skill           string
	DisplayName     string
	SourceName      string
	SourcePath      string
	RelativePath    string
	TargetPaths     map[string]string
	Cells           []string
	Origin          string
	ValidationError string
}

type snapshotFile struct {
	Path string
	Hash [sha256.Size]byte
}

func Collect(root string) (SkillSet, error) {
	metadata, err := os.Stat(root)
	if errors.Is(err, fs.ErrNotExist) {
		return SkillSet{Root: root}, nil
	}
	if err != nil {
		return SkillSet{}, err
	}
	if !metadata.IsDir() {
		return SkillSet{}, fmt.Errorf("skill root is not a directory: %s", root)
	}

	collected := SkillSet{Root: root, Exists: true}
	err = filepath.WalkDir(root, func(path string, entry fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if path != root && entry.IsDir() && strings.HasPrefix(entry.Name(), ".") {
			return filepath.SkipDir
		}
		if entry.IsDir() || entry.Name() != skillFilename {
			return nil
		}
		parent := filepath.Dir(path)
		folder, err := filepath.Rel(root, parent)
		if err != nil {
			return err
		}
		name := filepath.Base(parent)
		declaredName, validationError := readSkillName(path)
		if validationError == "" && declaredName != name {
			validationError = fmt.Sprintf("frontmatter name %q must match directory %q", declaredName, name)
		}
		collected.Skills = append(collected.Skills, Skill{
			Name:            name,
			Folder:          folder,
			Path:            parent,
			ValidationError: validationError,
		})
		return nil
	})
	if err != nil {
		return SkillSet{}, err
	}

	sort.Slice(collected.Skills, func(left, right int) bool {
		if collected.Skills[left].Name == collected.Skills[right].Name {
			return collected.Skills[left].Folder < collected.Skills[right].Folder
		}
		return collected.Skills[left].Name < collected.Skills[right].Name
	})
	counts := make(map[string]int, len(collected.Skills))
	for _, skill := range collected.Skills {
		counts[skill.Name]++
	}
	for index := range collected.Skills {
		if counts[collected.Skills[index].Name] > 1 {
			collected.Skills[index].ValidationError = "duplicate skill name in source: " + collected.Skills[index].Name
		}
	}
	return collected, nil
}

func readSkillName(path string) (string, string) {
	content, err := os.ReadFile(path)
	if err != nil {
		return "", err.Error()
	}
	if !utf8.Valid(content) {
		return "", "SKILL.md must be valid UTF-8"
	}
	text := string(content)
	if !strings.HasPrefix(text, "---\n") && !strings.HasPrefix(text, "---\r\n") {
		return "", "SKILL.md frontmatter is required"
	}
	lines := strings.Split(text, "\n")
	closing := -1
	for index := 1; index < len(lines); index++ {
		if strings.TrimSpace(strings.TrimSuffix(lines[index], "\r")) == "---" {
			closing = index
			break
		}
	}
	if closing < 0 {
		return "", "SKILL.md frontmatter closing delimiter is missing"
	}
	var metadata struct {
		Name        string `yaml:"name"`
		Description string `yaml:"description"`
	}
	if err := yaml.Unmarshal([]byte(strings.Join(lines[1:closing], "\n")), &metadata); err != nil {
		return "", "invalid SKILL.md frontmatter: " + err.Error()
	}
	if metadata.Name == "" {
		return "", "SKILL.md frontmatter name is required"
	}
	if strings.TrimSpace(metadata.Description) == "" {
		return metadata.Name, "SKILL.md frontmatter description is required"
	}
	return metadata.Name, ""
}

func replaceSkillName(content []byte, name string) ([]byte, error) {
	if !utf8.Valid(content) {
		return nil, errors.New("SKILL.md must be valid UTF-8")
	}
	lines := strings.Split(string(content), "\n")
	if len(lines) < 3 || strings.TrimSuffix(lines[0], "\r") != "---" {
		return nil, errors.New("SKILL.md frontmatter is required")
	}
	for index := 1; index < len(lines); index++ {
		line := strings.TrimSuffix(lines[index], "\r")
		if line == "---" {
			break
		}
		if !strings.HasPrefix(line, "name:") {
			continue
		}
		ending := ""
		if strings.HasSuffix(lines[index], "\r") {
			ending = "\r"
		}
		lines[index] = "name: " + name + ending
		return []byte(strings.Join(lines, "\n")), nil
	}
	return nil, errors.New("SKILL.md frontmatter name is required")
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
	metadata, err := os.Stat(root)
	if errors.Is(err, fs.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if !metadata.IsDir() {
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
		files = append(files, snapshotFile{Path: filepath.ToSlash(relative), Hash: sha256.Sum256(content)})
		return nil
	})
	sort.Slice(files, func(left, right int) bool { return files[left].Path < files[right].Path })
	return files, err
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
