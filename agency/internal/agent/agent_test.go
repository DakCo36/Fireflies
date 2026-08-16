package agent_test

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/agent"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
)

func TestLoadValidatesRuleSources(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	writeRule(t, source, "valid-name.md", "Git Convention", "Use when committing", "# Overview\n\nCommit carefully.\n")
	writeRule(t, source, "unicode.md", "코드 스타일", "코드를 변경할 때 사용", "본문\n")
	writeRule(t, source, "Git Convention.md", "Invalid Filename", "Use when testing", "Body\n")
	writeRule(t, source, "hash.md", "Hash", "Use # when testing", "Body\n")
	writeRule(t, source, "duplicate-a.md", "Duplicate", "First", "Body\n")
	writeRule(t, source, "duplicate-b.md", "Duplicate", "Second", "Body\n")

	loaded, err := agent.Load(
		[]config.NamedPath{{Name: "workspace", Path: source}},
		[]config.NamedPath{{Name: "Codex", Path: filepath.Join(root, "AGENTS.md")}},
	)
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}

	summaries := loaded.Items[0].Summaries
	if got := headings(summaries); !reflect.DeepEqual(got, []string{
		"Invalid Filename", "Duplicate", "Duplicate", "Hash", "코드 스타일", "Git Convention",
	}) {
		t.Fatalf("headings = %v", got)
	}
	for _, summary := range summaries {
		wantInvalid := summary.Heading == "Invalid Filename" || summary.Heading == "Duplicate" || summary.Heading == "Hash"
		if got := summary.Status == agent.Invalid; got != wantInvalid {
			t.Fatalf("%s status = %q, errors = %v", summary.Filename, summary.Status, summary.ValidationErrors)
		}
	}
	if errorsFor(summaries, "Git Convention.md") != "filename must match ^[A-Za-z0-9][A-Za-z0-9._-]*\\.md$" {
		t.Fatalf("invalid filename errors = %q", errorsFor(summaries, "Git Convention.md"))
	}
	if !strings.Contains(errorsFor(summaries, "hash.md"), "description must not contain '#'") {
		t.Fatalf("hash errors = %q", errorsFor(summaries, "hash.md"))
	}
	for _, filename := range []string{"duplicate-a.md", "duplicate-b.md"} {
		if !strings.Contains(errorsFor(summaries, filename), `title "Duplicate" is duplicated`) {
			t.Fatalf("%s errors = %q", filename, errorsFor(summaries, filename))
		}
	}
}

