package tui_test

import (
	"reflect"
	"strings"
	"testing"

	"gitlab.com/wonjaek36/fireflies/agency/internal/tui"
)

func TestBuildDiffRowsAlignsMyersReplacement(t *testing.T) {
	rows := tui.BuildDiffRows(
		[]string{"same", "old"},
		[]string{"same", "new"},
	)

	want := []tui.DiffRow{
		{LeftNumber: 1, Left: "same", RightNumber: 1, Right: "same", Kind: tui.DiffEqual},
		{LeftNumber: 2, Left: "old", RightNumber: 2, Right: "new", Kind: tui.DiffChange},
	}
	if !reflect.DeepEqual(rows, want) {
		t.Fatalf("BuildDiffRows() = %#v, want %#v", rows, want)
	}
}

func TestBuildDiffRowsAlignsUnevenInsertAndDelete(t *testing.T) {
	rows := tui.BuildDiffRows(
		[]string{"keep", "delete-one", "delete-two", "tail"},
		[]string{"keep", "insert", "tail", "added"},
	)
	want := []tui.DiffRow{
		{LeftNumber: 1, Left: "keep", RightNumber: 1, Right: "keep", Kind: tui.DiffEqual},
		{LeftNumber: 2, Left: "delete-one", RightNumber: 2, Right: "insert", Kind: tui.DiffChange},
		{LeftNumber: 3, Left: "delete-two", Kind: tui.DiffDelete},
		{LeftNumber: 4, Left: "tail", RightNumber: 3, Right: "tail", Kind: tui.DiffEqual},
		{RightNumber: 4, Right: "added", Kind: tui.DiffInsert},
	}
	if !reflect.DeepEqual(rows, want) {
		t.Fatalf("BuildDiffRows() = %#v, want %#v", rows, want)
	}
}

func TestBuildDiffRowsPreservesBlankLines(t *testing.T) {
	rows := tui.BuildDiffRows(
		[]string{"keep", "", "old"},
		[]string{"keep", "", "new"},
	)
	want := []tui.DiffRow{
		{LeftNumber: 1, Left: "keep", RightNumber: 1, Right: "keep", Kind: tui.DiffEqual},
		{LeftNumber: 2, RightNumber: 2, Kind: tui.DiffEqual},
		{LeftNumber: 3, Left: "old", RightNumber: 3, Right: "new", Kind: tui.DiffChange},
	}
	if !reflect.DeepEqual(rows, want) {
		t.Fatalf("BuildDiffRows() = %#v, want %#v", rows, want)
	}
}

func TestRenderUnifiedDiffProducesDiffDocument(t *testing.T) {
	diff := tui.RenderUnifiedDiff(
		"Agent",
		"Home",
		[]string{"same", "old"},
		[]string{"same", "new"},
	)

	for _, expected := range []string{
		"--- Agent",
		"+++ Home",
		"@@ -1,2 +1,2 @@",
		" same",
		"-old",
		"+new",
	} {
		if !strings.Contains(diff, expected) {
			t.Fatalf("unified diff missing %q:\n%s", expected, diff)
		}
	}
}
