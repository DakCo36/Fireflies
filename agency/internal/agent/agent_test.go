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

func TestLoadValidatesInstructionSources(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	writeInstruction(t, source, "valid-name.md", "Git Convention", "Use when committing", "# Overview\n\nCommit carefully.\n")
	writeInstruction(t, source, "unicode.md", "코드 스타일", "코드를 변경할 때 사용", "본문\n")
	writeInstruction(t, source, "Git Convention.md", "Invalid Filename", "Use when testing", "Body\n")
	writeInstruction(t, source, "hash.md", "Hash", "Use # when testing", "Body\n")
	writeInstruction(t, source, "duplicate-a.md", "Duplicate", "First", "Body\n")
	writeInstruction(t, source, "duplicate-b.md", "Duplicate", "Second", "Body\n")

	loaded, err := agent.Load(source, []config.NamedPath{{Name: "Codex", Path: filepath.Join(root, "AGENTS.md")}}, nil)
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

func TestIndexTargetSyncsSelectedInstructionsInsideManagedBlock(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	writeInstruction(t, source, "z-last.md", "Z Last", "Use last", "Body Z\n")
	writeInstruction(t, source, "a-first.md", "A First", "Use first", "Body A\n")
	runtime := filepath.Join(root, "AGENTS.md")
	writeFile(t, runtime, "# Custom\n\nKeep me.\n")

	loaded := load(t, source, runtime, "")
	last := summaryByFilename(t, loaded.Items[0].Summaries, "z-last.md")
	first := summaryByFilename(t, loaded.Items[0].Summaries, "a-first.md")
	if err := agent.SyncInstruction(loaded.Items[0], last, false); err != nil {
		t.Fatalf("SyncInstruction(last) error = %v", err)
	}
	loaded = load(t, source, runtime, "")
	if err := agent.SyncInstruction(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, first.Filename), false); err != nil {
		t.Fatalf("SyncInstruction(first) error = %v", err)
	}

	content := readFile(t, runtime)
	want := "# Custom\n\nKeep me.\n\n" +
		"<!-- agency:instructions:start -->\n" +
		"# A First\n\nUse first\n\nRead [A First](" + filepath.Join(source, "a-first.md") + ").\n\n" +
		"# Z Last\n\nUse last\n\nRead [Z Last](" + filepath.Join(source, "z-last.md") + ").\n" +
		"<!-- agency:instructions:end -->\n"
	if content != want {
		t.Fatalf("runtime content:\n%s\nwant:\n%s", content, want)
	}

	loaded = load(t, source, runtime, "")
	for _, filename := range []string{"a-first.md", "z-last.md"} {
		summary := summaryByFilename(t, loaded.Items[0].Summaries, filename)
		if summary.Registration != agent.Registered || summary.Status != agent.Synced {
			t.Fatalf("%s summary = %#v", filename, summary)
		}
	}
}

