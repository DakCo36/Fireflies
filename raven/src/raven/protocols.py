"""Core interfaces shared by Raven news sources, formatters, and writers."""

from pathlib import Path
from typing import Protocol

from raven.models import (
    ArticleDetail,
    ArticleItem,
    ArticleQuery,
    FormattedArticle,
    SourceCapabilities,
    WriteResult,
)


class BaseSource(Protocol):
    """Interface implemented by every Raven article source adapter."""

    @property
    def name(self) -> str:
        """Return the configured source identifier."""
        ...

    @property
    def display_name(self) -> str:
        """Return the human-readable source label for UI display."""
        ...

    @property
    def capabilities(self) -> SourceCapabilities:
        """Return the optional features supported by this source."""
        ...

    async def list_items(self, query: ArticleQuery) -> list[ArticleItem]:
        """Fetch lightweight article metadata matching ``query`` without loading full bodies."""
        ...

    async def fetch_detail(self, item: ArticleItem) -> ArticleDetail:
        """Fetch and parse the full Markdown content for a single ``ArticleItem``."""
        ...


class ArticleFormatter(Protocol):
    """Interface for turning a fetched article into a formatted Markdown document."""

    def format(self, detail: ArticleDetail) -> FormattedArticle:
        """Render ``detail`` into a target filename and Markdown content."""
        ...


class ArticleWriter(Protocol):
    """Interface for persisting formatted articles to an output directory."""

    def write(
        self,
        detail: ArticleDetail,
        formatted: FormattedArticle,
        output_dir: Path,
        *,
        force: bool = False,
    ) -> WriteResult:
        """Persist ``formatted`` under ``output_dir`` and report whether it was written.

        Args:
            detail: Source article detail (used for date-based folder placement or indexing).
            formatted: Target filename and rendered Markdown text.
            output_dir: Base output directory configured for the source.
            force: Overwrite existing files when True; skip duplicates when False.
        """
        ...
