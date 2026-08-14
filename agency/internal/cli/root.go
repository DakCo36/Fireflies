package cli

import (
	"errors"
	"fmt"
	"io"
	"os"

	"github.com/spf13/cobra"

	"gitlab.com/wonjaek36/fireflies/agency/internal/app"
	"gitlab.com/wonjaek36/fireflies/agency/internal/config"
	"gitlab.com/wonjaek36/fireflies/agency/internal/report"
)

const version = "0.0.1"

type StartTUI func(*app.Agency) error

type options struct {
	home               string
	source             string
	upstreamSources    []string
	noUpstream         bool
	agentsSource       string
	targets            []string
	agentsTargets      []string
	cursorRulesTargets []string
	includeCodexSystem bool
	frontmatterName    bool
	json               bool
	list               bool
	markdown           bool
	showPaths          bool
	tui                bool
	version            bool
}

type exitError struct {
	code   int
	silent bool
	err    error
}

func (err *exitError) Error() string {
	if err.err == nil {
		return ""
	}
	return err.err.Error()
}

func (err *exitError) Unwrap() error {
	return err.err
}

func Execute(args []string, stdout, stderr io.Writer, startTUI StartTUI) int {
	command := newRootCommand(stdout, startTUI)
	command.SetArgs(args)
	command.SetOut(stdout)
	command.SetErr(stderr)
	if err := command.Execute(); err != nil {
		var coded *exitError
		if errors.As(err, &coded) {
			if !coded.silent {
				fmt.Fprintf(stderr, "Error: %v\n", coded.err)
			}
			return coded.code
		}
		fmt.Fprintf(stderr, "Error: %v\n", err)
		return 1
	}
	return 0
}

func newRootCommand(stdout io.Writer, startTUI StartTUI) *cobra.Command {
	var values options
	command := &cobra.Command{
		Use:           "agency",
		Short:         "Agency manages shared agent instructions and skill runtime directories.",
		SilenceErrors: true,
		SilenceUsage:  true,
		Args:          cobra.NoArgs,
		RunE: func(_ *cobra.Command, _ []string) error {
			if values.version {
				_, err := fmt.Fprintf(stdout, "agency %s\n", version)
				return err
			}
			return run(values, stdout, startTUI)
		},
	}
	command.SetHelpFunc(func(command *cobra.Command, _ []string) {
		_, _ = io.WriteString(command.OutOrStdout(), helpText())
	})
	flags := command.Flags()
	flags.StringVar(&values.home, "home", "", "Agency home containing Skills, Instructions, and Upstream. Defaults to $AGENCY_HOME.")
	flags.StringVar(&values.source, "source", "", "Source skills directory. Defaults to HOME/Skills.")
	flags.StringArrayVar(&values.upstreamSources, "upstream-source", nil, "Upstream skill source in NAME=PATH format. Can be repeated.")
	flags.BoolVar(&values.noUpstream, "no-upstream", false, "Disable upstream skill sources.")
	flags.StringVar(&values.agentsSource, "agents-source", "", "Instruction source directory. Defaults to HOME/Instructions.")
	flags.StringArrayVar(&values.targets, "target", nil, "Runtime target in NAME=PATH format. Can be repeated.")
	flags.StringArrayVar(&values.agentsTargets, "agents-target", nil, "Agent Instruction path in NAME=PATH format. Can be repeated.")
	flags.StringArrayVar(&values.cursorRulesTargets, "cursor-rules-target", nil, "Cursor rules directory in NAME=PATH format. Can be repeated.")
	flags.BoolVar(&values.includeCodexSystem, "include-codex-system", false, "Include ~/.codex/skills/.system as a separate target.")
	flags.BoolVar(&values.frontmatterName, "frontmatter-name", false, "Compare using the frontmatter name instead of the directory name.")
	flags.BoolVar(&values.json, "json", false, "Print JSON instead of text.")
	flags.BoolVar(&values.list, "list", false, "Print the target-by-target list format.")
	flags.BoolVar(&values.markdown, "markdown", false, "Print a Markdown table instead of an ASCII table.")
	flags.BoolVar(&values.showPaths, "show-paths", false, "Show relative skill paths next to names.")
	flags.BoolVar(&values.tui, "tui", false, "Open an interactive TUI. This is the default without output flags.")
	flags.BoolVarP(&values.version, "version", "V", false, "Print version")
	return command
}

