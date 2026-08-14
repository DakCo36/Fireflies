# Agency

Agent instruction과 skill 원본을 Claude, Codex, Gemini, OpenCode runtime에 동기화합니다.

## 설치 및 실행

```bash
go install ./cmd/agency
agency --home ~/Dakco/NightWatch/NightWatch/Settings/Agent
```

기본 home은 환경 변수로 지정할 수 있습니다. `--home`이 환경 변수보다 우선합니다.

```bash
export AGENCY_HOME=~/Dakco/NightWatch/NightWatch/Settings/Agent
agency
```

개발 중에는 repository root의 `mise.toml`에 지정된 Go version으로 실행합니다.

```bash
mise exec -- go run ./cmd/agency --home "$AGENCY_HOME"
```

## Instruction source

Instruction source는 `Instructions` directory의 개별 Markdown 파일로 관리합니다. filename은 영문, 숫자, `.`, `_`, `-`만 사용할 수 있으며 `title`과 `description` frontmatter가 필요합니다.

```markdown
---
title: Git Convention
description: Use when creating branches, commits, or merge requests.
---

# Overview

본문은 자유로운 Markdown으로 작성합니다.
```

일반 Agent target에는 선택한 instruction의 title, description, source absolute path를 index로 동기화합니다. 기존 문서에 Agency marker가 없으면 파일 하단에 managed block을 추가합니다.

```markdown
<!-- agency:instructions:start -->
# Git Convention

Use when creating branches, commits, or merge requests.

Read [Git Convention](/absolute/path/Instructions/git-convention.md).
<!-- agency:instructions:end -->
```

## Cursor rules

Cursor는 project별 rules directory를 별도 target으로 지정합니다. 선택한 source를 내용 그대로 `.mdc`로 복사합니다.

```bash
agency --cursor-rules-target Project=/absolute/project/.cursor/rules
```
