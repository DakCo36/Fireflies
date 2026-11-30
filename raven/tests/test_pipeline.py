"""Tests for the Source -> Formatter -> Writer collection pipeline."""

import asyncio
from datetime import UTC, date, datetime
from pathlib import Path

import pytest

from raven.models import (
    ArticleDetail,
    ArticleItem,
    ArticleQuery,
    FormattedArticle,
    SourceCapabilities,
    WriteResult,
)
from raven.pipeline import CollectPipeline


class FakeSource:
    """In-memory BaseSource double for pipeline tests."""

    def __init__(
        self,
        items: list[ArticleItem],
        *,
        failing_ids: set[str] | None = None,
        list_error: Exception | None = None,
    ) -> None:
        self.name = "fake"
        self.display_name = "Fake Source"
        self.capabilities = SourceCapabilities(date_navigation=True, has_discussion_url=True)
        self._items = items
        self._failing_ids = failing_ids or set()
        self._list_error = list_error
        self.fetched_ids: list[str] = []

    async def list_items(self, query: ArticleQuery) -> list[ArticleItem]:
        if self._list_error is not None:
            raise self._list_error
        return list(self._items)

    async def fetch_detail(self, item: ArticleItem) -> ArticleDetail:
        self.fetched_ids.append(item.id)
        if item.id in self._failing_ids:
            raise RuntimeError(f"failed fetching {item.id}")
        return ArticleDetail(
            item=item,
            content=f"Body for {item.title}",
            fetched_at=datetime(2026, 11, 30, 0, 0, tzinfo=UTC),
        )


class SimpleFormatter:
    """Minimal ArticleFormatter double for pipeline tests."""

    def format(self, detail: ArticleDetail) -> FormattedArticle:
        return FormattedArticle(
            filename=f"{detail.item.id}.md",
            content=f"# {detail.item.title}\n\n{detail.content}\n",
        )


class FileWriter:
    """Filesystem ArticleWriter double for pipeline tests."""

    def write(
        self,
        detail: ArticleDetail,
        formatted: FormattedArticle,
        output_dir: Path,
        *,
        force: bool = False,
    ) -> WriteResult:
        output_dir.mkdir(parents=True, exist_ok=True)
        target = output_dir / formatted.filename
        if target.exists() and not force:
            return WriteResult(path=target, written=False)
        target.write_text(formatted.content, encoding="utf-8")
        return WriteResult(path=target, written=True)


def _make_item(article_id: str) -> ArticleItem:
    return ArticleItem(
        id=article_id,
        source="fake",
        title=f"Article {article_id}",
        source_url=f"https://example.com/items/{article_id}",
        published_date=date(2026, 11, 30),
    )


def test_pipeline_collect_writes_new_and_skips_existing_unless_forced(tmp_path: Path) -> None:
    items = [_make_item("1"), _make_item("2")]
    source = FakeSource(items)
    pipeline = CollectPipeline(source=source, formatter=SimpleFormatter(), writer=FileWriter())

    first = asyncio.run(pipeline.collect(ArticleQuery(target_date=date(2026, 11, 30)), tmp_path))
    assert first.listed_count == 2
    assert first.written_count == 2
    assert first.skipped_count == 0
    assert first.has_errors is False
    assert (tmp_path / "1.md").read_text(encoding="utf-8") == "# Article 1\n\nBody for Article 1\n"

    second = asyncio.run(pipeline.collect(ArticleQuery(), tmp_path, force=False))
    assert second.written_count == 0
    assert second.skipped_count == 2

    forced = asyncio.run(pipeline.collect(ArticleQuery(), tmp_path, force=True))
    assert forced.written_count == 2
    assert forced.skipped_count == 0


def test_pipeline_collect_records_item_errors_without_aborting_batch(tmp_path: Path) -> None:
    items = [_make_item("1"), _make_item("2"), _make_item("3")]
    source = FakeSource(items, failing_ids={"2"})
    pipeline = CollectPipeline(source=source, formatter=SimpleFormatter(), writer=FileWriter())

    result = asyncio.run(pipeline.collect(ArticleQuery(), tmp_path))

    assert result.listed_count == 3
    assert result.written_count == 2
    assert result.error_count == 1
    assert result.has_errors is True
    assert result.errors[0].item.id == "2"
    assert "failed fetching 2" in str(result.errors[0].error)


def test_pipeline_collect_propagates_list_items_failure(tmp_path: Path) -> None:
    source = FakeSource([], list_error=ConnectionError("network down"))
    pipeline = CollectPipeline(source=source, formatter=SimpleFormatter(), writer=FileWriter())

    with pytest.raises(ConnectionError, match="network down"):
        asyncio.run(pipeline.collect(ArticleQuery(), tmp_path))


def test_pipeline_collect_item_reuses_prefetched_detail(tmp_path: Path) -> None:
    item = _make_item("42")
    source = FakeSource([item])
    pipeline = CollectPipeline(source=source, formatter=SimpleFormatter(), writer=FileWriter())
    cached_detail = ArticleDetail(
        item=item,
        content="Cached markdown body",
        fetched_at=datetime(2026, 11, 30, 0, 0, tzinfo=UTC),
    )

    outcome = asyncio.run(pipeline.collect_item(item, tmp_path, detail=cached_detail))

    assert outcome.written is True
    assert source.fetched_ids == []
    assert (tmp_path / "42.md").read_text(encoding="utf-8") == (
        "# Article 42\n\nCached markdown body\n"
    )
