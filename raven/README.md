# Raven

멀티 소스 뉴스 TUI 리더 및 데일리 CLI 수집기입니다.

## 설치 및 실행

개발 환경에서는 repository root의 `mise.toml`에 지정된 Python과 `uv` 버전을 사용합니다.

```bash
cd raven
mise exec -- uv sync
mise exec -- uv run raven --help
```

기본 설정 파일 경로는 `~/.config/raven/config.yaml`이며, `--config`로 다른 설정 파일을 지정할 수 있습니다.

```bash
uv run raven --config ~/work/raven.yaml
```

## 설정

```yaml
sources:
  - name: geeknews
    display_name: GeekNews
    enabled: true
    output_dir: ~/Dakco/NightWatch/NightWatch/News/Hacker News
  # 추후 확장 예시 (범용 RSS)
  # - name: tech-blog
  #   type: rss
  #   display_name: Tech Blog
  #   enabled: true
  #   output_dir: ~/Dakco/NightWatch/NightWatch/News/RSS
  #   options:
  #     url: https://example.com/feed.xml
```

- `sources`에는 최소 하나의 소스가 필요하며 `name`은 중복될 수 없습니다.
- `type`을 생략하면 `name`과 같은 값으로 해석합니다.
- `display_name`을 생략하면 `name`을 사용하며, `enabled` 기본값은 `true`입니다.
- `output_dir`의 상대 경로는 `$HOME` 기준으로 해석합니다. 기존 일반 파일 경로와 충돌하면 오류로 종료합니다.
- 알 수 없는 키나 다중 YAML 문서는 validation error로 거부합니다.

## Core 아키텍처

CLI와 TUI가 동일한 Core 레이어를 공유합니다. 초기 범위에서는 LLM Evaluator 없이 `Source → Formatter → Writer` 파이프라인으로 구성합니다.

- **Models (`raven.models`)**: `SourceCapabilities`, `ArticleQuery`, `ArticleItem`, `ArticleDetail`, `FormattedArticle`, `WriteResult`
- **Protocols (`raven.protocols`)**: `BaseSource`(`list_items`, `fetch_detail`), `ArticleFormatter`, `ArticleWriter`
- **Pipeline (`raven.pipeline`)**: `CollectPipeline` (단건 `collect_item`과 배치 `collect` 지원)
- **Registry (`raven.registry`)**: `SourceRegistry` (`source_type`별 `BaseSource` 팩토리 등록/생성)

## 개발 및 검증

```bash
uv run ruff format --check src tests
uv run ruff check src tests
uv run mypy src tests
uv run pytest
```
