package main

import (
	"os"

	"gitlab.com/wonjaek36/fireflies/agency/internal/cli"
	"gitlab.com/wonjaek36/fireflies/agency/internal/tui"
)

func main() {
	os.Exit(cli.Execute(os.Args[1:], os.Stdout, os.Stderr, tui.Run))
}
