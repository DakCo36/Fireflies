package skills_test

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/skills"
)

func TestCollectUsesDirectoryNameAndValidatesFrontmatterName(t *testing.T) {
	root := t.TempDir()
	writeSkill(t, root, "team/deploy", "deploy", "deploy")
	writeSkill(t, root, "review", "other", "review")

	collected, err := skills.Collect(root)
	if err != nil {
		t.Fatalf("Collect() error = %v", err)
	}
	if !collected.Exists || len(collected.Skills) != 2 {
		t.Fatalf("Collect() = %#v", collected)
	}
	if collected.Skills[0].Name != "deploy" || collected.Skills[0].Folder != filepath.FromSlash("team/deploy") {
		t.Fatalf("deploy skill = %#v", collected.Skills[0])
	}
	if collected.Skills[1].Name != "review" || !strings.Contains(collected.Skills[1].ValidationError, "must match directory") {
		t.Fatalf("review skill = %#v", collected.Skills[1])
	}
}

func TestManagerCreatesEditableSourceSkillTemplate(t *testing.T) {
	root := t.TempDir()
	manager, err := skills.LoadManager(
		[]config.NamedPath{{Name: "personal", Path: root}},
		nil,
	)
	if err != nil {
		t.Fatal(err)
	}
	path, err := manager.CreateSourceSkill("personal", "code-review")
	if err != nil {
		t.Fatalf("CreateSourceSkill() error = %v", err)
	}
	content, err := os.ReadFile(filepath.Join(path, "SKILL.md"))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(content), "name: code-review") || !strings.Contains(string(content), "description:") {
		t.Fatalf("template = %q", content)
	}
	if row := manager.SourceRows()[0]; !strings.Contains(row.ValidationError, "description is required") {
		t.Fatalf("created template validation = %#v", row)
	}
}

func TestManagerRenamesSourceSkillDirectoryAndFrontmatter(t *testing.T) {
	root := t.TempDir()
	writeSkill(t, root, "old-name", "old-name", "body")
	manager, err := skills.LoadManager(
		[]config.NamedPath{{Name: "personal", Path: root}},
		nil,
	)
	if err != nil {
		t.Fatal(err)
	}
	path, err := manager.RenameSourceSkill(manager.SourceRows()[0], "new-name")
	if err != nil {
		t.Fatalf("RenameSourceSkill() error = %v", err)
	}
	if _, err := os.Stat(filepath.Join(root, "old-name")); !os.IsNotExist(err) {
		t.Fatalf("old directory still exists: %v", err)
	}
	content, err := os.ReadFile(filepath.Join(path, "SKILL.md"))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(content), "name: new-name") {
		t.Fatalf("frontmatter = %q", content)
	}
	body, err := os.ReadFile(filepath.Join(path, "body.txt"))
	if err != nil || string(body) != "body" {
		t.Fatalf("bundle body = %q, error = %v", body, err)
	}
}

func TestManagerDeletesSourceSkillBundle(t *testing.T) {
	root := t.TempDir()
	writeSkill(t, root, "delete-me", "delete-me", "body")
	manager, err := skills.LoadManager(
		[]config.NamedPath{{Name: "personal", Path: root}},
		nil,
	)
	if err != nil {
		t.Fatal(err)
	}
	row := manager.SourceRows()[0]
	if err := manager.DeleteSourceSkill(row); err != nil {
		t.Fatalf("DeleteSourceSkill() error = %v", err)
	}
	if _, err := os.Stat(row.SourcePath); !os.IsNotExist(err) {
		t.Fatalf("source bundle still exists: %v", err)
	}
}

func TestCollectMarksDuplicateNamesWithinSourceInvalid(t *testing.T) {
	root := t.TempDir()
	writeSkill(t, root, "one/deploy", "deploy", "one")
	writeSkill(t, root, "two/deploy", "deploy", "two")

	collected, err := skills.Collect(root)
	if err != nil {
		t.Fatal(err)
	}
	for _, skill := range collected.Skills {
		if !strings.Contains(skill.ValidationError, "duplicate skill name") {
			t.Fatalf("skill = %#v", skill)
		}
	}
}

func TestRowsNamespaceSourcesAndAllowDifferentProvidersPerTarget(t *testing.T) {
	root := t.TempDir()
	first := filepath.Join(root, "first")
	second := filepath.Join(root, "second")
	claude := filepath.Join(root, "claude")
	codex := filepath.Join(root, "codex")
	writeSkill(t, first, "deploy", "deploy", "first")
	writeSkill(t, second, "deploy", "deploy", "second")
	writeSkill(t, claude, "deploy", "deploy", "first")
	writeSkill(t, codex, "deploy", "deploy", "second")

	manager, err := skills.LoadManager(
		[]config.NamedPath{{Name: "mattpocock", Path: first}, {Name: "hello", Path: second}},
		[]config.NamedPath{{Name: "Claude", Path: claude}, {Name: "Codex", Path: codex}},
	)
	if err != nil {
		t.Fatal(err)
	}
	headers, rows, err := manager.Rows()
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(headers, []string{"Skill", "Claude", "Codex"}) {
		t.Fatalf("headers = %v", headers)
	}
	want := [][]string{
		{"hello:deploy", "overwrite", "synced"},
		{"mattpocock:deploy", "synced", "overwrite"},
	}
	got := make([][]string, len(rows))
	for index := range rows {
		got[index] = rows[index].Cells
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("rows = %v, want %v", got, want)
	}
}

