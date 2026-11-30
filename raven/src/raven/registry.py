"""Registry mapping configured source types to BaseSource factories."""

from collections.abc import Callable

from raven.config import SourceConfig
from raven.protocols import BaseSource

type SourceFactory = Callable[[SourceConfig], BaseSource]


class SourceRegistry:
    """Manage source adapter factories keyed by ``source_type``."""

    def __init__(self) -> None:
        """Initialize an empty source registry."""
        self._factories: dict[str, SourceFactory] = {}

    def register(self, source_type: str, factory: SourceFactory) -> None:
        """Register ``factory`` under ``source_type``.

        Raises:
            ValueError: If ``source_type`` is blank or already registered.
        """
        normalized = source_type.strip()
        if not normalized:
            raise ValueError("source_type must not be blank")
        if normalized in self._factories:
            raise ValueError(f"source_type already registered: {normalized!r}")
        self._factories[normalized] = factory

    def create(self, source_config: SourceConfig) -> BaseSource:
        """Instantiate a ``BaseSource`` for ``source_config``.

        Raises:
            KeyError: If no factory is registered for ``source_config.source_type``.
        """
        factory = self._factories.get(source_config.source_type)
        if factory is None:
            raise KeyError(f"unsupported source type: {source_config.source_type!r}")
        return factory(source_config)

    def registered_types(self) -> tuple[str, ...]:
        """Return all registered source types in registration order."""
        return tuple(self._factories.keys())

    def __contains__(self, source_type: str) -> bool:
        """Return True when ``source_type`` is registered."""
        return source_type in self._factories
