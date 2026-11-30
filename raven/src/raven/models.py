"""Core domain models shared by the Raven CLI and TUI."""

from dataclasses import dataclass, field
from datetime import UTC, date, datetime
from pathlib import Path

FORBIDDEN_FILENAME_SEPARATORS = ("/", "\\")
FORBIDDEN_FILENAME_ENTRIES = frozenset({".", ".."})


def _require_non_blank(value: str, field_name: str) -> None:
    if not value.strip():
        raise ValueError(f"{field_name} must not be blank")


def _utc_now() -> datetime:
    return datetime.now(UTC)


@dataclass(frozen=True)
class SourceCapabilities:
    """Declare optional features supported by a news source."""

    date_navigation: bool = False
    has_discussion_url: bool = False


@dataclass(frozen=True)
class ArticleQuery:
    """Specify parameters for listing articles from a source.

    Attributes:
        target_date: Archive date to query for date-based sources, or None for latest items.
        limit: Maximum number of items to return when positive, or None for source default.
    """

    target_date: date | None = None
    limit: int | None = None

    def __post_init__(self) -> None:
        if self.limit is not None and self.limit <= 0:
            raise ValueError("limit must be positive")


@dataclass(frozen=True)
class ArticleItem:
    """Represent lightweight article metadata returned by a source listing.

    Attributes:
        id: Source-scoped stable identifier for the article.
        source: Configured source identifier (e.g., "geeknews").
        title: Human-readable article title.
        source_url: Canonical URL on the originating source (e.g., discussion or feed link).
        origin_url: External article URL when distinct from ``source_url``.
        published_date: Publication date if available from the listing.
        points: Upvote or score count if reported by the source.
        comment_count: Comment count if reported by the source.
        summary: Short excerpt or snippet if provided in the listing.
    """

    id: str
    source: str
    title: str
    source_url: str
    origin_url: str | None = None
    published_date: date | None = None
    points: int | None = None
    comment_count: int | None = None
    summary: str | None = None

    def __post_init__(self) -> None:
        _require_non_blank(self.id, "id")
        _require_non_blank(self.source, "source")
        _require_non_blank(self.title, "title")
        _require_non_blank(self.source_url, "source_url")
        if self.origin_url is not None:
            _require_non_blank(self.origin_url, "origin_url")
        if self.points is not None and self.points < 0:
            raise ValueError("points must not be negative")
        if self.comment_count is not None and self.comment_count < 0:
            raise ValueError("comment_count must not be negative")

    @property
    def primary_url(self) -> str:
        """Return the external origin URL when present, falling back to ``source_url``."""
        return self.origin_url or self.source_url


@dataclass(frozen=True)
class ArticleDetail:
    """Represent a fetched article with Markdown body content.

    Attributes:
        item: Lightweight article metadata associated with this detail payload.
        content: Cleaned Markdown body extracted from the source.
        fetched_at: Timezone-aware timestamp recording when the detail was fetched.
        tags: Optional classification tags attached to the article.
    """

    item: ArticleItem
    content: str
    fetched_at: datetime = field(default_factory=_utc_now)
    tags: tuple[str, ...] = ()

    def __post_init__(self) -> None:
        if self.fetched_at.tzinfo is None:
            raise ValueError("fetched_at must be timezone-aware")
        for tag in self.tags:
            _require_non_blank(tag, "tag")


@dataclass(frozen=True)
class FormattedArticle:
    """Hold a formatted Markdown document ready to be persisted by a writer.

    Attributes:
        filename: Single path component name (no directory separators) for the target note.
        content: Full Markdown text including any frontmatter.
    """

    filename: str
    content: str

    def __post_init__(self) -> None:
        _require_non_blank(self.filename, "filename")
        if self.filename in FORBIDDEN_FILENAME_ENTRIES or any(
            sep in self.filename for sep in FORBIDDEN_FILENAME_SEPARATORS
        ):
            raise ValueError(f"filename must be a single file name: {self.filename!r}")


@dataclass(frozen=True)
class WriteResult:
    """Report the outcome of persisting a single formatted article.

    Attributes:
        path: Resolved file path targeted by the writer.
        written: True when the file was written; False when skipped as an existing duplicate.
    """

    path: Path
    written: bool
