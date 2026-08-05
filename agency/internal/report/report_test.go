package report_test

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/report"
	"gitlab.com/wonjaek36/fireflies/agency/internal/skills"
)

func TestJSONMatchesRustParityFixture(t *testing.T) {
	parityRoot, _, _, built := loadParityReport(t)
	got, err := report.JSON(built)
	if err != nil {
		t.Fatalf("JSON() error = %v", err)
	}
	wantBytes, err := os.ReadFile(filepath.Join(parityRoot, "golden", "report.json"))
	if err != nil {
		t.Fatal(err)
	}
	want := strings.ReplaceAll(string(wantBytes), "{{ROOT}}", filepath.ToSlash(parityRoot))
	if got != want {
		t.Fatalf("JSON output mismatch\n--- got ---\n%s--- want ---\n%s", got, want)
	}
}

func TestListMatchesRustParityFixture(t *testing.T) {
	parityRoot, source, targets, built := loadParityReport(t)

	for _, test := range []struct {
		name      string
		showPaths bool
		golden    string
	}{
		{name: "without paths", golden: "report-list.txt"},
		{name: "with paths", showPaths: true, golden: "report-list-paths.txt"},
	} {
		t.Run(test.name, func(t *testing.T) {
			got := report.List(built, source, targets, test.showPaths)
			wantBytes, err := os.ReadFile(filepath.Join(parityRoot, "golden", test.golden))
			if err != nil {
				t.Fatal(err)
			}
			want := strings.ReplaceAll(string(wantBytes), "{{ROOT}}", filepath.ToSlash(parityRoot))
			if got != want {
				t.Fatalf("List output mismatch\n--- got ---\n%s--- want ---\n%s", got, want)
			}
		})
	}
}

func TestMarkdownMatchesRustParityFixture(t *testing.T) {
	parityRoot, source, targets, _ := loadParityReport(t)
	headers, rows, err := skills.LocalRows(source, targets)
	if err != nil {
		t.Fatal(err)
	}

	got := report.Markdown(headers, rows)
	want, err := os.ReadFile(filepath.Join(parityRoot, "golden", "report.md"))
	if err != nil {
		t.Fatal(err)
	}
	if got != string(want) {
		t.Fatalf("Markdown output mismatch\n--- got ---\n%s--- want ---\n%s", got, want)
	}
}

func TestASCIIMatchesRustParityFixture(t *testing.T) {
	parityRoot, source, targets, _ := loadParityReport(t)
	headers, rows, err := skills.LocalRows(source, targets)
	if err != nil {
		t.Fatal(err)
	}
	want, err := os.ReadFile(filepath.Join(parityRoot, "golden", "report-table.txt"))
	if err != nil {
		t.Fatal(err)
	}
	if got := report.ASCII(headers, rows); got != string(want) {
		t.Fatalf("ASCII output mismatch\ngot:\n%s\nwant:\n%s", got, want)
	}
}

func loadParityReport(t *testing.T) (string, skills.SkillSet, []skills.NamedSkillSet, report.Report) {
	t.Helper()
	parityRoot, err := filepath.Abs(filepath.Join("..", "..", "testdata", "parity"))
	if err != nil {
		t.Fatal(err)
	}
	source, err := skills.Collect(filepath.Join(parityRoot, "home", "Skills"), false)
	if err != nil {
		t.Fatal(err)
	}
	runtime, err := skills.Collect(filepath.Join(parityRoot, "runtime"), false)
	if err != nil {
		t.Fatal(err)
	}
	targets := []skills.NamedSkillSet{{Name: "Runtime", Skills: runtime}}
	built, err := report.Build(source, targets)
	if err != nil {
		t.Fatalf("Build() error = %v", err)
	}
	return parityRoot, source, targets, built
}
