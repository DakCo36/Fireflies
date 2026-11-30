"""Raven: multi-source news TUI reader and daily CLI collector."""

from raven.config import (
    DEFAULT_CONFIG_RELATIVE_PATH,
    ConfigError,
    RavenConfig,
    SourceConfig,
    default_config_path,
    load_config,
)
from raven.models import (
    ArticleDetail,
    ArticleItem,
    ArticleQuery,
    FormattedArticle,
    SourceCapabilities,
    WriteResult,
)
from raven.pipeline import CollectPipeline, CollectResult, ItemError
from raven.protocols import ArticleFormatter, ArticleWriter, BaseSource
from raven.registry import SourceRegistry

__version__ = "0.1.0"

__all__ = [
    "DEFAULT_CONFIG_RELATIVE_PATH",
    "ArticleDetail",
    "ArticleFormatter",
    "ArticleItem",
    "ArticleQuery",
    "ArticleWriter",
    "BaseSource",
    "CollectPipeline",
    "CollectResult",
    "ConfigError",
    "FormattedArticle",
    "ItemError",
    "RavenConfig",
    "SourceCapabilities",
    "SourceConfig",
    "SourceRegistry",
    "WriteResult",
    "__version__",
    "default_config_path",
    "load_config",
]
