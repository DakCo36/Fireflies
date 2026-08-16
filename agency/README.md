# Agency

Agent rule과 skill source를 Claude, Codex, Antigravity, OpenCode, Pi runtime에 동기화하는 TUI입니다.

## 설치 및 실행

Agency는 source 편집기로 [Helix](https://helix-editor.com/)의 `hx` command를 사용합니다. 일반 실행 전에 `hx`가 `PATH`에 있는지 검사하며, 없으면 config를 읽거나 TUI를 시작하지 않습니다.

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
rules:
  - name: workspace
    path: Dakco/NightWatch/NightWatch/Settings/Agent/Rules
  - name: company
    path: /absolute/path/to/Rules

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

`rules`와 `skills`는 빈 배열이어도 됩니다. `agents`에는 최소 하나의 지원 agent가 필요합니다. 상대 path는 `$HOME`을 기준으로 해석합니다.

같은 source 목록에서 name, 동일 path, 부모·자식 path는 중복될 수 없습니다. 선언한 source directory가 없으면 validation error로 종료합니다.

## Rule source

Rule source는 개별 Markdown 파일과 YAML frontmatter로 관리합니다.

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
<!-- agency:rules:start -->
# Git Convention

Use when creating branches, commits, or merge requests.

Read [Git Convention](/absolute/path/Rules/git-convention.md).
<!-- agency:rules:end -->
```

## Skill source

TUI에는 `mattpocock:deploy`처럼 source namespace를 표시하고 runtime에는 `deploy`로 복사합니다. 같은 이름을 가진 여러 source skill은 서로 다른 agent에 설치할 수 있습니다. 같은 agent에서 provider를 바꾸면 기존 runtime skill을 확인 후 overwrite합니다.

Skill directory명과 `SKILL.md` frontmatter의 `name`은 같아야 합니다. 다르면 invalid 상태로 표시되며 복사할 수 없습니다.

## TUI

상단의 `Agents`, `Rules`, `Skills`는 책임이 분리되어 있습니다.

- `Rules`: 설정된 Rule source의 파일을 조회, 생성, 수정, 삭제합니다.
- `Skills`: 설정된 Skill source의 bundle을 조회, 생성, 수정, 이름 변경, 삭제합니다.
- `Agents`: 선택한 Agent에 Rule과 Skill을 적용하고 runtime 상태를 비교하거나 제거합니다. `Usage`에서 지원 Agent의 quota를 확인합니다.

`Rules`와 `Skills`에서 `n`으로 새 source 항목을 만들고, `Enter`로 action을 선택합니다. 수정은 `hx`를 사용합니다. `v`는 선택 항목을 빠르게 열고 `R`은 어느 화면에서든 source와 runtime 상태를 다시 읽습니다.

## Usage 수집

Codex는 App Server에서 account와 quota를 직접 조회합니다. Claude와 Antigravity는 각 CLI가 제공하는 status line JSON을 local cache에 저장한 뒤 읽습니다. `agency`가 `PATH`에 있는 상태에서 다음 설정을 추가합니다.

Claude `~/.claude/settings.json`:

```json
{
  "statusLine": {
    "type": "command",
    "command": "agency usage collect claude"
  }
}
```

Antigravity `~/.gemini/antigravity-cli/settings.json`:

```json
{
  "statusLine": {
    "type": "command",
    "command": "agency usage collect antigravity"
  }
}
```

collector는 token을 소비하지 않으며 status line payload를 user cache directory 아래에 mode `0600`으로 저장합니다. Claude나 Antigravity가 payload를 갱신해야 Agency의 Usage도 갱신됩니다. 기존 custom status line command가 있다면 overwrite하지 말고 별도 wrapper에서 payload를 두 command에 전달해야 합니다.
