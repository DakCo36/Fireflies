# Agency

Agent instruction과 skill source를 Claude, Codex, Antigravity, OpenCode, Pi runtime에 동기화하는 TUI입니다.

## 설치 및 실행

```bash
go install ./cmd/agency
agency
```

Agency는 기본적으로 `$HOME/.agency.yaml`을 읽습니다. 다른 설정 파일은 `--config`로 지정합니다.

```bash
agency --config ~/work/agency.yaml
```

설정 파일이 없거나 유효하지 않으면 실행되지 않습니다. CLI option은 `--config`, `--help`, `--version`만 지원합니다.

개발 중에는 repository root의 `mise.toml`에 지정된 Go version으로 실행합니다.

```bash
mise exec -- go run ./cmd/agency
```

## 설정

```yaml
instructions:
  - name: workspace
    path: Dakco/NightWatch/NightWatch/Settings/Agent/Instructions
  - name: company
    path: /absolute/path/to/Instructions

skills:
  - name: personal
    path: Dakco/NightWatch/NightWatch/Settings/Agent/Skills
  - name: mattpocock
    path: ~/Dakco/matt-pocock-skills

agents:
  - claude
  - codex
  - antigravity
  - opencode
  - pi
```

`instructions`와 `skills`는 빈 배열이어도 됩니다. `agents`에는 최소 하나의 지원 agent가 필요합니다. 상대 path는 `$HOME`을 기준으로 해석합니다.

같은 source 목록에서 name, 동일 path, 부모·자식 path는 중복될 수 없습니다. 선언한 source directory가 없으면 validation error로 종료합니다.

## Instruction source

Instruction source는 개별 Markdown 파일과 YAML frontmatter로 관리합니다.

```markdown
---
title: Git Convention
description: Use when creating branches, commits, or merge requests.
---

# Overview

본문은 자유로운 Markdown으로 작성합니다.
```

TUI에는 `workspace::Git Convention`처럼 source namespace를 표시합니다. Agent runtime에는 title, description, source absolute path를 index로 동기화합니다.

```markdown
<!-- agency:instructions:start -->
# Git Convention

Use when creating branches, commits, or merge requests.

Read [Git Convention](/absolute/path/Instructions/git-convention.md).
<!-- agency:instructions:end -->
```

## Skill source

TUI에는 `mattpocock:deploy`처럼 source namespace를 표시하고 runtime에는 `deploy`로 복사합니다. 같은 이름을 가진 여러 source skill은 서로 다른 agent에 설치할 수 있습니다. 같은 agent에서 provider를 바꾸면 기존 runtime skill을 확인 후 overwrite합니다.

Skill directory명과 `SKILL.md` frontmatter의 `name`은 같아야 합니다. 다르면 invalid 상태로 표시되며 복사할 수 없습니다.
