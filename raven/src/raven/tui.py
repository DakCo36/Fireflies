"""TUI entry point for Raven."""

import argparse
import sys
from collections.abc import Sequence

from raven import __version__
from raven.config import ConfigError, load_config

EXIT_SUCCESS = 0
EXIT_FAILURE = 1


def build_parser() -> argparse.ArgumentParser:
    """Create the argument parser for launching the Raven TUI."""
    parser = argparse.ArgumentParser(
        prog="raven",
        description="Multi-source news TUI reader.",
    )
    parser.add_argument(
        "--config",
        default=None,
        help="Path to the YAML configuration file (default: ~/.config/raven/config.yaml).",
    )
    parser.add_argument(
        "--version",
        action="version",
        version=f"%(prog)s {__version__}",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    """Load configuration and launch the Raven TUI, returning the process exit code."""
    parser = build_parser()
    args = parser.parse_args(argv)

    try:
        config = load_config(args.config)
    except ConfigError as exc:
        print(f"raven: {exc}", file=sys.stderr)
        return EXIT_FAILURE

    enabled_source = ", ".join(source.name for source in config.enabled_sources) or "(none)"
    print(f"raven {__version__}: loaded {len(config.sources)} source(s); enabled: {enabled_source}")
    return EXIT_SUCCESS


if __name__ == "__main__":
    raise SystemExit(main())
