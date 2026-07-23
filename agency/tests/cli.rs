use std::fs;

use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn reports_missing_home() {
    let mut command = Command::cargo_bin("agency").unwrap();
    command.env_remove("AGENCY_HOME").arg("--json");
    command.assert().failure().stderr(predicates::str::contains(
        "--home or $AGENCY_HOME is required",
    ));
}

#[test]
fn prints_json_report_from_home() {
    let home = tempdir().unwrap();
    let skill = home.path().join("Skills/example");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "# Example\n").unwrap();
    fs::write(home.path().join("agents-template.md"), "# Instructions\n").unwrap();

    let mut command = Command::cargo_bin("agency").unwrap();
    command
        .arg("--home")
        .arg(home.path())
        .arg("--no-upstream")
        .arg("--target")
        .arg(format!("Test={}", home.path().join("runtime").display()))
        .arg("--agents-target")
        .arg(format!("Test={}", home.path().join("AGENTS.md").display()))
        .arg("--json");
    command
        .assert()
        .success()
        .stdout(predicates::str::contains("\"skill_count\": 1"))
        .stdout(predicates::str::contains("\"missing_count\": 1"));
}

#[test]
fn explicit_home_overrides_environment() {
    let environment_home = tempdir().unwrap();
    let explicit_home = tempdir().unwrap();
    let skill = explicit_home.path().join("Skills/example");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "# Example\n").unwrap();
    fs::write(
        explicit_home.path().join("agents-template.md"),
        "# Instructions\n",
    )
    .unwrap();

    let mut command = Command::cargo_bin("agency").unwrap();
    command
        .env("AGENCY_HOME", environment_home.path())
        .arg("--home")
        .arg(explicit_home.path())
        .arg("--no-upstream")
        .arg("--target")
        .arg(format!(
            "Test={}",
            explicit_home.path().join("runtime").display()
        ))
        .arg("--agents-target")
        .arg(format!(
            "Test={}",
            explicit_home.path().join("AGENTS.md").display()
        ))
        .arg("--json");

    command
        .assert()
        .success()
        .stdout(predicates::str::contains(
            explicit_home.path().join("Skills").display().to_string(),
        ))
        .stdout(predicates::str::contains("\"skill_count\": 1"));
}