func TestIndexTargetStatusIgnoresBodyAndDetectsMetadataChanges(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	path := writeInstruction(t, source, "git.md", "Git", "Use when committing", "Original body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	loaded := load(t, source, runtime, "")
	if err := agent.SyncInstruction(loaded.Items[0], loaded.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}

	writeInstructionFile(t, path, "Git", "Use when committing", "Changed body\n")
	loaded = load(t, source, runtime, "")
	if got := loaded.Items[0].Summaries[0].Status; got != agent.Synced {
		t.Fatalf("body-only status = %q, want Synced", got)
	}

	writeInstructionFile(t, path, "Git Workflow", "Use before committing", "Changed body\n")
	loaded = load(t, source, runtime, "")
	summary := loaded.Items[0].Summaries[0]
	if summary.Status != agent.Stale {
		t.Fatalf("metadata status = %q, want Stale", summary.Status)
	}
	if err := agent.SyncInstruction(loaded.Items[0], summary, true); err != nil {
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

func TestIndexTargetDeletesOneInstructionAndPreservesOutsideContent(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	writeInstruction(t, source, "a.md", "A", "Use A", "A body\n")
	writeInstruction(t, source, "b.md", "B", "Use B", "B body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	writeFile(t, runtime, "Before\n")
	loaded := load(t, source, runtime, "")
	for _, filename := range []string{"a.md", "b.md"} {
		if err := agent.SyncInstruction(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, filename), false); err != nil {
			t.Fatal(err)
		}
		loaded = load(t, source, runtime, "")
	}

	if err := agent.DeleteInstruction(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, "a.md")); err != nil {
		t.Fatal(err)
	}
	content := readFile(t, runtime)
	if !strings.HasPrefix(content, "Before\n") || !strings.Contains(content, "# B\n") {
		t.Fatalf("runtime lost retained content:\n%s", content)
	}
	if strings.Contains(content, "# A\n") {
		t.Fatalf("runtime retained deleted instruction:\n%s", content)
	}
}

func TestIndexTargetPreservesInvalidAndOrphanEntriesWhenSyncingAnother(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	invalidPath := writeInstruction(t, source, "invalid-later.md", "Invalid Later", "Use before invalid", "Body\n")
	orphanPath := writeInstruction(t, source, "orphan-later.md", "Orphan Later", "Use before orphan", "Body\n")
	writeInstruction(t, source, "new.md", "New", "Use new", "Body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	loaded := load(t, source, runtime, "")
	for _, filename := range []string{"invalid-later.md", "orphan-later.md"} {
		if err := agent.SyncInstruction(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, filename), false); err != nil {
			t.Fatal(err)
		}
		loaded = load(t, source, runtime, "")
	}
	writeInstructionFile(t, invalidPath, "Invalid Later", "Use # invalid", "Body\n")
	if err := os.Remove(orphanPath); err != nil {
		t.Fatal(err)
	}
	loaded = load(t, source, runtime, "")
	if err := agent.SyncInstruction(loaded.Items[0], summaryByFilename(t, loaded.Items[0].Summaries, "new.md"), false); err != nil {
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
	source := filepath.Join(root, "Instructions")
	writeInstruction(t, source, "git.md", "Git", "Use Git", "Body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	loaded := load(t, source, runtime, "")
	if err := agent.SyncInstruction(loaded.Items[0], loaded.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	managed := readFile(t, runtime)
	writeFile(t, runtime, "# Git\n\nManual custom content.\n\n"+managed)
	loaded = load(t, source, runtime, "")
	var custom agent.InstructionSummary
	for _, summary := range loaded.Items[0].Summaries {
		if summary.Registration == agent.Custom && summary.SourcePath == "" {
			custom = summary
			break
		}
	}
	if custom.Heading == "" {
		t.Fatalf("custom summary not found: %#v", loaded.Items[0].Summaries)
	}
	if err := agent.DeleteInstruction(loaded.Items[0], custom); err != nil {
		t.Fatal(err)
	}

	content := readFile(t, runtime)
	if strings.Contains(content, "Manual custom content") {
		t.Fatalf("runtime retained custom section:\n%s", content)
	}
	for _, retained := range []string{"<!-- agency:instructions:start -->", "Read [Git]("} {
		if !strings.Contains(content, retained) {
			t.Fatalf("runtime lost managed content %q:\n%s", retained, content)
		}
	}
}

func TestCursorTargetCopiesVerbatimAndTracksFullContent(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	sourcePath := writeInstruction(t, source, "git.md", "Git", "Use Git", "Original body\n")
	cursor := filepath.Join(root, "project", ".cursor", "rules")
	loaded := load(t, source, "", cursor)
	target := loaded.Items[0]
	summary := target.Summaries[0]
	if target.Mode != agent.CursorRules || summary.Status != agent.NoStatus {
		t.Fatalf("cursor target = %#v, summary = %#v", target, summary)
	}
	if err := agent.SyncInstruction(target, summary, false); err != nil {
		t.Fatal(err)
	}
	runtimePath := filepath.Join(cursor, "git.mdc")
	if got, want := readFile(t, runtimePath), readFile(t, sourcePath); got != want {
		t.Fatalf("cursor content = %q, want %q", got, want)
	}

	writeInstructionFile(t, sourcePath, "Git", "Use Git", "Changed body\n")
	loaded = load(t, source, "", cursor)
	summary = loaded.Items[0].Summaries[0]
	if summary.Status != agent.Stale {
		t.Fatalf("cursor body status = %q, want Stale", summary.Status)
	}
	if err := agent.SyncInstruction(loaded.Items[0], summary, true); err != nil {
		t.Fatal(err)
	}
	if got, want := readFile(t, runtimePath), readFile(t, sourcePath); got != want {
		t.Fatalf("overwritten cursor content = %q, want %q", got, want)
	}
	loaded = load(t, source, "", cursor)
	if err := agent.DeleteInstruction(loaded.Items[0], loaded.Items[0].Summaries[0]); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(runtimePath); !os.IsNotExist(err) {
		t.Fatalf("cursor runtime still exists: %v", err)
	}
}

func TestSyncRejectsInvalidInstruction(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	writeInstruction(t, source, "invalid name.md", "Invalid", "Use invalid", "Body\n")
	loaded := load(t, source, filepath.Join(root, "AGENTS.md"), "")

	err := agent.SyncInstruction(loaded.Items[0], loaded.Items[0].Summaries[0], false)
	if err == nil || !strings.Contains(err.Error(), "invalid instruction") {
		t.Fatalf("SyncInstruction() error = %v", err)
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
			source := filepath.Join(root, "Instructions")
			writeFile(t, filepath.Join(source, "test.md"), test.content)
			loaded := load(t, source, filepath.Join(root, "AGENTS.md"), "")
			summary := loaded.Items[0].Summaries[0]
			if summary.Status != agent.Invalid || !strings.Contains(strings.Join(summary.ValidationErrors, "; "), test.want) {
				t.Fatalf("summary = %#v, want error containing %q", summary, test.want)
			}
		})
	}
}

func TestLoadRejectsNonDirectorySource(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	writeFile(t, source, "not a directory")

	_, err := agent.Load(source, nil, nil)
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
		{name: "missing end", content: "<!-- agency:instructions:start -->\n", want: "markers must appear exactly once"},
		{name: "duplicate start", content: "<!-- agency:instructions:start -->\n<!-- agency:instructions:start -->\n<!-- agency:instructions:end -->", want: "markers must appear exactly once"},
		{name: "out of order", content: "<!-- agency:instructions:end -->\n<!-- agency:instructions:start -->", want: "markers are out of order"},
		{name: "invalid Read link", content: "<!-- agency:instructions:start -->\n# Git\n\nNo link\n<!-- agency:instructions:end -->", want: "invalid Read link"},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			root := t.TempDir()
			source := filepath.Join(root, "Instructions")
			writeInstruction(t, source, "git.md", "Git", "Use Git", "Body\n")
			runtime := filepath.Join(root, "AGENTS.md")
			writeFile(t, runtime, test.content)

			_, err := agent.Load(source, []config.NamedPath{{Name: "Codex", Path: runtime}}, nil)
			if err == nil || !strings.Contains(err.Error(), test.want) {
				t.Fatalf("Load() error = %v, want containing %q", err, test.want)
			}
		})
	}
}

