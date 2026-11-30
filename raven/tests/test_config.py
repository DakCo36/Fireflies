"""Tests for Raven YAML configuration loading and validation."""

from pathlib import Path

import pytest

from raven.config import ConfigError, default_config_path, load_config


def test_default_config_path_uses_home_directory(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("HOME", str(tmp_path))
    assert default_config_path() == tmp_path / ".config" / "raven" / "config.yaml"


def test_load_config_applies_defaults_and_resolves_paths(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("HOME", str(tmp_path))
    config_file = tmp_path / ".config" / "raven" / "config.yaml"
    config_file.parent.mkdir(parents=True)
    config_file.write_text(
        """
sources:
  - name: geeknews
    output_dir: News/Hacker News
  - name: blog-rss
    type: rss
    display_name: Tech Blog
    enabled: false
    output_dir: ~/News/RSS
    options:
      url: https://example.com/feed.xml
""",
        encoding="utf-8",
    )

    config = load_config()

    assert len(config.sources) == 2
    geeknews = config.get_source("geeknews")
    assert geeknews is not None
    assert geeknews.source_type == "geeknews"
    assert geeknews.display_name == "geeknews"
    assert geeknews.enabled is True
    assert geeknews.output_dir == tmp_path / "News" / "Hacker News"
    assert geeknews.options == {}

    blog = config.get_source("blog-rss")
    assert blog is not None
    assert blog.source_type == "rss"
    assert blog.display_name == "Tech Blog"
    assert blog.enabled is False
    assert blog.output_dir == tmp_path / "News" / "RSS"
    assert blog.options["url"] == "https://example.com/feed.xml"

    assert [source.name for source in config.enabled_sources] == ["geeknews"]
    assert config.get_source("missing") is None


def test_load_config_explicit_relative_path_uses_cwd(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    work_dir = tmp_path / "work"
    work_dir.mkdir()
    config_file = work_dir / "custom.yaml"
    config_file.write_text(
        """
sources:
  - name: geeknews
    output_dir: /tmp/raven-out
""",
        encoding="utf-8",
    )
    monkeypatch.chdir(work_dir)

    config = load_config("custom.yaml")

    assert len(config.sources) == 1
    assert config.sources[0].output_dir == Path("/tmp/raven-out")


def test_load_config_rejects_blank_and_missing_path(tmp_path: Path) -> None:
    with pytest.raises(ConfigError, match="must not be blank"):
        load_config("   ")

    with pytest.raises(ConfigError, match="load configuration"):
        load_config(tmp_path / "missing.yaml")


@pytest.mark.parametrize(
    ("yaml_text", "expected_error"),
    [
        ("", "configuration file is empty"),
        (":::invalid", "parse configuration"),
        ("sources: []\n---\nsources: []\n", "expected a single document"),
        ("- geeknews\n", "root must be a YAML mapping"),
        (
            "unknown: 1\nsources:\n  - name: geeknews\n    output_dir: out\n",
            "Extra inputs are not permitted",
        ),
        ("sources: []\n", "at least 1 item"),
        ("sources:\n  - geeknews\n", "valid dictionary"),
        (
            "sources:\n  - name: geeknews\n    output_dir: out\n    extra: 1\n",
            "Extra inputs are not permitted",
        ),
        ("sources:\n  - name: ''\n    output_dir: out\n", "String should match pattern"),
        (
            "sources:\n  - name: geeknews\n    type: 'bad type'\n    output_dir: out\n",
            "String should match pattern",
        ),
        (
            "sources:\n  - name: geeknews\n    display_name: '   '\n    output_dir: out\n",
            "display_name must not be blank",
        ),
        (
            "sources:\n  - name: geeknews\n    enabled: 'yes'\n    output_dir: out\n",
            "valid boolean",
        ),
        (
            "sources:\n  - name: geeknews\n    enabled: 1\n    output_dir: out\n",
            "valid boolean",
        ),
        ("sources:\n  - name: geeknews\n", "output_dir"),
        (
            "sources:\n  - name: geeknews\n    output_dir: '   '\n",
            "output_dir must not be blank",
        ),
        (
            "sources:\n  - name: geeknews\n    output_dir: out\n    options: [a, b]\n",
            "valid dictionary",
        ),
        (
            "sources:\n  - name: geeknews\n    output_dir: out\n"
            "  - name: geeknews\n    output_dir: out2\n",
            "duplicate source name",
        ),
    ],
)
def test_load_config_rejects_invalid_documents(
    tmp_path: Path, yaml_text: str, expected_error: str
) -> None:
    config_file = tmp_path / "raven.yaml"
    config_file.write_text(yaml_text, encoding="utf-8")

    with pytest.raises(ConfigError, match=expected_error):
        load_config(config_file)


def test_load_config_rejects_output_dir_pointing_to_regular_file(tmp_path: Path) -> None:
    existing_file = tmp_path / "not-a-dir"
    existing_file.write_text("hello", encoding="utf-8")
    config_file = tmp_path / "raven.yaml"
    config_file.write_text(
        f"sources:\n  - name: geeknews\n    output_dir: {existing_file}\n",
        encoding="utf-8",
    )

    with pytest.raises(ConfigError, match="not a directory"):
        load_config(config_file)
