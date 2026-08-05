package tui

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

type editKind int

const (
	editEqual editKind = iota
	editDelete
	editInsert
)

type lineEdit struct {
	kind       editKind
	leftIndex  int
	rightIndex int
	text       string
}

func BuildDiffRows(left, right []string) []DiffRow {
	edits := myersEdits(left, right)
	rows := make([]DiffRow, 0, len(edits))
	for index := 0; index < len(edits); {
		if edits[index].kind == editEqual {
			edit := edits[index]
			rows = append(rows, DiffRow{
				LeftNumber:  edit.leftIndex + 1,
				Left:        edit.text,
				RightNumber: edit.rightIndex + 1,
				Right:       edit.text,
				Kind:        DiffEqual,
			})
			index++
			continue
		}

		end := index
		var deleted, inserted []lineEdit
		for end < len(edits) && edits[end].kind != editEqual {
			if edits[end].kind == editDelete {
				deleted = append(deleted, edits[end])
			} else {
				inserted = append(inserted, edits[end])
			}
			end++
		}
		for pair := 0; pair < max(len(deleted), len(inserted)); pair++ {
			row := DiffRow{}
			if pair < len(deleted) {
				row.LeftNumber = deleted[pair].leftIndex + 1
				row.Left = deleted[pair].text
				row.Kind = DiffDelete
			}
			if pair < len(inserted) {
				row.RightNumber = inserted[pair].rightIndex + 1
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

func myersEdits(left, right []string) []lineEdit {
	maximum := len(left) + len(right)
	frontier := map[int]int{1: 0}
	trace := make([]map[int]int, 0, maximum+1)

	for distance := 0; distance <= maximum; distance++ {
		trace = append(trace, cloneFrontier(frontier))
		for diagonal := -distance; diagonal <= distance; diagonal += 2 {
			x := 0
			if diagonal == -distance || (diagonal != distance && frontier[diagonal-1] < frontier[diagonal+1]) {
				x = frontier[diagonal+1]
			} else {
				x = frontier[diagonal-1] + 1
			}
			y := x - diagonal
			for x < len(left) && y < len(right) && left[x] == right[y] {
				x++
				y++
			}
			frontier[diagonal] = x
			if x >= len(left) && y >= len(right) {
				return backtrackMyers(trace, left, right)
			}
		}
	}
	return nil
}

func backtrackMyers(trace []map[int]int, left, right []string) []lineEdit {
	x, y := len(left), len(right)
	reversed := make([]lineEdit, 0, x+y)

	for distance := len(trace) - 1; distance > 0; distance-- {
		frontier := trace[distance]
		diagonal := x - y
		previousDiagonal := diagonal - 1
		if diagonal == -distance || (diagonal != distance && frontier[diagonal-1] < frontier[diagonal+1]) {
			previousDiagonal = diagonal + 1
		}
		previousX := frontier[previousDiagonal]
		previousY := previousX - previousDiagonal

		for x > previousX && y > previousY {
			x--
			y--
			reversed = append(reversed, lineEdit{kind: editEqual, leftIndex: x, rightIndex: y, text: left[x]})
		}
		if x == previousX {
			y--
			reversed = append(reversed, lineEdit{kind: editInsert, leftIndex: x, rightIndex: y, text: right[y]})
		} else {
			x--
			reversed = append(reversed, lineEdit{kind: editDelete, leftIndex: x, rightIndex: y, text: left[x]})
		}
	}
	for x > 0 && y > 0 {
		x--
		y--
		reversed = append(reversed, lineEdit{kind: editEqual, leftIndex: x, rightIndex: y, text: left[x]})
	}
	for x > 0 {
		x--
		reversed = append(reversed, lineEdit{kind: editDelete, leftIndex: x, rightIndex: 0, text: left[x]})
	}
	for y > 0 {
		y--
		reversed = append(reversed, lineEdit{kind: editInsert, leftIndex: 0, rightIndex: y, text: right[y]})
	}

	for first, last := 0, len(reversed)-1; first < last; first, last = first+1, last-1 {
		reversed[first], reversed[last] = reversed[last], reversed[first]
	}
	return reversed
}

func cloneFrontier(source map[int]int) map[int]int {
	clone := make(map[int]int, len(source))
	for diagonal, x := range source {
		clone[diagonal] = x
	}
	return clone
}