func TestRowsIncludeRuntimeOnlySkillsAsExtra(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	runtime := filepath.Join(root, "runtime")
	writeSkill(t, source, "known", "known", "known")
	writeSkill(t, runtime, "manual", "manual", "manual")

	manager, err := skills.LoadManager(
		[]config.NamedPath{{Name: "personal", Path: source}},
		[]config.NamedPath{{Name: "Codex", Path: runtime}},
	)
	if err != nil {
		t.Fatal(err)
	}
	_, rows, err := manager.Rows()
	if err != nil {
		t.Fatal(err)
	}
	if got := rows[len(rows)-1].Cells; !reflect.DeepEqual(got, []string{"manual", "extra"}) {
		t.Fatalf("extra row = %v", got)
	}
}

func TestRowsForTargetHideExtraSkillsFromOtherAgents(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	claude := filepath.Join(root, "claude")
	codex := filepath.Join(root, "codex")
	writeSkill(t, source, "known", "known", "known")
	writeSkill(t, claude, "manual", "manual", "manual")

	manager, err := skills.LoadManager(
		[]config.NamedPath{{Name: "personal", Path: source}},
		[]config.NamedPath{{Name: "Claude", Path: claude}, {Name: "Codex", Path: codex}},
	)
	if err != nil {
		t.Fatal(err)
	}

	codexRows, err := manager.RowsForTarget("Codex")
	if err != nil {
		t.Fatal(err)
	}
	for _, row := range codexRows {
		if row.Skill == "manual" || row.Cells[1] == "-" {
			t.Fatalf("Codex rows include another Agent's Extra Skill: %#v", codexRows)
		}
	}

	claudeRows, err := manager.RowsForTarget("Claude")
	if err != nil {
		t.Fatal(err)
	}
	foundExtra := false
	for _, row := range claudeRows {
		if row.Skill == "manual" && row.Cells[1] == "extra" {
			foundExtra = true
		}
	}
	if !foundExtra {
		t.Fatalf("Claude rows do not include its Extra Skill: %#v", claudeRows)
	}
}

func TestManagerCopiesOverwritesAndDeletesTargetSkill(t *testing.T) {
	root := t.TempDir()
	first := filepath.Join(root, "first")
	second := filepath.Join(root, "second")
	runtime := filepath.Join(root, "runtime")
	writeSkill(t, first, "deploy", "deploy", "first")
	writeSkill(t, second, "deploy", "deploy", "second")

	manager, err := skills.LoadManager(
		[]config.NamedPath{{Name: "first", Path: first}, {Name: "second", Path: second}},
		[]config.NamedPath{{Name: "Codex", Path: runtime}},
	)
	if err != nil {
		t.Fatal(err)
	}
	_, rows, _ := manager.Rows()
	if _, err := manager.Copy(rows[0], "Codex", false); err != nil {
		t.Fatalf("Copy() error = %v", err)
	}
	_, rows, _ = manager.Rows()
	if _, err := manager.Copy(rows[1], "Codex", true); err != nil {
		t.Fatalf("overwrite Copy() error = %v", err)
	}
	content, err := os.ReadFile(filepath.Join(runtime, "deploy", "body.txt"))
	if err != nil || string(content) != "second" {
		t.Fatalf("runtime content = %q, error = %v", content, err)
	}
	_, rows, _ = manager.Rows()
	if _, err := manager.Delete(rows[1], "Codex"); err != nil {
		t.Fatalf("Delete() error = %v", err)
	}
}

func TestManagerRejectsInvalidSkillCopy(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	writeSkill(t, source, "deploy", "wrong", "body")
	manager, err := skills.LoadManager(
		[]config.NamedPath{{Name: "source", Path: source}},
		[]config.NamedPath{{Name: "Codex", Path: filepath.Join(root, "runtime")}},
	)
	if err != nil {
		t.Fatal(err)
	}
	_, rows, _ := manager.Rows()
	if _, err := manager.Copy(rows[0], "Codex", false); err == nil {
		t.Fatal("Copy() accepted invalid skill")
	}
}

func TestDirectoriesEqualComparesRelativePathsAndContents(t *testing.T) {
	root := t.TempDir()
	left := filepath.Join(root, "left")
	right := filepath.Join(root, "right")
	writeSkill(t, left, "deploy", "deploy", "same")
	writeSkill(t, right, "deploy", "deploy", "same")
	equal, err := skills.DirectoriesEqual(filepath.Join(left, "deploy"), filepath.Join(right, "deploy"))
	if err != nil || !equal {
		t.Fatalf("DirectoriesEqual() = %v, %v", equal, err)
	}
	if err := os.WriteFile(filepath.Join(right, "deploy", "body.txt"), []byte("different"), 0o644); err != nil {
		t.Fatal(err)
	}
	equal, err = skills.DirectoriesEqual(filepath.Join(left, "deploy"), filepath.Join(right, "deploy"))
	if err != nil || equal {
		t.Fatalf("DirectoriesEqual() = %v, %v", equal, err)
	}
}

func writeSkill(t *testing.T, root, relative, name, body string) {
	t.Helper()
	directory := filepath.Join(root, filepath.FromSlash(relative))
	if err := os.MkdirAll(directory, 0o755); err != nil {
		t.Fatal(err)
	}
	content := "---\nname: " + name + "\ndescription: test\n---\n"
	if err := os.WriteFile(filepath.Join(directory, "SKILL.md"), []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(directory, "body.txt"), []byte(body), 0o644); err != nil {
		t.Fatal(err)
	}
}
