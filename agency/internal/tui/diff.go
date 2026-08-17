package tui

import (
	"fmt"
	"strings"

	"github.com/sergi/go-diff/diffmatchpatch"
)

type DiffKind int

const (
	DiffEqual DiffKind = iota
	DiffDelete
	DiffInsert
	DiffChange
)

type DiffRow struct {
	LeftNumber  int
	Left        string
	RightNumber int
	Right       string
	Kind        DiffKind
}

type numberedLine struct {
	number int
	text   string
}

func BuildDiffRows(left, right []string) []DiffRow {
	dmp := diffmatchpatch.New()
	leftRunes, rightRunes, _ := dmp.DiffLinesToRunes(joinDiffLines(left), joinDiffLines(right))
	diffs := dmp.DiffMainRunes(leftRunes, rightRunes, false)
	rows := make([]DiffRow, 0, max(len(left), len(right)))
	leftIndex, rightIndex := 0, 0
	for index := 0; index < len(diffs); {
		if diffs[index].Type == diffmatchpatch.DiffEqual {
			for range []rune(diffs[index].Text) {
				rows = append(rows, DiffRow{
					LeftNumber:  leftIndex + 1,
					Left:        left[leftIndex],
					RightNumber: rightIndex + 1,
					Right:       right[rightIndex],
					Kind:        DiffEqual,
				})
				leftIndex++
				rightIndex++
			}
			index++
			continue
		}

		end := index
		var deleted, inserted []numberedLine
		for end < len(diffs) && diffs[end].Type != diffmatchpatch.DiffEqual {
			for range []rune(diffs[end].Text) {
				switch diffs[end].Type {
				case diffmatchpatch.DiffDelete:
					deleted = append(deleted, numberedLine{number: leftIndex + 1, text: left[leftIndex]})
					leftIndex++
				case diffmatchpatch.DiffInsert:
					inserted = append(inserted, numberedLine{number: rightIndex + 1, text: right[rightIndex]})
					rightIndex++
				}
			}
			end++
		}
		for pair := 0; pair < max(len(deleted), len(inserted)); pair++ {
			row := DiffRow{}
			if pair < len(deleted) {
				row.LeftNumber = deleted[pair].number
				row.Left = deleted[pair].text
				row.Kind = DiffDelete
			}
			if pair < len(inserted) {
				row.RightNumber = inserted[pair].number
				row.Right = inserted[pair].text
				if row.Kind == DiffDelete {
					row.Kind = DiffChange
				} else {
					row.Kind = DiffInsert
				}
			}
			rows = append(rows, row)
		}
		index = end
	}
	return rows
}

func RenderUnifiedDiff(leftLabel, rightLabel string, left, right []string) string {
	lines := []string{
		"--- " + leftLabel,
		"+++ " + rightLabel,
		fmt.Sprintf("@@ -1,%d +1,%d @@", len(left), len(right)),
	}
	for _, row := range BuildDiffRows(left, right) {
		switch row.Kind {
		case DiffDelete:
			lines = append(lines, "-"+row.Left)
		case DiffInsert:
			lines = append(lines, "+"+row.Right)
		case DiffChange:
			lines = append(lines, "-"+row.Left, "+"+row.Right)
		default:
			lines = append(lines, " "+row.Left)
		}
	}
	return strings.Join(lines, "\n")
}

func joinDiffLines(lines []string) string {
	if len(lines) == 0 {
		return ""
	}
	return strings.Join(lines, "\n") + "\n"
}