func TestRuleEditRenamesSourceAndReindexesManagedTargets(t *testing.T) {
	root := t.TempDir()
	source := config.NamedPath{Name: "workspace", Path: filepath.Join(root, "Rules")}
	target := config.NamedPath{Name: "Codex", Path: filepath.Join(root, "AGENTS.md")}
	oldPath := writeRule(t, source.Path, "code-style.md", "Code Style", "Use before coding", "Body\n")
	loaded := load(t, source.Path, target.Path)
	if err := agent.SyncRule(loaded.Items[0], loaded.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	rules, err := agent.LoadRuleSources([]config.NamedPath{source})
	if err != nil {
		t.Fatal(err)
	}

	edit, err := agent.BeginRuleEdit(rules[0], []config.NamedPath{source}, []config.NamedPath{target})
	if err != nil {
		t.Fatalf("BeginRuleEdit() error = %v", err)
	}
	writeRuleFile(t, oldPath, "Backend Code Style", "Use before backend coding", "Changed body\n")
	newPath, err := edit.Commit()
	if err != nil {
		t.Fatalf("Commit() error = %v", err)
	}
	if newPath != filepath.Join(source.Path, "backend-code-style.md") {
		t.Fatalf("new path = %q", newPath)
	}
	if _, err := os.Stat(oldPath); !os.IsNotExist(err) {
		t.Fatalf("old source still exists: %v", err)
	}

	runtime := readFile(t, target.Path)
	for _, expected := range []string{"# Code Style", "Use before coding", newPath} {
		if !strings.Contains(runtime, expected) {
			t.Fatalf("runtime missing %q:\n%s", expected, runtime)
		}
	}
	for _, unexpected := range []string{"# Backend Code Style", "Use before backend coding", oldPath} {
		if strings.Contains(runtime, unexpected) {
			t.Fatalf("runtime contains %q:\n%s", unexpected, runtime)
		}
	}

	loaded = load(t, source.Path, target.Path)
	summary := summaryByFilename(t, loaded.Items[0].Summaries, "backend-code-style.md")
	if summary.Registration != agent.Registered || summary.Status != agent.Stale {
		t.Fatalf("renamed Rule summary = %#v", summary)
	}
}

func TestRuleEditRollsBackWhenTitleCannotBecomeASCIIFilename(t *testing.T) {
	root := t.TempDir()
	source := config.NamedPath{Name: "workspace", Path: filepath.Join(root, "Rules")}
	target := config.NamedPath{Name: "Codex", Path: filepath.Join(root, "AGENTS.md")}
	path := writeRule(t, source.Path, "code-style.md", "Code Style", "Use before coding", "Body\n")
	loaded := load(t, source.Path, target.Path)
	if err := agent.SyncRule(loaded.Items[0], loaded.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	originalSource := readFile(t, path)
	originalTarget := readFile(t, target.Path)
	rules, err := agent.LoadRuleSources([]config.NamedPath{source})
	if err != nil {
		t.Fatal(err)
	}
	edit, err := agent.BeginRuleEdit(rules[0], []config.NamedPath{source}, []config.NamedPath{target})
	if err != nil {
		t.Fatal(err)
	}

	writeRuleFile(t, path, "코드 스타일", "코드를 작성할 때 사용", "변경된 본문\n")
	if _, err := edit.Commit(); err == nil || !strings.Contains(err.Error(), "ASCII kebab filename") {
		t.Fatalf("Commit() error = %v", err)
	}
	if got := readFile(t, path); got != originalSource {
		t.Fatalf("source was not rolled back:\n%s", got)
	}
	if got := readFile(t, target.Path); got != originalTarget {
		t.Fatalf("target changed after rollback:\n%s", got)
	}
}

func TestRuleEditRollsBackInvalidFrontmatter(t *testing.T) {
	source := config.NamedPath{Name: "workspace", Path: t.TempDir()}
	path := writeRule(t, source.Path, "code-style.md", "Code Style", "Use before coding", "Body\n")
	original := readFile(t, path)
	rules, err := agent.LoadRuleSources([]config.NamedPath{source})
	if err != nil {
		t.Fatal(err)
	}
	edit, err := agent.BeginRuleEdit(rules[0], []config.NamedPath{source}, nil)
	if err != nil {
		t.Fatal(err)
	}
	writeFile(t, path, "title: Broken\n")

	if _, err := edit.Commit(); err == nil || !strings.Contains(err.Error(), "frontmatter") {
		t.Fatalf("Commit() error = %v", err)
	}
	if got := readFile(t, path); got != original {
		t.Fatalf("source was not rolled back:\n%s", got)
	}
}

func TestRuleEditRollsBackFilenameCollision(t *testing.T) {
	source := config.NamedPath{Name: "workspace", Path: t.TempDir()}
	path := writeRule(t, source.Path, "code-style.md", "Code Style", "Use before coding", "Body\n")
	collisionPath := writeRule(t, source.Path, "backend-code-style.md", "Existing Rule", "Use existing", "Existing\n")
	original := readFile(t, path)
	originalCollision := readFile(t, collisionPath)
	rules, err := agent.LoadRuleSources([]config.NamedPath{source})
	if err != nil {
		t.Fatal(err)
	}
	edit, err := agent.BeginRuleEdit(summaryByFilename(t, rules, "code-style.md"), []config.NamedPath{source}, nil)
	if err != nil {
		t.Fatal(err)
	}
	writeRuleFile(t, path, "Backend Code Style", "Use before backend coding", "Changed\n")

	if _, err := edit.Commit(); err == nil || !strings.Contains(err.Error(), "already exists") {
		t.Fatalf("Commit() error = %v", err)
	}
	if got := readFile(t, path); got != original {
		t.Fatalf("source was not rolled back:\n%s", got)
	}
	if got := readFile(t, collisionPath); got != originalCollision {
		t.Fatalf("collision source changed:\n%s", got)
	}
}

func TestDeleteSourceRuleRemovesCanonicalFile(t *testing.T) {
	source := config.NamedPath{Name: "workspace", Path: t.TempDir()}
	path := writeRule(t, source.Path, "delete.md", "Delete", "Use delete", "Body\n")
	rules, err := agent.LoadRuleSources([]config.NamedPath{source})
	if err != nil {
		t.Fatal(err)
	}
	if err := agent.DeleteSourceRule(rules[0]); err != nil {
		t.Fatalf("DeleteSourceRule() error = %v", err)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("source path still exists: %v", err)
	}
}

func TestLoadNamespacesMultipleSourcesAndValidatesDuplicateTitlesGlobally(t *testing.T) {
	root := t.TempDir()
	workspace := filepath.Join(root, "workspace")
	nightwatch := filepath.Join(root, "nightwatch")
	writeRule(t, workspace, "git.md", "Git Convention", "Use Git", "Body\n")
	writeRule(t, nightwatch, "git.md", "Git Convention", "Use other Git", "Body\n")
	runtime := filepath.Join(root, "AGENTS.md")

	loaded, err := agent.Load(
		[]config.NamedPath{{Name: "workspace", Path: workspace}, {Name: "nightwatch", Path: nightwatch}},
		[]config.NamedPath{{Name: "Codex", Path: runtime}},
	)
	if err != nil {
		t.Fatal(err)
	}
	summaries := loaded.Items[0].Summaries
	if len(summaries) != 2 {
		t.Fatalf("summaries = %#v", summaries)
	}
	wantSources := map[string]bool{"workspace": true, "nightwatch": true}
	for _, summary := range summaries {
		if !wantSources[summary.SourceName] || summary.Status != agent.Invalid {
			t.Fatalf("summary = %#v", summary)
		}
		if !strings.Contains(strings.Join(summary.ValidationErrors, "; "), `title "Git Convention" is duplicated`) {
			t.Fatalf("errors = %v", summary.ValidationErrors)
		}
	}
}

func TestIndexTargetSyncsSelectedRulesInsideManagedBlock(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	writeRule(t, source, "z-last.md", "Z Last", "Use last", "Body Z\n")
	writeRule(t, source, "a-first.md", "A First", "Use first", "Body A\n")
	runtime := filepath.Join(root, "AGENTS.md")
	writeFile(t, runtime, "# Custom\n\nKeep me.\n")

	loaded := load(t, source, runtime)
	last := summaryByFilename(t, loaded.Items[0].Summaries, "z-last.md")
	first := summaryByFilename(t, loaded.Items[0].Summaries, "a-first.md")
	if err := agent.SyncRule(loaded.Items[0], last, false); err != nil {
		t.Fatalf("SyncRule(last) error = %v", err)
	}
	loaded = load(t, source, runtime)
	if err := agent.SyncRule(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, first.Filename), false); err != nil {
		t.Fatalf("SyncRule(first) error = %v", err)
	}

	content := readFile(t, runtime)
	want := "# Custom\n\nKeep me.\n\n" +
		"<!-- agency:rules:start -->\n" +
		"# A First\n\nUse first\nRead [A First](" + filepath.Join(source, "a-first.md") + ").\n\n" +
		"# Z Last\n\nUse last\nRead [Z Last](" + filepath.Join(source, "z-last.md") + ").\n" +
		"<!-- agency:rules:end -->\n"
	if content != want {
		t.Fatalf("runtime content:\n%s\nwant:\n%s", content, want)
	}

	loaded = load(t, source, runtime)
	for _, filename := range []string{"a-first.md", "z-last.md"} {
		summary := summaryByFilename(t, loaded.Items[0].Summaries, filename)
		if summary.Registration != agent.Registered || summary.Status != agent.Synced {
			t.Fatalf("%s summary = %#v", filename, summary)
		}
	}
}

func TestIndexTargetStatusIgnoresBodyAndDetectsMetadataChanges(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	path := writeRule(t, source, "git.md", "Git", "Use when committing", "Original body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	loaded := load(t, source, runtime)
	if err := agent.SyncRule(loaded.Items[0], loaded.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}

	writeRuleFile(t, path, "Git", "Use when committing", "Changed body\n")
	loaded = load(t, source, runtime)
	if got := loaded.Items[0].Summaries[0].Status; got != agent.Synced {
		t.Fatalf("body-only status = %q, want Synced", got)
	}

	writeRuleFile(t, path, "Git Workflow", "Use before committing", "Changed body\n")
	loaded = load(t, source, runtime)
	summary := loaded.Items[0].Summaries[0]
	if summary.Status != agent.Stale {
		t.Fatalf("metadata status = %q, want Stale", summary.Status)
	}
	if err := agent.SyncRule(loaded.Items[0], summary, true); err != nil {
		t.Fatal(err)
	}
	content := readFile(t, runtime)
	for _, expected := range []string{"# Git Workflow", "Use before committing", "Read [Git Workflow](" + path + ")."} {
		if !strings.Contains(content, expected) {
			t.Fatalf("runtime missing %q:\n%s", expected, content)
		}
	}
	for _, removed := range []string{"# Git\n", "Use when committing"} {
		if strings.Contains(content, removed) {
			t.Fatalf("runtime retained %q:\n%s", removed, content)
		}
	}
}

func TestIndexTargetDeletesOneRuleAndPreservesOutsideContent(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	writeRule(t, source, "a.md", "A", "Use A", "A body\n")
	writeRule(t, source, "b.md", "B", "Use B", "B body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	writeFile(t, runtime, "Before\n")
	loaded := load(t, source, runtime)
	for _, filename := range []string{"a.md", "b.md"} {
		if err := agent.SyncRule(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, filename), false); err != nil {
			t.Fatal(err)
		}
		loaded = load(t, source, runtime)
	}

	if err := agent.DeleteRule(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, "a.md")); err != nil {
		t.Fatal(err)
	}
	content := readFile(t, runtime)
	if !strings.HasPrefix(content, "Before\n") || !strings.Contains(content, "# B\n") {
		t.Fatalf("runtime lost retained content:\n%s", content)
	}
	if strings.Contains(content, "# A\n") {
		t.Fatalf("runtime retained deleted rule:\n%s", content)
	}
}

func TestIndexTargetPreservesInvalidAndOrphanEntriesWhenSyncingAnother(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	invalidPath := writeRule(t, source, "invalid-later.md", "Invalid Later", "Use before invalid", "Body\n")
	orphanPath := writeRule(t, source, "orphan-later.md", "Orphan Later", "Use before orphan", "Body\n")
	writeRule(t, source, "new.md", "New", "Use new", "Body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	loaded := load(t, source, runtime)
	for _, filename := range []string{"invalid-later.md", "orphan-later.md"} {
		if err := agent.SyncRule(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, filename), false); err != nil {
			t.Fatal(err)
		}
		loaded = load(t, source, runtime)
	}
	writeRuleFile(t, invalidPath, "Invalid Later", "Use # invalid", "Body\n")
	if err := os.Remove(orphanPath); err != nil {
		t.Fatal(err)
	}
	loaded = load(t, source, runtime)
	if err := agent.SyncRule(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, "new.md"), false); err != nil {
		t.Fatal(err)
	}

	content := readFile(t, runtime)
	for _, heading := range []string{"# Invalid Later", "# Orphan Later", "# New"} {
		if !strings.Contains(content, heading) {
			t.Fatalf("runtime lost %q:\n%s", heading, content)
		}
	}
}

