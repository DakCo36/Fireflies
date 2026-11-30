"""Tests for the Raven SourceRegistry."""

from pathlib import Path

import pytest

from raven.config import SourceConfig
from raven.models import ArticleDetail, ArticleItem, ArticleQuery, SourceCapabilities
from raven.registry import SourceRegistry


class DummySource:
    """Minimal BaseSource implementation created by a registry factory."""

    def __init__(self, config: SourceConfig) -> None:
        self.name = config.name
        self.display_name = config.display_name
        self.capabilities = SourceCapabilities()

    async def list_items(self, query: ArticleQuery) -> list[ArticleItem]:
        return []

    async def fetch_detail(self, item: ArticleItem) -> ArticleDetail:
        return ArticleDetail(item=item, content="")


def _source_config(source_type: str = "geeknews") -> SourceConfig:
    return SourceConfig(
        name="geeknews",
        source_type=source_type,
        display_name="GeekNews",
        enabled=True,
        output_dir=Path("/tmp/raven"),
    )


def test_registry_registers_and_creates_sources() -> None:
    registry = SourceRegistry()
    registry.register("geeknews", DummySource)

    assert "geeknews" in registry
    assert registry.registered_types() == ("geeknews",)

    instance = registry.create(_source_config("geeknews"))
    assert instance.name == "geeknews"
    assert instance.display_name == "GeekNews"


def test_registry_rejects_blank_duplicate_and_unknown_types() -> None:
    registry = SourceRegistry()
    with pytest.raises(ValueError, match="must not be blank"):
        registry.register("  ", DummySource)

    registry.register("geeknews", DummySource)
    with pytest.raises(ValueError, match="already registered"):
        registry.register("geeknews", DummySource)

    with pytest.raises(KeyError, match="unsupported source type"):
        registry.create(_source_config("rss"))