func helpText() string {
	return fmt.Sprintf(`Agency manages shared agent instructions and skill runtime directories.

Usage: agency [OPTIONS]

Options:
      --home <HOME>
          Agency home containing Skills, Instructions, and Upstream. Defaults to $AGENCY_HOME. [env: AGENCY_HOME=%s]
      --source <SOURCE>
          Source skills directory. Defaults to HOME/Skills.
      --upstream-source <UPSTREAM_SOURCE>
          Upstream skill source in NAME=PATH format. Can be repeated.
      --no-upstream
          Disable upstream skill sources.
      --agents-source <AGENTS_SOURCE>
          Instruction source directory. Defaults to HOME/Instructions.
      --target <TARGET>
          Runtime target in NAME=PATH format. Can be repeated.
      --agents-target <AGENTS_TARGET>
          Agent Instruction path in NAME=PATH format. Can be repeated.
      --cursor-rules-target <CURSOR_RULES_TARGET>
          Cursor rules directory in NAME=PATH format. Can be repeated.
      --include-codex-system
          Include ~/.codex/skills/.system as a separate target.
      --frontmatter-name
          Compare using the frontmatter name instead of the directory name.
      --json
          Print JSON instead of text.
      --list
          Print the target-by-target list format.
      --markdown
          Print a Markdown table instead of an ASCII table.
      --show-paths
          Show relative skill paths next to names.
      --tui
          Open an interactive TUI. This is the default without output flags.
  -h, --help
          Print help
  -V, --version
          Print version
`, os.Getenv("AGENCY_HOME"))
}

func run(values options, stdout io.Writer, startTUI StartTUI) error {
	upstreamSources, err := parseNamedPaths(values.upstreamSources)
	if err != nil {
		return err
	}
	targets, err := parseNamedPaths(values.targets)
	if err != nil {
		return err
	}
	agents, err := parseNamedPaths(values.agentsTargets)
	if err != nil {
		return err
	}
	cursorRulesTargets, err := parseNamedPaths(values.cursorRulesTargets)
	if err != nil {
		return err
	}
	configuration, err := config.Resolve(config.Options{
		Home:                 values.home,
		SkillSource:          values.source,
		UpstreamSkillSources: upstreamSources,
		NoUpstream:           values.noUpstream,
		InstructionSource:    values.agentsSource,
		SkillTargets:         targets,
		Agents:               agents,
		CursorRulesTargets:   cursorRulesTargets,
		IncludeCodexSystem:   values.includeCodexSystem,
		UseFrontmatterName:   values.frontmatterName,
	})
	if err != nil {
		return err
	}
	agency, err := app.Load(configuration)
	if err != nil {
		return err
	}

	useTUI := values.tui || !(values.json || values.list || values.markdown)
	if useTUI {
		if startTUI == nil {
			return errors.New("TUI is not configured")
		}
		return startTUI(agency)
	}

	var output string
	if values.json {
		output, err = report.JSON(agency.Report)
	} else if values.list {
		output = report.List(agency.Report, agency.Skills.Source(), agency.Skills.Targets(), values.showPaths)
	} else {
		headers, rows, rowErr := agency.Skills.LocalRows()
		if rowErr != nil {
			return rowErr
		}
		output = report.Markdown(headers, rows)
	}
	if err != nil {
		return err
	}
	if _, err := io.WriteString(stdout, output); err != nil {
		return err
	}
	if !agency.Skills.Source().Exists {
		return &exitError{code: 2, silent: true}
	}
	return nil
}

func parseNamedPaths(values []string) ([]config.NamedPath, error) {
	paths := make([]config.NamedPath, 0, len(values))
	for _, value := range values {
		path, err := config.ParseNamedPath(value)
		if err != nil {
			return nil, err
		}
		paths = append(paths, path)
	}
	return paths, nil
}