func TestCursorTargetDeletesCustomRule(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	writeInstruction(t, source, "git.md", "Git", "Use Git", "Body\n")
	cursor := filepath.Join(root, ".cursor", "rules")
	customPath := filepath.Join(cursor, "custom.mdc")
	writeFile(t, customPath, "Custom\n")
	loaded := load(t, source, "", cursor)
	custom := loaded.Items[0].Summaries[1]
	if custom.Registration != agent.Custom {
		t.Fatalf("custom summary = %#v", custom)
	}
	if err := agent.DeleteInstruction(loaded.Items[0], custom); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(customPath); !os.IsNotExist(err) {
		t.Fatalf("custom Cursor rule still exists: %v", err)
	}
}

func TestSyncRejectsDuplicateCopyAndUnknownMode(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Instructions")
	writeInstruction(t, source, "git.md", "Git", "Use Git", "Body\n")
	runtime := filepath.Join(root, "AGENTS.md")
	loaded := load(t, source, runtime, "")
	if err := agent.SyncInstruction(loaded.Items[0], loaded.Items[0].Summaries[0], false); err != nil {
		t.Fatal(err)
	}
	loaded = load(t, source, runtime, "")
	summary := loaded.Items[0].Summaries[0]
	if err := agent.SyncInstruction(loaded.Items[0], summary, false); err == nil || !strings.Contains(err.Error(), "already registered") {
		t.Fatalf("duplicate SyncInstruction() error = %v", err)
	}
	target := loaded.Items[0]
	target.Mode = agent.SyncMode("Unknown")
	summary.Registration = agent.Available
	if err := agent.SyncInstruction(target, summary, false); err == nil || !strings.Contains(err.Error(), "unsupported") {
		t.Fatalf("unknown mode SyncInstruction() error = %v", err)
	}
}

func load(t *testing.T, source, runtime, cursor string) agent.Collection {
	t.Helper()
	var agents, cursorRules []config.NamedPath
	if runtime != "" {
		agents = []config.NamedPath{{Name: "Codex", Path: runtime}}
	}
	if cursor != "" {
		cursorRules = []config.NamedPath{{Name: "Cursor", Path: cursor}}
	}
	loaded, err := agent.Load(source, agents, cursorRules)
	if err != nil {
		t.Fatalf("Load() error = %v", err)
	}
	return loaded
}

func writeInstruction(t *testing.T, directory, filename, title, description, body string) string {
	t.Helper()
	if err := os.MkdirAll(directory, 0o755); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(directory, filename)
	writeInstructionFile(t, path, title, description, body)
	return path
}

func writeInstructionFile(t *testing.T, path, title, description, body string) {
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

func headings(summaries []agent.InstructionSummary) []string {
	values := make([]string, len(summaries))
	for index, summary := range summaries {
		values[index] = summary.Heading
	}
	return values
}

func summaryByFilename(t *testing.T, summaries []agent.InstructionSummary, filename string) agent.InstructionSummary {
	t.Helper()
	for _, summary := range summaries {
		if summary.Filename == filename {
			return summary
		}
	}
	t.Fatalf("summary %s not found", filename)
	return agent.InstructionSummary{}
}

func errorsFor(summaries []agent.InstructionSummary, filename string) string {
	for _, summary := range summaries {
		if summary.Filename == filename {
			return strings.Join(summary.ValidationErrors, "; ")
		}
	}
	return ""
}
