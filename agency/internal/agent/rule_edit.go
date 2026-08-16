package agent

import (
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"net/url"
	"os"
	"path/filepath"
	"strings"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

type fileSnapshot struct {
	path    string
	content []byte
	mode    fs.FileMode
	exists  bool
}

type RuleEdit struct {
	original        RuleSummary
	sources         []config.NamedPath
	sourceSnapshot  fileSnapshot
	targetSnapshots []fileSnapshot
	currentPath     string
	mutatedTargets  map[string]bool
}

func BeginRuleEdit(rule RuleSummary, sources, targets []config.NamedPath) (*RuleEdit, error) {
	if rule.SourcePath == "" {
		return nil, errors.New("Rule source path is required")
	}
	sourceSnapshot, err := snapshotFile(rule.SourcePath)
	if err != nil {
		return nil, err
	}
	if !sourceSnapshot.exists {
		return nil, fmt.Errorf("Rule source does not exist: %s", rule.SourcePath)
	}
	targetSnapshots := make([]fileSnapshot, 0, len(targets))
	for _, target := range targets {
		snapshot, err := snapshotFile(target.Path)
		if err != nil {
			return nil, err
		}
		targetSnapshots = append(targetSnapshots, snapshot)
	}
	return &RuleEdit{
		original:        rule,
		sources:         append([]config.NamedPath(nil), sources...),
		sourceSnapshot:  sourceSnapshot,
		targetSnapshots: targetSnapshots,
		currentPath:     rule.SourcePath,
		mutatedTargets:  make(map[string]bool),
	}, nil
}

func (edit *RuleEdit) Commit() (string, error) {
	edited, err := edit.validateSource()
	if err != nil {
		return "", edit.fail(err)
	}
	destination := edit.original.SourcePath
	if edited.Heading != edit.original.Heading {
		filename, err := kebabRuleFilename(edited.Heading)
		if err != nil {
			return "", edit.fail(err)
		}
		destination = filepath.Join(filepath.Dir(edit.original.SourcePath), filename)
	}
	if destination == edit.original.SourcePath {
		return destination, nil
	}
	if err := ensureRenameDestination(edit.original.SourcePath, destination); err != nil {
		return "", edit.fail(err)
	}
	if err := os.Rename(edit.original.SourcePath, destination); err != nil {
		return "", edit.fail(fmt.Errorf("rename Rule source %s to %s: %w", edit.original.SourcePath, destination, err))
	}
	edit.currentPath = destination
	if err := edit.reindexTargets(edit.original.SourcePath, destination); err != nil {
		return "", edit.fail(err)
	}
	return destination, nil
}

func (edit *RuleEdit) Rollback() error {
	var failures []string
	if edit.currentPath != edit.sourceSnapshot.path {
		if err := os.Rename(edit.currentPath, edit.sourceSnapshot.path); err != nil && !errors.Is(err, fs.ErrNotExist) {
			failures = append(failures, err.Error())
		}
		edit.currentPath = edit.sourceSnapshot.path
	}
	if err := writeFileAtomic(edit.sourceSnapshot.path, edit.sourceSnapshot.content, edit.sourceSnapshot.mode); err != nil {
		failures = append(failures, err.Error())
	}
	for _, snapshot := range edit.targetSnapshots {
		if !edit.mutatedTargets[snapshot.path] {
			continue
		}
		if err := restoreSnapshot(snapshot); err != nil {
			failures = append(failures, err.Error())
		}
	}
	if len(failures) > 0 {
		return errors.New(strings.Join(failures, "; "))
	}
	return nil
}

func (edit *RuleEdit) fail(cause error) error {
	if rollbackErr := edit.Rollback(); rollbackErr != nil {
		return fmt.Errorf("%w; rollback Rule edit: %v", cause, rollbackErr)
	}
	return cause
}

func (edit *RuleEdit) validateSource() (RuleSummary, error) {
	rules, err := LoadRuleSources(edit.sources)
	if err != nil {
		return RuleSummary{}, err
	}
	for _, rule := range rules {
		if filepath.Clean(rule.SourcePath) != filepath.Clean(edit.original.SourcePath) {
			continue
		}
		if len(rule.ValidationErrors) > 0 || rule.Status == Invalid {
			return RuleSummary{}, fmt.Errorf("invalid Rule %s: %s", rule.Filename, strings.Join(rule.ValidationErrors, "; "))
		}
		return rule, nil
	}
	return RuleSummary{}, fmt.Errorf("edited Rule source is missing: %s", edit.original.SourcePath)
}

func (edit *RuleEdit) reindexTargets(oldPath, newPath string) error {
	for _, snapshot := range edit.targetSnapshots {
		if !snapshot.exists {
			continue
		}
		current, err := os.ReadFile(snapshot.path)
		if err != nil {
			return fmt.Errorf("read Rule index %s: %w", snapshot.path, err)
		}
		if !bytes.Equal(current, snapshot.content) {
			return fmt.Errorf("Rule index changed while editing: %s", snapshot.path)
		}
		updated, changed, err := reindexRulePath(string(current), oldPath, newPath)
		if err != nil {
			return fmt.Errorf("reindex Rule path in %s: %w", snapshot.path, err)
		}
		if !changed {
			continue
		}
		if err := writeFileAtomic(snapshot.path, []byte(updated), snapshot.mode); err != nil {
			return err
		}
		edit.mutatedTargets[snapshot.path] = true
	}
	return nil
}

func snapshotFile(path string) (fileSnapshot, error) {
	metadata, err := os.Stat(path)
	if errors.Is(err, fs.ErrNotExist) {
		return fileSnapshot{path: path}, nil
	}
	if err != nil {
		return fileSnapshot{}, fmt.Errorf("stat file %s: %w", path, err)
	}
	content, err := os.ReadFile(path)
	if err != nil {
		return fileSnapshot{}, fmt.Errorf("read file %s: %w", path, err)
	}
	return fileSnapshot{path: path, content: content, mode: metadata.Mode(), exists: true}, nil
}

func restoreSnapshot(snapshot fileSnapshot) error {
	if snapshot.exists {
		return writeFileAtomic(snapshot.path, snapshot.content, snapshot.mode)
	}
	if err := os.Remove(snapshot.path); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return nil
}

func writeFileAtomic(path string, content []byte, mode fs.FileMode) error {
	temporary, err := os.CreateTemp(filepath.Dir(path), ".agency-rule-*")
	if err != nil {
		return fmt.Errorf("create temporary file for %s: %w", path, err)
	}
	temporaryPath := temporary.Name()
	defer os.Remove(temporaryPath)
	if err := temporary.Chmod(mode.Perm()); err != nil {
		_ = temporary.Close()
		return fmt.Errorf("set temporary file mode for %s: %w", path, err)
	}
	if _, err := temporary.Write(content); err != nil {
		_ = temporary.Close()
		return fmt.Errorf("write temporary file for %s: %w", path, err)
	}
	if err := temporary.Close(); err != nil {
		return fmt.Errorf("close temporary file for %s: %w", path, err)
	}
	if err := os.Rename(temporaryPath, path); err != nil {
		return fmt.Errorf("replace file %s: %w", path, err)
	}
	return nil
}

func ensureRenameDestination(source, destination string) error {
	metadata, err := os.Stat(destination)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	sourceMetadata, err := os.Stat(source)
	if err != nil {
		return err
	}
	samePathIgnoringCase := strings.EqualFold(filepath.Clean(source), filepath.Clean(destination))
	if samePathIgnoringCase && os.SameFile(sourceMetadata, metadata) {
		return nil
	}
	return fmt.Errorf("Rule source already exists: %s", destination)
}

func kebabRuleFilename(title string) (string, error) {
	var builder strings.Builder
	separator := false
	for _, character := range title {
		switch {
		case character >= 'A' && character <= 'Z':
			if separator && builder.Len() > 0 {
				builder.WriteByte('-')
			}
			builder.WriteRune(character + ('a' - 'A'))
			separator = false
		case character >= 'a' && character <= 'z', character >= '0' && character <= '9':
			if separator && builder.Len() > 0 {
				builder.WriteByte('-')
			}
			builder.WriteRune(character)
			separator = false
		case character > 127:
			return "", fmt.Errorf("Rule title cannot be converted to an ASCII kebab filename: %q", title)
		default:
			separator = builder.Len() > 0
		}
	}
	if builder.Len() == 0 {
		return "", fmt.Errorf("Rule title cannot be converted to an ASCII kebab filename: %q", title)
	}
	return builder.String() + ".md", nil
}

func reindexRulePath(content, oldPath, newPath string) (string, bool, error) {
	block, err := parseManagedBlock(content)
	if err != nil {
		return "", false, err
	}
	if !block.found {
		return content, false, nil
	}
	entries, err := parseManagedEntries(block.content)
	if err != nil {
		return "", false, err
	}
	matches := 0
	for _, entry := range entries {
		if filepath.Clean(entry.sourcePath) == filepath.Clean(oldPath) {
			matches++
		}
	}
	if matches == 0 {
		return content, false, nil
	}
	if matches > 1 {
		return "", false, fmt.Errorf("Rule path appears more than once: %s", oldPath)
	}
	oldURL := (&url.URL{Path: filepath.ToSlash(oldPath)}).EscapedPath()
	newURL := (&url.URL{Path: filepath.ToSlash(newPath)}).EscapedPath()
	oldLink := "](" + oldURL + ")."
	newLink := "](" + newURL + ")."
	if strings.Count(block.content, oldLink) != 1 {
		return "", false, fmt.Errorf("managed Rule link is missing for path: %s", oldPath)
	}
	start := strings.Index(content, managedBlockStart) + len(managedBlockStart)
	end := strings.Index(content[start:], managedBlockEnd) + start
	managed := strings.Replace(content[start:end], oldLink, newLink, 1)
	return content[:start] + managed + content[end:], true, nil
}