func TestDeleteCustomSectionOutsideManagedBlockPreservesManagedEntryWithSameTitle(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	writeRule(t, source, "git.md", "Git", "Use Git", "Body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	loaded := load(t, source, runtime)
	if err := agent.SyncRule(loaded.Items[0], loaded.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	managed := readFile(t, runtime)
	writeFile(t, runtime, "# Git\n\nManual custom content.\n\n"+managed)
	loaded = load(t, source, runtime)
	var custom agent.RuleSummary
	for _, summary := range loaded.Items[0].Summaries {
		if summary.Registration == agent.Custom && summary.SourcePath == "" {
			custom = summary
			break
		}
	}
	if custom.Heading == "" {
		t.Fatalf("custom summary not found: %#v", loaded.Items[0].Summaries)
	}
	if err := agent.DeleteRule(loaded.Items[0], custom); err != nil {
		t.Fatal(err)
	}

	content := readFile(t, runtime)
	if strings.Contains(content, "Manual custom content") {
		t.Fatalf("runtime retained custom section:\n%s", content)
	}
	for _, retained := range []string{"<!-- agency:rules:start -->", "Read [Git]("} {
		if !strings.Contains(content, retained) {
			t.Fatalf("runtime lost managed content %q:\n%s", retained, content)
		}
	}
}

func TestSyncRejectsInvalidRule(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	writeRule(t, source, "invalid name.md", "Invalid", "Use invalid", "Body\n")
	loaded := load(t, source, filepath.Join(root, "AGENTS.md"))

	err := agent.SyncRule(loaded.Items[0], loaded.Items[0].Summaries[0], false)
	if err == nil || !strings.Contains(err.Error(), "invalid rule") {
		t.Fatalf("SyncRule() error = %v", err)
	}
}

func TestLoadReportsFrontmatterValidationErrors(t *testing.T) {
	tests := []struct {
		name    string
		content string
		want    string
	}{
		{name: "missing start", content: "title: Missing\ndescription: Missing\n", want: "frontmatter must start"},
		{name: "missing end", content: "---\ntitle: Missing\ndescription: Missing\n", want: "frontmatter closing"},
		{name: "unknown field", content: "---\ntitle: Unknown\ndescription: Unknown\nglobs: '*.go'\n---\n", want: "field globs not found"},
		{name: "missing title", content: "---\ndescription: Missing title\n---\n", want: "title is required"},
		{name: "multiline title", content: "---\ntitle: |\n  Multi\n  line\ndescription: Multi title\n---\n", want: "title must be a single line"},
		{name: "spaced title", content: "---\ntitle: ' Spaced '\ndescription: Spaced title\n---\n", want: "title must not have leading or trailing whitespace"},
		{name: "hash title", content: "---\ntitle: 'Hash # Title'\ndescription: Hash title\n---\n", want: "title must not contain '#'"},
		{name: "missing description", content: "---\ntitle: Missing Description\ndescription: '  '\n---\n", want: "description is required"},
		{name: "block hash description", content: "---\ntitle: Hash Description\ndescription: |\n  Use when C# changes\n---\n", want: "description must not contain '#'"},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			root := t.TempDir()
			source := filepath.Join(root, "Rules")
			writeFile(t, filepath.Join(source, "test.md"), test.content)
			loaded := load(t, source, filepath.Join(root, "AGENTS.md"))
			summary := loaded.Items[0].Summaries[0]
			if summary.Status != agent.Invalid || !strings.Contains(strings.Join(summary.ValidationErrors, "; "), test.want) {
				t.Fatalf("summary = %#v, want error containing %q", summary, test.want)
			}
		})
	}
}

