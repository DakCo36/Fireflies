# Fireflies

개인 CLI를 함께 개발하고 배포하기 위한 monorepo입니다.

## Applications

### Agency

Agent instruction과 skill 원본을 Claude, Codex, Gemini, OpenCode runtime에 동기화합니다.

```bash
cargo install --path agency
agency --home ~/Dakco/NightWatch/NightWatch/Settings/Agent
```

기본 home은 환경 변수로 지정할 수 있습니다. `--home`이 환경 변수보다 우선합니다.

```bash
export AGENCY_HOME=~/Dakco/NightWatch/NightWatch/Settings/Agent
agency
```

개발 중에는 `cargo run`으로 실행할 수 있습니다.

```bash
cargo run --manifest-path agency/Cargo.toml -- --home "$AGENCY_HOME"
```
