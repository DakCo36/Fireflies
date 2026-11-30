"""Configuration loading and validation for Raven."""

import re
from pathlib import Path
from typing import Annotated, Any

import yaml
from pydantic import (
    BaseModel,
    ConfigDict,
    Field,
    StrictBool,
    StrictStr,
    ValidationError,
    field_validator,
    model_validator,
)

DEFAULT_CONFIG_RELATIVE_PATH = Path(".config", "raven", "config.yaml")
SOURCE_NAME_PATTERN = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")


class ConfigError(ValueError):
    """Raised when a Raven configuration file cannot be read, parsed, or validated."""


class SourceConfig(BaseModel):
    """Validated configuration for a single news source.

    Attributes:
        name: Unique source identifier used in CLI flags and internal lookup.
        source_type: Adapter key registered in ``SourceRegistry`` (defaults to ``name``).
        display_name: Human-readable label shown in the TUI sidebar (defaults to ``name``).
        enabled: Whether the source is active in TUI and batch runs.
        output_dir: Target directory path for saved Markdown notes.
        options: Source-specific configuration mapping (e.g., feed URL).
    """

    model_config = ConfigDict(extra="forbid", frozen=True, populate_by_name=True)

    name: Annotated[StrictStr, Field(pattern=SOURCE_NAME_PATTERN)]
    source_type: Annotated[StrictStr, Field(alias="type", pattern=SOURCE_NAME_PATTERN)]
    display_name: StrictStr
    enabled: StrictBool = True
    output_dir: Path
    options: dict[StrictStr, Any] = Field(default_factory=dict)

    @model_validator(mode="before")
    @classmethod
    def _apply_defaults(cls, data: Any) -> Any:
        if not isinstance(data, dict):
            return data
        result = dict(data)
        name = result.get("name")
        if isinstance(name, str):
            if "type" not in result and "source_type" not in result:
                result["type"] = name
            if "display_name" not in result:
                result["display_name"] = name
        if result.get("options") is None and "options" in result:
            result["options"] = {}
        return result

    @field_validator("display_name")
    @classmethod
    def _require_non_blank_display_name(cls, value: str) -> str:
        stripped = value.strip()
        if not stripped:
            raise ValueError("display_name must not be blank")
        return stripped

    @field_validator("output_dir", mode="before")
    @classmethod
    def _resolve_output_dir(cls, value: Any) -> Path:
        if isinstance(value, Path):
            raw = str(value).strip()
        elif isinstance(value, str):
            raw = value.strip()
        else:
            raise ValueError("output_dir must be a path string")
        if not raw:
            raise ValueError("output_dir must not be blank")
        resolved = Path(raw).expanduser()
        if not resolved.is_absolute():
            resolved = Path.home().joinpath(resolved)
        if resolved.exists() and not resolved.is_dir():
            raise ValueError(f"output_dir {resolved} exists and is not a directory")
        return resolved


class RavenConfig(BaseModel):
    """Validated top-level Raven application configuration.

    Attributes:
        sources: Ordered tuple of all configured sources.
    """

    model_config = ConfigDict(extra="forbid", frozen=True)

    sources: Annotated[tuple[SourceConfig, ...], Field(min_length=1)]

    @field_validator("sources")
    @classmethod
    def _reject_duplicate_names(cls, sources: tuple[SourceConfig, ...]) -> tuple[SourceConfig, ...]:
        seen: set[str] = set()
        for source in sources:
            if source.name in seen:
                raise ValueError(f"duplicate source name {source.name!r}")
            seen.add(source.name)
        return sources

    @property
    def enabled_sources(self) -> tuple[SourceConfig, ...]:
        """Return only the configured sources whose ``enabled`` flag is True."""
        return tuple(source for source in self.sources if source.enabled)

    def get_source(self, name: str) -> SourceConfig | None:
        """Return the configured source matching ``name``, or None if absent."""
        for source in self.sources:
            if source.name == name:
                return source
        return None


def default_config_path() -> Path:
    """Return the default configuration path (``~/.config/raven/config.yaml``)."""
    return Path.home().joinpath(DEFAULT_CONFIG_RELATIVE_PATH)


def load_config(path: Path | str | None = None) -> RavenConfig:
    """Load and validate a Raven YAML configuration file.

    Args:
        path: Explicit config path, or None to use ``~/.config/raven/config.yaml``.

    Raises:
        ConfigError: If the path is blank, the file cannot be read, contains invalid
            or multi-document YAML, includes unknown keys, or fails schema validation.
    """
    if path is None:
        config_path = default_config_path()
    else:
        raw = str(path).strip()
        if not raw:
            raise ConfigError("configuration path must not be blank")
        config_path = Path(raw).expanduser()

    try:
        raw_text = config_path.read_text(encoding="utf-8")
    except OSError as exc:
        raise ConfigError(f"load configuration {config_path}: {exc}") from exc

    try:
        document = yaml.safe_load(raw_text)
    except yaml.YAMLError as exc:
        raise ConfigError(f"parse configuration {config_path}: {exc}") from exc

    if document is None:
        raise ConfigError(f"parse configuration {config_path}: configuration file is empty")
    if not isinstance(document, dict):
        raise ConfigError(f"parse configuration {config_path}: root must be a YAML mapping")

    try:
        return RavenConfig.model_validate(document)
    except ValidationError as exc:
        raise ConfigError(f"validate configuration {config_path}: {exc}") from exc
