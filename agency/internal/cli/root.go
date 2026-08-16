package cli

import (
	"errors"
	"fmt"
	"io"
	"os"

	"github.com/spf13/cobra"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/editor"
	"gitlab.com/wonjaek36/fireflies/agency/internal/usage"
)

const version = "0.0.1"

type StartTUI func(*app.Agency) error

type options struct {
	configPath string
	version    bool
}

func Execute(args []string, stdout, stderr io.Writer, startTUI StartTUI) int {
	return ExecuteWithInput(args, os.Stdin, stdout, stderr, startTUI)
}

func ExecuteWithInput(args []string, stdin io.Reader, stdout, stderr io.Writer, startTUI StartTUI) int {
	command := newRootCommand(stdin, stdout, startTUI)
	command.SetArgs(args)
	command.SetOut(stdout)
	command.SetErr(stderr)
	if err := command.Execute(); err != nil {
		fmt.Fprintf(stderr, "Error: %v\n", err)
		return 1
	}
	return 0
}

func newRootCommand(stdin io.Reader, stdout io.Writer, startTUI StartTUI) *cobra.Command {
	var values options
	command := &cobra.Command{
		Use:           "agency",
		Short:         "Agency manages agent rules and skills.",
		SilenceErrors: true,
		SilenceUsage:  true,
		Args:          cobra.NoArgs,
		RunE: func(_ *cobra.Command, _ []string) error {
			if values.version {
				_, err := fmt.Fprintf(stdout, "agency %s\n", version)
				return err
			}
			return run(values, startTUI)
		},
	}
	command.SetHelpFunc(func(command *cobra.Command, _ []string) {
		_, _ = io.WriteString(command.OutOrStdout(), helpText())
	})
	flags := command.Flags()
	flags.StringVar(&values.configPath, "config", "", "Configuration file. Defaults to $HOME/.agency.yaml.")
	flags.BoolVarP(&values.version, "version", "V", false, "Print version")
	command.AddCommand(newUsageCommand(stdin))
	return command
}

func newUsageCommand(stdin io.Reader) *cobra.Command {
	command := &cobra.Command{
		Use:    "usage",
		Hidden: true,
	}
	command.AddCommand(&cobra.Command{
		Use:       "collect <agent>",
		Args:      cobra.ExactArgs(1),
		ValidArgs: []string{"claude", "antigravity"},
		RunE: func(_ *cobra.Command, args []string) error {
			agentID := args[0]
			if agentID != "claude" && agentID != "antigravity" {
				return fmt.Errorf("unsupported statusline source %q", agentID)
			}
			path, err := usage.DefaultStatusLineCachePath(agentID)
			if err != nil {
				return err
			}
			return usage.CollectStatusLine(agentID, path, stdin)
		},
	})
	return command
}

func helpText() string {
	return `Agency manages agent rules and skills.

Usage: agency [OPTIONS]

Options:
      --config <CONFIG>
          Configuration file. Defaults to $HOME/.agency.yaml.
  -h, --help
          Print help
  -V, --version
          Print version
`
}

func run(values options, startTUI StartTUI) error {
	if err := editor.Require(); err != nil {
		return err
	}
	path := values.configPath
	if path == "" {
		var err error
		path, err = config.DefaultPath()
		if err != nil {
			return err
		}
	}
	configuration, err := config.Load(path)
	if err != nil {
		return err
	}
	agency, err := app.Load(configuration)
	if err != nil {
		return err
	}
	if startTUI == nil {
		return errors.New("TUI is not configured")
	}
	return startTUI(agency)
}