func TestLoadRejectsNonDirectorySource(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	writeFile(t, source, "not a directory")

	_, err := agent.Load([]config.NamedPath{{Name: "source", Path: source}}, nil)
	if err == nil || !strings.Contains(err.Error(), "must be a directory") {
		t.Fatalf("Load() error = %v", err)
	}
}

func TestLoadRejectsMalformedManagedIndex(t *testing.T) {
	tests := []struct {
		name    string
		content string
		want    string
	}{
		{name: "missing end", content: "<!-- agency:rules:start -->\n", want: "markers must appear exactly once"},
		{name: "duplicate start", content: "<!-- agency:rules:start -->\n<!-- agency:rules:start -->\n<!-- agency:rules:end -->", want: "markers must appear exactly once"},
		{name: "out of order", content: "<!-- agency:rules:end -->\n<!-- agency:rules:start -->", want: "markers are out of order"},
		{name: "invalid Read link", content: "<!-- agency:rules:start -->\n# Git\n\nNo link\n<!-- agency:rules:end -->", want: "invalid Read link"},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			root := t.TempDir()
			source := filepath.Join(root, "Rules")
			writeRule(t, source, "git.md", "Git", "Use Git", "Body\n")
			runtime := filepath.Join(root, "AGENTS.md")
			writeFile(t, runtime, test.content)

			_, err := agent.Load(
				[]config.NamedPath{{Name: "source", Path: source}},
				[]config.NamedPath{{Name: "Codex", Path: runtime}},
			)
			if err == nil || !strings.Contains(err.Error(), test.want) {
				t.Fatalf("Load() error = %v, want containing %q", err, test.want)
			}
		})
	}
}

