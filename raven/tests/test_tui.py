"""Tests for the Raven TUI entry point."""

from pathlib import Path

import pytest

from raven import __version__
from raven.tui import EXIT_FAILURE, EXIT_SUCCESS, main


def test_tui_loads_valid_config(tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
    config_file = tmp_path / "raven.yaml"
    config_file.write_text(
        """
sources:
  - name: geeknews
    output_dir: News/Hacker News
  - name: paused-rss
    type: rss
    enabled: false
    output_dir: News/RSS
""",
        encoding="utf-8",
    )

    exit_code = main(["--config", str(config_file)])
    captured = capsys.readouterr()

    assert exit_code == EXIT_SUCCESS
    assert "loaded 2 source(s)" in captured.out
    assert "enabled: geeknews" in captured.out
    assert captured.err == ""


def test_tui_returns_failure_on_config_error(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    exit_code = main(["--config", str(tmp_path / "missing.yaml")])
    captured = capsys.readouterr()

    assert exit_code == EXIT_FAILURE
    assert "raven:" in captured.err


def test_tui_prints_version(capsys: pytest.CaptureFixture[str]) -> None:
    with pytest.raises(SystemExit) as exc_info:
        main(["--version"])

    assert exc_info.value.code == 0
    assert capsys.readouterr().out.strip() == f"raven {__version__}"
