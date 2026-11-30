"""Tests for Raven core domain models."""

from datetime import UTC, date, datetime
from typing import Any

import pytest

from raven.models import (
    ArticleDetail,
    ArticleItem,
    ArticleQuery,
    FormattedArticle,
    SourceCapabilities,
)


def _sample_item(*, origin_url: str | None = "https://example.com/post") -> ArticleItem:
    return ArticleItem(
        id="37417",
        source="geeknews",
        title="Sample Article",
        source_url="https://news.hada.io/topic?id=37417",
        origin_url=origin_url,
        published_date=date(2026, 11, 30),
        points=42,
        comment_count=12,
    )


def test_source_capabilities_defaults_to_false() -> None:
    capabilities = SourceCapabilities()
    assert capabilities.date_navigation is False
    assert capabilities.has_discussion_url is False


def test_article_query_rejects_non_positive_limit() -> None:
    assert ArticleQuery(target_date=date(2026, 11, 30), limit=20).limit == 20
    with pytest.raises(ValueError, match="limit must be positive"):
        ArticleQuery(limit=0)
    with pytest.raises(ValueError, match="limit must be positive"):
        ArticleQuery(limit=-5)


def test_article_item_primary_url_falls_back_to_source_url() -> None:
    with_origin = _sample_item(origin_url="https://example.com/post")
    without_origin = _sample_item(origin_url=None)

    assert with_origin.primary_url == "https://example.com/post"
    assert without_origin.primary_url == "https://news.hada.io/topic?id=37417"


@pytest.mark.parametrize(
    ("kwargs", "expected_error"),
    [
        ({"id": "   "}, "id must not be blank"),
        ({"source": ""}, "source must not be blank"),
        ({"title": " "}, "title must not be blank"),
        ({"source_url": ""}, "source_url must not be blank"),
        ({"origin_url": "   "}, "origin_url must not be blank"),
        ({"points": -1}, "points must not be negative"),
        ({"comment_count": -1}, "comment_count must not be negative"),
    ],
)
def test_article_item_validation(kwargs: dict[str, Any], expected_error: str) -> None:
    base: dict[str, Any] = {
        "id": "1",
        "source": "geeknews",
        "title": "Title",
        "source_url": "https://news.hada.io/topic?id=1",
    }
    base.update(kwargs)

    with pytest.raises(ValueError, match=expected_error):
        ArticleItem(**base)


def test_article_detail_requires_timezone_aware_timestamp_and_non_blank_tags() -> None:
    item = _sample_item()
    detail = ArticleDetail(item=item, content="# Body", tags=("Security",))
    assert detail.fetched_at.tzinfo == UTC

    with pytest.raises(ValueError, match="timezone-aware"):
        ArticleDetail(item=item, content="# Body", fetched_at=datetime(2026, 11, 30, 12, 0))

    with pytest.raises(ValueError, match="tag must not be blank"):
        ArticleDetail(item=item, content="# Body", tags=("Security", "  "))


@pytest.mark.parametrize("bad_name", ["", "   ", ".", "..", "sub/note.md", r"sub\note.md"])
def test_formatted_article_rejects_unsafe_filenames(bad_name: str) -> None:
    with pytest.raises(ValueError):
        FormattedArticle(filename=bad_name, content="# Body")
