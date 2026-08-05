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

func TestCollectFindsNestedSkillsAndKeepsDuplicatePaths(t *testing.T) {
	root := filepath.Join("..", "..", "testdata", "parity", "home", "Skills")

	collected, err := skills.Collect(root, false)
	if err != nil {
		t.Fatalf("Collect() error = %v", err)
	}

	if !collected.Exists || len(collected.Skills) != 4 {
		t.Fatalf("Collect() = %#v", collected)
	}
	if collected.Skills["shared"] != filepath.FromSlash("one/shared") {
		t.Fatalf("shared path = %q", collected.Skills["shared"])
	}
	wantDuplicates := []string{"one/shared", "two/shared"}
	if !reflect.DeepEqual(collected.Duplicates["shared"], wantDuplicates) {
		t.Fatalf("shared duplicates = %v, want %v", collected.Duplicates["shared"], wantDuplicates)
	}
}

func TestCollectUsesFrontmatterNameWhenEnabled(t *testing.T) {
	root := t.TempDir()
	skillDirectory := filepath.Join(root, "folder-name")
	if err := os.MkdirAll(skillDirectory, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(skillDirectory, "SKILL.md"), []byte("---\nname: canonical-name\n---\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	collected, err := skills.Collect(root, true)
	if err != nil {
		t.Fatalf("Collect() error = %v", err)
	}

	if collected.Skills["canonical-name"] != "folder-name" {
		t.Fatalf("Skills = %v", collected.Skills)
	}
}

func TestCollectSupportsLargeFrontmatter(t *testing.T) {
	root := t.TempDir()
	skillDirectory := filepath.Join(root, "large")
	if err := os.MkdirAll(skillDirectory, 0o755); err != nil {
		t.Fatal(err)
	}
	content := "---\ndescription: " + strings.Repeat("x", 70_000) + "\nname: canonical-name\n---\n"
	writeSkillFile(t, filepath.Join(skillDirectory, "SKILL.md"), content)

	collected, err := skills.Collect(root, true)
	if err != nil {
		t.Fatalf("Collect() error = %v", err)
	}
	if collected.Skills["canonical-name"] != "large" {
		t.Fatalf("Skills = %v", collected.Skills)
	}
}

func TestDirectoriesEqualComparesRelativePathsAndContents(t *testing.T) {
	parityRoot := filepath.Join("..", "..", "testdata", "parity")

	equal, err := skills.DirectoriesEqual(
		filepath.Join(parityRoot, "home", "Skills", "alpha"),
		filepath.Join(parityRoot, "runtime", "alpha"),
	)
	if err != nil {
		t.Fatalf("DirectoriesEqual() error = %v", err)
	}
	if !equal {
		t.Fatal("matching skill directories reported different")
	}

	equal, err = skills.DirectoriesEqual(
		filepath.Join(parityRoot, "home", "Skills", "team", "bravo"),
		filepath.Join(parityRoot, "runtime", "bravo"),
	)
	if err != nil {
		t.Fatalf("DirectoriesEqual() error = %v", err)
	}
	if equal {
		t.Fatal("stale skill directories reported equal")
	}
}

func TestLocalRowsMatchRustParityFixture(t *testing.T) {
	parityRoot := filepath.Join("..", "..", "testdata", "parity")
	source, err := skills.Collect(filepath.Join(parityRoot, "home", "Skills"), false)
	if err != nil {
		t.Fatal(err)
	}
	runtime, err := skills.Collect(filepath.Join(parityRoot, "runtime"), false)
	if err != nil {
		t.Fatal(err)
	}

	headers, rows, err := skills.LocalRows(source, []skills.NamedSkillSet{{Name: "Runtime", Skills: runtime}})
	if err != nil {
		t.Fatalf("LocalRows() error = %v", err)
	}

	wantHeaders := []string{"Skill", "Folder", "Runtime"}
	if !reflect.DeepEqual(headers, wantHeaders) {
		t.Fatalf("headers = %v, want %v", headers, wantHeaders)
	}
	wantCells := [][]string{
		{"alpha", "alpha", "ok"},
		{"bravo", "team/bravo", "stale"},
		{"pipe|skill", "pipe|skill", "missing"},
		{"shared", "one/shared", "missing"},
		{"extra", "Runtime:extra", "extra"},
	}
	gotCells := make([][]string, len(rows))
	for index, row := range rows {
		gotCells[index] = row.Cells
	}
	if !reflect.DeepEqual(gotCells, wantCells) {
		t.Fatalf("row cells = %v, want %v", gotCells, wantCells)
	}
}

func TestCopyAndRemoveDirectoryPreserveFileTree(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	destination := filepath.Join(root, "target", "nested")
	if err := os.MkdirAll(filepath.Join(source, "references"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(source, "SKILL.md"), []byte("skill"), 0o640); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(source, "references", "example.md"), []byte("example"), 0o644); err != nil {
		t.Fatal(err)
	}

	if err := skills.CopyDirectory(source, destination); err != nil {
		t.Fatalf("CopyDirectory() error = %v", err)
	}
	equal, err := skills.DirectoriesEqual(source, destination)
	if err != nil || !equal {
		t.Fatalf("copied directories equal = %v, error = %v", equal, err)
	}
	info, err := os.Stat(filepath.Join(destination, "SKILL.md"))
	if err != nil {
		t.Fatal(err)
	}
	if info.Mode().Perm() != 0o640 {
		t.Fatalf("copied mode = %o, want 640", info.Mode().Perm())
	}

	if err := skills.RemovePath(destination); err != nil {
		t.Fatalf("RemovePath() error = %v", err)
	}
	if _, err := os.Stat(destination); !os.IsNotExist(err) {
		t.Fatalf("destination still exists: %v", err)
	}
}

func TestManagerCopiesAndDeletesTargetSkill(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Skills")
	runtime := filepath.Join(root, "runtime")
	skillDirectory := filepath.Join(source, "example")
	if err := os.MkdirAll(skillDirectory, 0o755); err != nil {
		t.Fatal(err)
	}
	writeSkillFile(t, filepath.Join(skillDirectory, "SKILL.md"), "first")

	manager, err := skills.LoadManager(
		source,
		nil,
		[]config.NamedPath{{Name: "Runtime", Path: runtime}},
		false,
	)
	if err != nil {
		t.Fatalf("LoadManager() error = %v", err)
	}
	_, rows, err := manager.LocalRows()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := manager.Copy(rows[0], "Runtime", false); err != nil {
		t.Fatalf("Copy() error = %v", err)
	}
	content, err := os.ReadFile(filepath.Join(runtime, "example", "SKILL.md"))
	if err != nil || string(content) != "first" {
		t.Fatalf("copied content = %q, error = %v", content, err)
	}

	_, rows, err = manager.LocalRows()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := manager.Delete(rows[0], "Runtime"); err != nil {
		t.Fatalf("Delete() error = %v", err)
	}
	if _, err := os.Stat(filepath.Join(runtime, "example")); !os.IsNotExist(err) {
		t.Fatalf("runtime skill still exists: %v", err)
	}
}

func TestManagerRejectsFrontmatterNameThatEscapesTarget(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "Skills")
	skillDirectory := filepath.Join(source, "malicious")
	if err := os.MkdirAll(skillDirectory, 0o755); err != nil {
		t.Fatal(err)
	}
	writeSkillFile(t, filepath.Join(skillDirectory, "SKILL.md"), "---\nname: ../escape\n---\n")
	manager, err := skills.LoadManager(
		source,
		nil,
		[]config.NamedPath{{Name: "Runtime", Path: filepath.Join(root, "runtime")}},
		true,
	)
	if err != nil {
		t.Fatal(err)
	}
	_, rows, err := manager.LocalRows()
	if err != nil {
		t.Fatal(err)
	}

	if _, err := manager.Copy(rows[0], "Runtime", false); err == nil {
		t.Fatal("Copy() accepted escaping skill name")
	}
}

func TestManagerCopiesUpstreamSkillIntoMattPocockFolder(t *testing.T) {
	root := t.TempDir()
	local := filepath.Join(root, "Skills")
	upstream := filepath.Join(root, "upstream")
	if err := os.MkdirAll(filepath.Join(upstream, "example"), 0o755); err != nil {
		t.Fatal(err)
	}
	writeSkillFile(t, filepath.Join(upstream, "example", "SKILL.md"), "upstream")
	manager, err := skills.LoadManager(
		local,
		[]config.NamedPath{{Name: "Catalog", Path: upstream}},
		nil,
		false,
	)
	if err != nil {
		t.Fatal(err)
	}
	_, rows, err := manager.UpstreamRows()
	if err != nil {
		t.Fatal(err)
	}
	if rows[0].Cells[2] != "missing" {
		t.Fatalf("upstream status = %q", rows[0].Cells[2])
	}

	destination, err := manager.CopyUpstream(rows[0], false)
	if err != nil {
		t.Fatalf("CopyUpstream() error = %v", err)
	}
	want := filepath.Join(local, "matt-pocock", "example")
	if destination != want {
		t.Fatalf("destination = %q, want %q", destination, want)
	}
	_, rows, err = manager.UpstreamRows()
	if err != nil {
		t.Fatal(err)
	}
	if rows[0].Cells[2] != "ok" {
		t.Fatalf("upstream status after copy = %q", rows[0].Cells[2])
	}
	if got := manager.LocalUpstreamCopyPath("example"); got != want {
		t.Fatalf("LocalUpstreamCopyPath() = %q, want %q", got, want)
	}
	got, found := manager.UpstreamSkillPath("example")
	if !found || got != filepath.Join(upstream, "example") {
		t.Fatalf("UpstreamSkillPath() = %q, %v", got, found)
	}
}

func writeSkillFile(t *testing.T, path, content string) {
	t.Helper()
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}
