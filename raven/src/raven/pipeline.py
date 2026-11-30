"""Source -> Formatter -> Writer collection pipeline."""

from dataclasses import dataclass
from pathlib import Path

from raven.models import ArticleDetail, ArticleItem, ArticleQuery, WriteResult
from raven.protocols import ArticleFormatter, ArticleWriter, BaseSource


@dataclass(frozen=True)
class ItemError:
    """Capture an error encountered while processing a single article in a batch run.

    Attributes:
        item: Article item whose processing failed.
        error: Exception raised during detail fetch, formatting, or writing.
    """

    item: ArticleItem
    error: Exception


@dataclass(frozen=True)
class CollectResult:
    """Summarize the outcome of a batch collection run.

    Attributes:
        listed_count: Number of articles returned by ``BaseSource.list_items``.
        written_paths: File paths created or overwritten during the run.
        skipped_paths: File paths skipped because they already existed and ``force`` was False.
        errors: Per-item errors recorded while fetching, formatting, or writing articles.
    """

    listed_count: int
    written_paths: tuple[Path, ...]
    skipped_paths: tuple[Path, ...]
    errors: tuple[ItemError, ...]

    @property
    def written_count(self) -> int:
        """Return the number of written files."""
        return len(self.written_paths)

    @property
    def skipped_count(self) -> int:
        """Return the number of skipped files."""
        return len(self.skipped_paths)

    @property
    def error_count(self) -> int:
        """Return the number of failed items."""
        return len(self.errors)

    @property
    def has_errors(self) -> bool:
        """Return True when at least one article failed during the run."""
        return bool(self.errors)


class CollectPipeline:
    """Execute the Source -> Formatter -> Writer pipeline for one or many articles."""

    def __init__(
        self,
        source: BaseSource,
        formatter: ArticleFormatter,
        writer: ArticleWriter,
    ) -> None:
        """Create a collection pipeline from injected source, formatter, and writer components."""
        self._source = source
        self._formatter = formatter
        self._writer = writer

    async def collect_item(
        self,
        item: ArticleItem,
        output_dir: Path,
        *,
        force: bool = False,
        detail: ArticleDetail | None = None,
    ) -> WriteResult:
        """Fetch (unless provided), format, and write a single article.

        Args:
            item: Article metadata to collect.
            output_dir: Base directory where the note will be written.
            force: Overwrite an existing file when True; skip when False.
            detail: Optional pre-fetched ``ArticleDetail`` (for example, from a TUI cache)
                to avoid an extra network request.
        """
        resolved_detail = detail if detail is not None else await self._source.fetch_detail(item)
        formatted = self._formatter.format(resolved_detail)
        return self._writer.write(resolved_detail, formatted, output_dir, force=force)

    async def collect(
        self,
        query: ArticleQuery,
        output_dir: Path,
        *,
        force: bool = False,
    ) -> CollectResult:
        """List articles matching ``query`` and run each through Formatter and Writer.

        Listing failures propagate immediately. Per-item failures during ``fetch_detail``,
        ``format``, or ``write`` are recorded in ``CollectResult.errors`` so remaining
        articles still complete.
        """
        items = await self._source.list_items(query)
        written: list[Path] = []
        skipped: list[Path] = []
        errors: list[ItemError] = []

        for item in items:
            try:
                outcome = await self.collect_item(item, output_dir, force=force)
            except Exception as exc:
                errors.append(ItemError(item=item, error=exc))
                continue

            if outcome.written:
                written.append(outcome.path)
            else:
                skipped.append(outcome.path)

        return CollectResult(
            listed_count=len(items),
            written_paths=tuple(written),
            skipped_paths=tuple(skipped),
            errors=tuple(errors),
        )