func TestSyncRejectsDuplicateCopy(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Rules")
	writeRule(t, source, "git.md", "Git", "Use Git", "Body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	loaded := load(t, source, runtime)
	if err := agent.SyncRule(loaded.Items[0], loaded.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	loaded = load(t, source, runtime)
	summary := loaded.Items[0].Summaries[0]
	if err := agent.SyncRule(loaded.Items[0], summary, false); err == nil || !strings.Contains(err.Error(), "already registered") {
		t.Fatalf("duplicate SyncRule() error = %v", err)
	}
}

func load(t *testing.T, source, runtime string) agent.Collection {
	t.Helper()
	loaded, err := agent.Load(
		[]config.NamedPath{{Name: "source", Path: source}},
		[]config.NamedPath{{Name: "Codex", Path: runtime}},
	)
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}
	return loaded
}

func writeRule(t *testing.T, directory, filename, title, description, body string) string {
	t.Helper()
	if err := os.MkdirAll(directory, 0o755); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(directory, filename)
	writeRuleFile(t, path, title, description, body)
	return path
}

func writeRuleFile(t *testing.T, path, title, description, body string) {
	t.Helper()
	content := "---\ntitle: " + title + "\ndescription: " + description + "\n---\n\n" + body
	writeFile(t, path, content)
}

func writeFile(t *testing.T, path, content string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func readFile(t *testing.T, path string) string {
	t.Helper()
	content, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return string(content)
}

func headings(summaries []agent.RuleSummary) []string {
	values := make([]string, len(summaries))
	for index, summary := range summaries {
		values[index] = summary.Heading
	}
	return values
}

func summaryByFilename(t *testing.T, summaries []agent.RuleSummary, filename string) agent.RuleSummary {
	t.Helper()
	for _, summary := range summaries {
		if summary.Filename == filename {
			return summary
		}
	}
	t.Fatalf("summary %s not found", filename)
	return agent.RuleSummary{}
}

func errorsFor(summaries []agent.RuleSummary, filename string) string {
	for _, summary := range summaries {
		if summary.Filename == filename {
			return strings.Join(summary.ValidationErrors, "; ")
		}
	}
	return ""
}
