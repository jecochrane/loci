use base64::Engine;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

fn assert_envelope(payload: &Value) {
    let schema: Value = serde_json::from_str(
        &fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("contracts")
                .join("cli-output.schema.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(payload),
        "payload violates CLI schema: {payload}"
    );
}

fn assert_status(status: i32, expected: i32, payload: &Value) {
    let command = payload
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("<unknown>");
    assert_eq!(
        status, expected,
        "unexpected CLI status for {command}\npayload={payload}"
    );
}

fn assert_same_path(actual: &Value, expected: &Path) {
    let actual = PathBuf::from(actual.as_str().expect("path value must be a string"));
    assert!(
        loci::paths::same_identity(&actual, expected).unwrap(),
        "path identities differ: actual={} expected={}",
        actual.display(),
        expected.display()
    );
}

fn run_cli(config: &Path, args: &[&str]) -> (i32, Value) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(args)
        .arg("--config")
        .arg(config)
        .output()
        .unwrap();
    let status = output.status.code().unwrap_or(-1);
    let payload = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON (status {status}): {error}\nstdout={:?}\nstderr={:?}",
            output.stdout, output.stderr
        )
    });
    assert_envelope(&payload);
    (status, payload)
}

fn run_lifecycle(args: &[&str]) -> (i32, Value) {
    let settings_dir = TempDir::new().unwrap();
    let settings = settings_dir.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(args)
        .env("LOCI_WINDOWS_TERMINAL_SETTINGS", &settings)
        .output()
        .unwrap();
    let status = output.status.code().unwrap_or(-1);
    let payload = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON (status {status}): {error}\nstdout={:?}\nstderr={:?}",
            output.stdout, output.stderr
        )
    });
    assert_envelope(&payload);
    (status, payload)
}

fn run_lifecycle_output(args: &[&str]) -> std::process::Output {
    let settings_dir = TempDir::new().unwrap();
    let settings = settings_dir.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(args)
        .env("LOCI_WINDOWS_TERMINAL_SETTINGS", settings)
        .output()
        .unwrap()
}

fn run_lifecycle_with_terminal_settings(settings: &Path, args: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(args)
        .env("LOCI_WINDOWS_TERMINAL_SETTINGS", settings)
        .output()
        .unwrap();
    let status = output.status.code().unwrap_or(-1);
    let payload = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON (status {status}): {error}\nstdout={:?}\nstderr={:?}",
            output.stdout, output.stderr
        )
    });
    assert_envelope(&payload);
    (status, payload)
}

fn git_repository(root: &Path, name: &str) -> PathBuf {
    let repo = root.join(name);
    fs::create_dir_all(&repo).unwrap();
    let run = |args: &[&str]| {
        assert!(Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    run(&["init", "-q"]);
    fs::write(repo.join("README"), "test\n").unwrap();
    run(&["add", "."]);
    run(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "initial",
    ]);
    repo
}

#[test]
fn parse_errors_use_json_without_stderr_diagnostics() {
    for args in [
        vec!["new", "demo", "--helper-mode", "invalid", "--json"],
        vec!["new", "--json"],
        vec!["get", "--unknown-option", "--json"],
        vec!["config", "set", "--json"],
        vec!["config", "unknown-command", "--json"],
        vec!["unknown-command", "--json"],
        vec!["new", "demo", "--preset", "unknown", "--json"],
        vec![
            "new",
            "demo",
            "--preset",
            "orchestrator",
            "--profile",
            "mine",
            "--json",
        ],
        vec![
            "new",
            "demo",
            "--preset",
            "orchestrator",
            "--config",
            "profiles.json",
            "--json",
        ],
        vec!["skills", "install", "--json"],
        vec!["skills", "install", "--agent", "unknown", "--json"],
        vec!["skills", "install", "--agent", "claude", "--all", "--json"],
        vec!["skills", "unknown", "--json"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_loci"))
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {:?}", output.stderr);
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_envelope(&payload);
        assert_eq!(payload["success"], false);
        assert_eq!(payload["error"]["code"], "invalid_arguments");
    }
}

#[test]
fn help_version_and_portable_features_are_plain_and_discoverable() {
    for (args, expected) in [
        (vec!["--help"], vec!["Usage:", "Commands:", "open"]),
        (vec!["--version"], vec!["loci"]),
        (vec!["new", "--json", "--help"], vec!["Usage:"]),
        (vec!["new", "--help"], vec!["--preset", "orchestrator"]),
        (
            vec!["open", "--help"],
            vec![
                "--work-root",
                "--code-root",
                "--no-neovim",
                "--new-window",
                "--terminal",
                "windows-terminal",
                "xterm",
                "--json",
            ],
        ),
        (
            vec!["skills", "install", "--help"],
            vec!["--agent", "--all", "--force", "--json"],
        ),
        (
            vec!["completions", "bash"],
            vec!["orchestrator", "skills", "install"],
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_loci"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.is_empty());
        for expected in expected {
            assert!(text.contains(expected), "missing {expected} in {text}");
        }
    }
}

#[cfg(windows)]
#[test]
fn open_json_is_launch_only_and_no_neovim_is_ephemeral() {
    let temp = TempDir::new().unwrap();
    let work_root = temp.path().join("work");
    let workspace = work_root.join("demo");
    fs::create_dir_all(workspace.join(".loci")).unwrap();
    let session_id = "00000000-0000-4000-8000-000000000001";
    let metadata = loci::model::WorkspaceMetadata {
        schema_version: loci::model::CURRENT_SCHEMA_VERSION,
        name: "demo".into(),
        path: workspace.to_string_lossy().into_owned(),
        branch: "main".into(),
        launch_command: Some("copilot".into()),
        effective_launch_command: Some("nvim-recorded-wrapper".into()),
        persist_agent_session: true,
        agent_session_id: Some(session_id.into()),
        agent: Some("copilot".into()),
        neovim: true,
        vscode_profile: false,
        ..Default::default()
    };
    loci::store::write(&workspace, &metadata).unwrap();
    let metadata_path = workspace.join(".loci").join("workspace.json");
    let before = fs::read(&metadata_path).unwrap();
    let bin = temp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let system_root = std::env::var_os("SystemRoot").unwrap();
    fs::copy(
        Path::new(&system_root).join("System32").join("where.exe"),
        bin.join("wt.exe"),
    )
    .unwrap();

    let invoke = |extra: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_loci"))
            .args(["open", "demo", "--work-root"])
            .arg(&work_root)
            .args(["--terminal", "windows-terminal", "--json"])
            .args(extra)
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_envelope(&payload);
        assert_eq!(output.status.code(), Some(0), "{payload}");
        payload
    };
    let normal = invoke(&[]);
    assert_eq!(normal["command"], "open");
    assert_eq!(normal["data"]["terminal"], "windows-terminal");
    assert_eq!(normal["data"]["neovim"], true);
    assert_eq!(normal["data"]["effective_command"], "nvim-recorded-wrapper");
    let bypassed = invoke(&["--no-neovim"]);
    assert_eq!(bypassed["data"]["neovim"], false);
    assert_eq!(
        bypassed["data"]["effective_command"],
        format!("copilot --session-id {session_id}")
    );
    assert_eq!(fs::read(&metadata_path).unwrap(), before);
    assert_eq!(fs::read_dir(workspace.join(".loci")).unwrap().count(), 1);

    let automatic = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(["open", "demo", "--work-root"])
        .arg(&work_root)
        .arg("--json")
        .env("PATH", &bin)
        .output()
        .unwrap();
    assert!(automatic.stderr.is_empty(), "{:?}", automatic.stderr);
    let payload: Value = serde_json::from_slice(&automatic.stdout).unwrap();
    assert_envelope(&payload);
    assert_eq!(automatic.status.code(), Some(0), "{payload}");
    assert_eq!(payload["data"]["terminal"], "windows-terminal");

    let incompatible = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(["open", "demo", "--work-root"])
        .arg(&work_root)
        .args(["--terminal", "xterm", "--json"])
        .output()
        .unwrap();
    assert_eq!(incompatible.status.code(), Some(6));
    assert!(incompatible.stderr.is_empty());
    let payload: Value = serde_json::from_slice(&incompatible.stdout).unwrap();
    assert_envelope(&payload);
    assert_eq!(payload["command"], "open");
    assert_eq!(payload["error"]["code"], "terminal_unavailable");
    assert!(payload["error"]["details"]["manual_command"]
        .as_str()
        .unwrap()
        .contains("wt -d"));
}

#[test]
fn open_json_errors_use_open_routing_and_manual_fallback_details() {
    let temp = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(["open", "missing", "--work-root"])
        .arg(temp.path())
        .args(["--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stderr.is_empty());
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_envelope(&payload);
    assert_eq!(payload["command"], "open");
    assert_eq!(payload["error"]["code"], "workspace_not_found");
}

#[test]
fn open_runs_in_the_current_terminal_by_default() {
    let temp = TempDir::new().unwrap();
    let work_root = temp.path().join("work");
    let workspace = work_root.join("demo");
    fs::create_dir_all(workspace.join(".loci")).unwrap();
    let (shell, command) = if cfg!(windows) {
        ("cmd", "echo current>current-marker.txt")
    } else {
        ("/bin/sh", "printf current > current-marker.txt")
    };
    let metadata = loci::model::WorkspaceMetadata {
        schema_version: loci::model::CURRENT_SCHEMA_VERSION,
        name: "demo".into(),
        path: workspace.to_string_lossy().into_owned(),
        branch: "main".into(),
        shell: Some(shell.into()),
        effective_launch_command: Some(command.into()),
        ..Default::default()
    };
    loci::store::write(&workspace, &metadata).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(["open", "demo", "--work-root"])
        .arg(&work_root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(
        fs::read_to_string(workspace.join("current-marker.txt"))
            .unwrap()
            .trim(),
        "current"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Opened workspace: demo"));
    assert!(stdout.contains("Terminal: current"));

    let mut failing = metadata;
    failing.effective_launch_command = Some(if cfg!(windows) {
        "exit /b 7".into()
    } else {
        "exit 7".into()
    });
    loci::store::write(&workspace, &failing).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args(["open", "demo", "--work-root"])
        .arg(&work_root)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(6));
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("workspace command exited with status 7"));
}

#[test]
fn bundled_skill_installs_offline_from_a_relocated_binary() {
    let temp = TempDir::new().unwrap();
    let home = temp.path().join("isolated home");
    fs::create_dir(&home).unwrap();
    let binary = temp
        .path()
        .join(if cfg!(windows) { "loci.exe" } else { "loci" });
    fs::copy(env!("CARGO_BIN_EXE_loci"), &binary).unwrap();
    let invoke = |args: &[&str]| {
        let mut command = Command::new(&binary);
        command
            .current_dir(temp.path())
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .args(args);
        // A child forked by a concurrent test can briefly inherit the copy's
        // write handle, making Linux reject the exec with "Text file busy".
        let mut attempts = 0;
        let output = loop {
            match command.output() {
                Err(error)
                    if error.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 50 =>
                {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                result => break result.unwrap(),
            }
        };
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_envelope(&payload);
        assert_eq!(payload["command"], "skills.install");
        (output.status.code().unwrap(), payload)
    };
    for (agent, directory, skill) in [
        (
            "copilot",
            ".copilot",
            include_str!("../skills/loci/SKILL.md"),
        ),
        (
            "claude",
            ".claude",
            include_str!("../skills/loci/CLAUDE.md"),
        ),
        ("codex", ".agents", include_str!("../skills/loci/CODEX.md")),
    ] {
        let (status, payload) = invoke(&["skills", "install", "--agent", agent, "--json"]);
        assert_eq!(status, 0, "{payload}");
        assert_eq!(payload["data"][0]["agent"], agent);
        assert_eq!(payload["data"][0]["status"], "installed");
        assert_eq!(
            fs::read_to_string(
                home.join(directory)
                    .join("skills")
                    .join("loci")
                    .join("SKILL.md")
            )
            .unwrap(),
            skill
        );
    }
    let (status, payload) = invoke(&["skills", "install", "--all", "--json"]);
    assert_eq!(status, 0, "{payload}");
    assert_eq!(payload["data"].as_array().unwrap().len(), 3);
    assert!(payload["data"]
        .as_array()
        .unwrap()
        .iter()
        .all(|result| result["status"] == "unchanged"));
    let copilot = home.join(".copilot").join("skills").join("loci");
    let copilot_skill = include_str!("../skills/loci/SKILL.md");
    fs::write(copilot.join("SKILL.md"), "local skill\n").unwrap();
    fs::write(copilot.join("notes.txt"), "keep\n").unwrap();
    let (status, payload) = invoke(&["skills", "install", "--all", "--json"]);
    assert_eq!(status, 2, "{payload}");
    assert_eq!(payload["success"], false);
    assert_eq!(payload["error"]["code"], "skill_conflict");
    assert_eq!(
        fs::read_to_string(copilot.join("SKILL.md")).unwrap(),
        "local skill\n"
    );
    let (status, payload) = invoke(&["skills", "install", "--all", "--force", "--json"]);
    assert_eq!(status, 0, "{payload}");
    assert!(payload["data"]
        .as_array()
        .unwrap()
        .iter()
        .any(|result| result["agent"] == "copilot" && result["status"] == "updated"));
    assert_eq!(
        fs::read_to_string(copilot.join("SKILL.md")).unwrap(),
        copilot_skill
    );
    assert_eq!(
        fs::read_to_string(copilot.join("notes.txt")).unwrap(),
        "keep\n"
    );
    let legacy = home.join(".copilot").join("skills").join("loci-create");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("SKILL.md"), "old name\n").unwrap();
    let (status, payload) = invoke(&["skills", "install", "--agent", "copilot", "--json"]);
    assert_eq!(status, 0, "{payload}");
    let warnings = payload["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{payload}");
    assert!(warnings[0].as_str().unwrap().contains("loci-create"));
    assert_eq!(
        fs::read_to_string(legacy.join("SKILL.md")).unwrap(),
        "old name\n"
    );
    let (_, payload) = invoke(&["skills", "install", "--agent", "claude", "--json"]);
    assert_eq!(payload["warnings"].as_array().unwrap().len(), 0);
}

#[test]
fn skill_install_rejects_empty_or_relative_home_without_fallback() {
    for home in ["", "relative-home"] {
        let output = Command::new(env!("CARGO_BIN_EXE_loci"))
            .env("HOME", home)
            .env("USERPROFILE", home)
            .args(["skills", "install", "--agent", "copilot", "--json"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_envelope(&payload);
        assert_eq!(payload["success"], false);
        assert!(payload["error"]["message"]
            .as_str()
            .unwrap()
            .contains("absolute home directory"));
    }
}

#[test]
fn orchestrator_preset_bypasses_config_and_supports_all_agents() {
    let temp = TempDir::new().unwrap();
    let invalid_config = temp.path().join("invalid.json");
    fs::write(&invalid_config, "not JSON").unwrap();
    let work = temp.path().join("work");
    let settings = temp.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    for agent in ["copilot", "claude", "codex"] {
        for config in [&invalid_config, &temp.path().join("missing.json")] {
            let name = format!("{agent}-{}", config.file_stem().unwrap().to_str().unwrap());
            let output = Command::new(env!("CARGO_BIN_EXE_loci"))
                .args([
                    "new",
                    &name,
                    "--preset",
                    "orchestrator",
                    "--agent",
                    agent,
                    "--no-terminal-profile",
                    "--json",
                    "--work-root",
                ])
                .arg(&work)
                .arg("--code-root")
                .arg(temp.path())
                .env("LOCI_CONFIG", config)
                .env("LOCI_WINDOWS_TERMINAL_SETTINGS", &settings)
                .output()
                .unwrap();
            let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(output.status.success(), "{payload}");
            assert_envelope(&payload);
            assert_eq!(payload["data"]["purpose"], "orchestrator");
            assert_eq!(payload["data"]["agent"], agent);
            assert_eq!(payload["data"]["persist_agent_session"], true);
            assert_eq!(payload["data"]["active_repos"], serde_json::json!([]));
            assert_eq!(payload["data"]["helper_repos"], serde_json::json!([]));
            assert_eq!(payload["data"]["neovim"], false);
            assert_eq!(payload["data"]["yolo"], false);
            assert_eq!(payload["data"]["icon"], "🤖");
            let launch = payload["data"]["effective_launch_command"]
                .as_str()
                .unwrap();
            let session_id = payload["data"]["agent_session_id"].as_str().unwrap();
            if agent == "copilot" {
                assert_eq!(launch, format!("copilot --session-id {session_id}"));
            } else {
                let words = launch.split_whitespace().collect::<Vec<_>>();
                let decode = |flag: &str| {
                    let index = words.iter().position(|word| *word == flag).unwrap();
                    String::from_utf8(
                        base64::engine::general_purpose::STANDARD
                            .decode(words[index + 1])
                            .unwrap(),
                    )
                    .unwrap()
                };
                let start = decode("--start-b64");
                let resume = decode("--resume-b64");
                if agent == "claude" {
                    assert_eq!(start, format!("claude --session-id {session_id}"));
                    assert_eq!(resume, format!("claude --resume {session_id}"));
                } else {
                    assert_eq!(start, "codex");
                    assert_eq!(resume, "codex resume");
                }
            }
            let workspace = work.join(&name);
            assert!(workspace.join("AGENTS.md").is_file());
            assert_eq!(workspace.join("CLAUDE.md").is_file(), agent == "claude");
            let (status, got) = run_lifecycle(&[
                "get",
                &name,
                "--work-root",
                work.to_str().unwrap(),
                "--json",
            ]);
            assert_eq!(status, 0, "{got}");
            assert_eq!(got["data"]["purpose"], "orchestrator");
        }
    }
}

#[test]
fn orchestrator_preset_allows_cli_overrides_and_retains_existing_repositories() {
    let temp = TempDir::new().unwrap();
    git_repository(temp.path(), "app");
    git_repository(temp.path(), "docs");
    let work = temp.path().join("work");
    let work_arg = work.to_str().unwrap();
    let code = temp.path().to_str().unwrap();
    let (status, created) = run_lifecycle(&[
        "new",
        "control",
        "--preset",
        "orchestrator",
        "--no-profile",
        "--active-repo",
        "app",
        "--helper-repo",
        "docs",
        "--helper-mode",
        "copy",
        "--agent",
        "claude",
        "--no-persist-agent-session",
        "--no-agents-file",
        "--icon",
        "custom.ico",
        "--no-terminal-profile",
        "--no-fetch",
        "--work-root",
        work_arg,
        "--code-root",
        code,
        "--json",
    ]);
    assert_eq!(status, 0, "{created}");
    assert_eq!(created["data"]["active_repos"], serde_json::json!(["app"]));
    assert_eq!(created["data"]["helper_repos"], serde_json::json!(["docs"]));
    assert_eq!(created["data"]["persist_agent_session"], false);
    assert_eq!(created["data"]["icon"], "custom.ico");
    assert!(!work.join("control").join("AGENTS.md").exists());
    assert!(!work.join("control").join("CLAUDE.md").exists());
    let (status, repeated) = run_lifecycle(&[
        "new",
        "control",
        "--preset",
        "orchestrator",
        "--no-terminal-profile",
        "--helper-mode",
        "copy",
        "--no-fetch",
        "--work-root",
        work_arg,
        "--code-root",
        code,
        "--json",
    ]);
    assert_eq!(status, 0, "{repeated}");
    assert_eq!(repeated["data"]["active_repos"], serde_json::json!(["app"]));
    assert_eq!(repeated["data"]["purpose"], "orchestrator");
}

#[test]
fn orchestrator_preset_defaults_to_copilot_without_installing_skills() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let output = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args([
            "new",
            "control",
            "--preset",
            "orchestrator",
            "--no-terminal-profile",
            "--work-root",
        ])
        .arg(&work)
        .arg("--code-root")
        .arg(temp.path())
        .arg("--json")
        .env("HOME", temp.path())
        .env("USERPROFILE", temp.path())
        .env(
            "LOCI_WINDOWS_TERMINAL_SETTINGS",
            temp.path().join("settings.json"),
        )
        .output()
        .unwrap();
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{payload}");
    assert_envelope(&payload);
    assert_eq!(payload["data"]["agent"], "copilot");
    for directory in [".copilot", ".claude", ".agents"] {
        assert!(!temp.path().join(directory).exists());
    }
}

#[test]
fn missing_workspace_errors_match_between_get_and_update() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_str().unwrap();
    for command in ["get", "update"] {
        let (status, payload) = run_lifecycle(&[command, "missing", "--work-root", root, "--json"]);
        assert_status(status, 3, &payload);
        assert_eq!(payload["error"]["code"], "workspace_not_found");
    }
}

#[test]
fn update_preserves_terminal_appearance_when_options_are_omitted() {
    let temp = TempDir::new().unwrap();
    git_repository(temp.path(), "app");
    let settings = temp.path().join("terminal.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    let code = temp.path().to_str().unwrap();
    let work = temp.path().join("work");
    let work = work.to_str().unwrap();
    let (status, created) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "new",
            "appearance",
            "--active-repo",
            "app",
            "--no-profile",
            "--no-fetch",
            "--code-root",
            code,
            "--work-root",
            work,
            "--icon",
            "custom.ico",
            "--tab-color",
            "#123456",
            "--allow-app-title",
            "--json",
        ],
    );
    assert_status(status, 0, &created);
    let (status, updated) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "update",
            "appearance",
            "--no-fetch",
            "--code-root",
            code,
            "--work-root",
            work,
            "--json",
        ],
    );
    assert_status(status, 0, &created);
    assert_eq!(updated["data"]["icon"], "custom.ico");
    assert_eq!(updated["data"]["tab_color"], "#123456");
    assert_eq!(updated["data"]["allow_app_title"], true);
    #[cfg(windows)]
    {
        let document: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        let profile = &document["profiles"]["list"][0];
        assert_eq!(profile["icon"], "custom.ico");
        assert_eq!(profile["tabColor"], "#123456");
        assert_eq!(profile["suppressApplicationTitle"], false);
    }
}

#[test]
fn config_json_commands_round_trip_without_lock_files() {
    let temp = TempDir::new().unwrap();
    let config = temp.path().join("profiles.json");

    let (status, initialized) = run_cli(&config, &["config", "init", "--force", "--json"]);
    assert_status(status, 0, &initialized);
    assert_eq!(initialized["command"], "config.init");
    assert_eq!(initialized["schema_version"], 2);
    assert_eq!(initialized["data"]["document"]["schema_version"], 2);

    let (status, set) = run_cli(
        &config,
        &[
            "config",
            "set",
            "profiles.default.agent",
            "copilot",
            "--json",
        ],
    );
    assert_status(status, 0, &set);
    assert_eq!(set["command"], "config.set");
    assert_eq!(
        set["data"]["document"]["profiles"]["default"]["agent"],
        "copilot"
    );

    let (status, shown) = run_cli(&config, &["config", "show", "--json"]);
    assert_status(status, 0, &shown);
    assert_eq!(
        shown["data"]["document"]["profiles"]["default"]["agent"],
        "copilot"
    );
    assert!(fs::read_to_string(&config)
        .unwrap()
        .contains("\"agent\": \"copilot\""));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    let (status, removed) = run_cli(&config, &["config", "reset", "--force", "--json"]);
    assert_eq!(status, 0, "{removed}");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn config_add_creates_and_extends_profiles_without_replacing_existing() {
    let temp = TempDir::new().unwrap();
    let config = temp.path().join("profiles.json");

    // Adding to a config that does not exist yet creates it and becomes the default.
    let (status, added) = run_cli(&config, &["config", "add", "alpha", "--json"]);
    assert_status(status, 0, &added);
    assert_eq!(added["command"], "config.add");
    assert_eq!(added["data"]["document"]["default_profile"], "alpha");
    assert!(added["data"]["document"]["profiles"]["alpha"].is_object());

    // Adding a second profile keeps the first and does not change the default.
    let (status, added) = run_cli(&config, &["config", "add", "beta", "--json"]);
    assert_status(status, 0, &added);
    assert_eq!(added["data"]["document"]["default_profile"], "alpha");
    assert!(added["data"]["document"]["profiles"]["alpha"].is_object());
    assert!(added["data"]["document"]["profiles"]["beta"].is_object());

    // Adding a duplicate name without --force fails.
    let (status, _) = run_cli(&config, &["config", "add", "beta", "--json"]);
    assert_ne!(status, 0);

    // --force allows replacing, and --set-default switches the default profile.
    let (status, added) = run_cli(
        &config,
        &[
            "config",
            "add",
            "beta",
            "--force",
            "--set-default",
            "--json",
        ],
    );
    assert_status(status, 0, &added);
    assert_eq!(added["data"]["document"]["default_profile"], "beta");

    let (status, listed) = run_cli(&config, &["config", "list", "--json"]);
    assert_status(status, 0, &listed);
    let names: Vec<&str> = listed["data"]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["alpha", "beta"]);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn remove_warns_about_dirty_worktrees_and_requires_force_without_a_terminal() {
    let temp = TempDir::new().unwrap();
    let source = git_repository(temp.path(), "app");
    let work = temp.path().join("work");
    let settings = temp.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    let (status, created) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "new",
            "demo",
            "--active-repo",
            "app",
            "--no-profile",
            "--no-fetch",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(status, 0, "{created}");
    let workspace = work.join("demo");
    fs::write(workspace.join("app").join("README"), "uncommitted work\n").unwrap();
    fs::write(workspace.join("app").join("untracked.txt"), "also keep\n").unwrap();
    let registry = workspace.join(".loci").join("nvim-instances");
    fs::create_dir_all(&registry).unwrap();
    fs::write(registry.join("instance.json"), "{}").unwrap();
    fs::write(registry.join("term-instance-2.log"), "log").unwrap();
    let metadata = workspace.join(".loci").join("workspace.json");
    let metadata_before = fs::read(&metadata).unwrap();
    let settings_before = fs::read(&settings).unwrap();
    let (status, rejected) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "remove",
            "demo",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(status, 2, "{rejected}");
    assert_eq!(rejected["error"]["code"], "dirty_worktree");
    assert!(rejected["error"]["message"]
        .as_str()
        .unwrap()
        .contains("app"));
    assert!(rejected["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--force"));
    assert_eq!(fs::read(&metadata).unwrap(), metadata_before);
    assert_eq!(fs::read(&settings).unwrap(), settings_before);
    assert!(workspace.join("app").join("untracked.txt").exists());
    let (status, preview) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "remove",
            "demo",
            "--dry-run",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(status, 0, "{preview}");
    assert_eq!(preview["data"]["removed"], false);
    assert_eq!(preview["data"]["status"], "preview");
    assert_eq!(
        preview["data"]["dirty_worktrees"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        preview["data"]["linked_worktrees"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(fs::read(&metadata).unwrap(), metadata_before);
    assert_eq!(fs::read(&settings).unwrap(), settings_before);
    assert!(workspace.join("app").join("untracked.txt").exists());
    let (status, removed) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "remove",
            "demo",
            "--force",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(status, 0, "{removed}");
    assert!(removed["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning.as_str().unwrap().contains("Uncommitted changes")));
    assert!(!workspace.exists());
    assert_eq!(fs::read_to_string(source.join("README")).unwrap(), "test\n");
    let settings: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert!(settings["profiles"]["list"].as_array().unwrap().is_empty());
}

#[test]
fn remove_previews_and_refuses_user_content_without_force() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let workspace = work.join("demo");
    let script = workspace.join("scripts").join("deploy.sh");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, "keep until confirmed").unwrap();
    let args = [
        "remove",
        "demo",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ];
    let mut preview_args = args.to_vec();
    preview_args.push("--dry-run");
    let (status, preview) = run_lifecycle(&preview_args);
    assert_eq!(status, 0, "{preview}");
    assert_eq!(preview["data"]["status"], "preview");
    let paths = preview["data"]["user_content"].as_array().unwrap();
    assert!(paths.iter().any(|path| {
        let actual = PathBuf::from(path.as_str().unwrap());
        loci::paths::same_identity(&actual, &script).unwrap()
    }));
    let (status, refused) = run_lifecycle(&args);
    assert_eq!(status, 2, "{refused}");
    assert_eq!(refused["error"]["code"], "user_content");
    assert!(refused["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--force"));
    assert_eq!(fs::read_to_string(&script).unwrap(), "keep until confirmed");
    let mut forced_args = args.to_vec();
    forced_args.push("--force");
    let (status, removed) = run_lifecycle(&forced_args);
    assert_eq!(status, 0, "{removed}");
    assert!(!workspace.exists());
}

#[test]
fn update_preview_is_read_only_and_reports_requested_changes() {
    let temp = TempDir::new().unwrap();
    let app = git_repository(temp.path(), "app");
    git_repository(temp.path(), "another");
    let work = temp.path().join("work");
    let (status, created) = run_lifecycle(&[
        "new",
        "demo",
        "--active-repo",
        "app",
        "--no-profile",
        "--no-fetch",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{created}");

    let workspace = work.join("demo");
    let metadata_path = workspace.join(".loci/workspace.json");
    let metadata_before = fs::read(&metadata_path).unwrap();
    let settings_path = workspace.join(".vscode/settings.json");
    let settings_before = fs::read(&settings_path).unwrap();
    let (status, preview) = run_lifecycle(&[
        "update",
        "demo",
        "--add-active-repo",
        "another",
        "--description",
        "preview only",
        "--dry-run",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{preview}");
    assert_eq!(preview["data"]["status"], "preview");
    assert_eq!(
        preview["data"]["active_repositories"]["add"],
        serde_json::json!(["another"])
    );
    assert_eq!(
        preview["data"]["fetch_performed"],
        serde_json::Value::Bool(false)
    );
    assert_eq!(preview["data"]["fields"]["description"], "preview only");
    assert_eq!(fs::read(&metadata_path).unwrap(), metadata_before);
    assert_eq!(fs::read(&settings_path).unwrap(), settings_before);
    assert!(!workspace.join("another").exists());
    let status = Command::new("git")
        .arg("-C")
        .arg(app)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(status.status.success());
    assert!(status.stdout.is_empty());
}

#[test]
fn orphan_report_includes_unverified_local_vscode_profiles_without_mutating_them() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let workspace = work.join("unregistered");
    let settings = workspace.join(".vscode/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let original = br#"{"terminal.integrated.profiles.linux":{"LOCI: old-name":{"path":"sh"}}}"#;
    fs::write(&settings, original).unwrap();
    let (status, report) = run_lifecycle(&[
        "get",
        "--orphaned",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{report}");
    assert_eq!(
        report["data"]["vscode_profiles"][0]["profile"],
        "LOCI: old-name"
    );
    assert_eq!(
        report["data"]["vscode_profiles"][0]["reason"],
        "profile name does not match its containing workspace"
    );
    assert_eq!(fs::read(&settings).unwrap(), original);
}

#[test]
fn remove_deletes_malformed_local_settings_with_workspace() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let (status, created) = run_lifecycle(&[
        "new",
        "demo",
        "--no-active-repos",
        "--no-profile",
        "--no-terminal-profile",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{created}");
    let workspace = work.join("demo");
    let settings = workspace.join(".vscode").join("settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, "not JSON").unwrap();
    let (status, failed) = run_lifecycle(&[
        "remove",
        "demo",
        "--force",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{failed}");
    assert_eq!(failed["data"]["status"], "removed");
    assert!(!workspace.exists());
    let (status, retried) = run_lifecycle(&[
        "remove",
        "demo",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{retried}");
    assert_eq!(retried["data"]["status"], "not_found");
    assert!(!workspace.exists());
}

#[cfg(windows)]
#[test]
fn remove_preflights_external_settings_before_deleting_any_contents() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let workspace = work.join("demo");
    fs::create_dir_all(workspace.join(".loci")).unwrap();
    fs::write(
        workspace.join(".loci").join("workspace.json"),
        "invalid metadata",
    )
    .unwrap();
    fs::write(workspace.join("notes.txt"), "must survive refusal").unwrap();
    let settings = temp.path().join("terminal.json");
    fs::write(&settings, "invalid settings").unwrap();
    let args = [
        "remove",
        "demo",
        "--force",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ];
    let (status, failed) = run_lifecycle_with_terminal_settings(&settings, &args);
    assert_eq!(status, 2, "{failed}");
    assert_eq!(failed["error"]["code"], "invalid_settings");
    assert_eq!(
        fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "must survive refusal"
    );
    assert_eq!(fs::read_to_string(&settings).unwrap(), "invalid settings");
    let guid = loci::integrations::windows_terminal::profile_guid("LOCI: demo");
    fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({
            "defaultProfile": guid,
            "profiles": {"list": [{"guid":guid,"name":"LOCI: demo","startingDirectory":workspace}]},
            "theme": "dark"
        }))
        .unwrap(),
    )
    .unwrap();
    let (status, removed) = run_lifecycle_with_terminal_settings(&settings, &args);
    assert_eq!(status, 0, "{removed}");
    assert_eq!(removed["data"]["status"], "removed");
    assert!(!workspace.exists());
    let settings: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(settings["theme"], "dark");
    assert!(settings["profiles"]["list"].as_array().unwrap().is_empty());
    assert!(settings.get("defaultProfile").is_none());
}

#[test]
fn remove_distinguishes_removed_directory_from_absent_workspace() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let workspace = work.join("demo");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("notes.txt"), "unrelated content").unwrap();
    let args = [
        "remove",
        "demo",
        "--force",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ];
    let (status, removed) = run_lifecycle(&args);
    assert_eq!(status, 0, "{removed}");
    assert_eq!(removed["data"]["removed"], true);
    assert_eq!(removed["data"]["status"], "removed");
    assert_same_path(&removed["data"]["workspace"], &workspace);
    assert!(!workspace.exists());
    let (status, absent) = run_lifecycle(&args);
    assert_eq!(status, 0, "{absent}");
    assert_eq!(absent["data"]["removed"], false);
    assert_eq!(absent["data"]["status"], "not_found");
}

#[test]
fn remove_rejects_conflicting_remote_and_local_branch_flags() {
    let temp = TempDir::new().unwrap();
    let (status, result) = run_lifecycle(&[
        "remove",
        "demo",
        "--delete-remote-branch",
        "--no-delete-branch",
        "--work-root",
        temp.path().join("work").to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 2, "{result}");
    assert_eq!(result["error"]["code"], "invalid_arguments");
    assert!(result["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--delete-remote-branch"));
}

#[test]
fn remove_reports_structured_blocker_details() {
    let temp = TempDir::new().unwrap();
    let work_root = temp.path();
    let protected = work_root.join("code");
    fs::create_dir_all(protected.join("source")).unwrap();
    let (status, result) = run_lifecycle(&[
        "remove",
        "code",
        "--work-root",
        work_root.to_str().unwrap(),
        "--code-root",
        protected.join("source").to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 6, "{result}");
    assert_eq!(result["error"]["code"], "removal_blocked");
    assert_same_path(&result["error"]["details"]["path"], &protected);
    assert!(result["error"]["details"]["reason"].is_string());
    assert!(result["error"]["details"]["remediation"].is_string());
}

#[test]
fn lifecycle_progress_is_on_stderr_and_quiet_and_json_suppress_it() {
    for mode in ["human", "quiet", "json"] {
        let temp = TempDir::new().unwrap();
        let source = git_repository(temp.path(), "app");
        let helper = temp.path().join("docs");
        fs::create_dir_all(helper.join("nested")).unwrap();
        fs::write(helper.join("nested").join("README"), "helper").unwrap();
        fs::create_dir_all(temp.path().join("extra")).unwrap();
        fs::write(temp.path().join("extra").join("README"), "another helper").unwrap();
        assert!(Command::new("git")
            .arg("-C")
            .arg(&source)
            .args(["remote", "add", "origin"])
            .arg(&source)
            .status()
            .unwrap()
            .success());
        let work = temp.path().join("work");
        let flag = match mode {
            "quiet" => vec!["--quiet"],
            "json" => vec!["--json"],
            _ => Vec::new(),
        };
        let mut create = vec![
            "new",
            "demo",
            "--no-profile",
            "--no-terminal-profile",
            "--active-repo",
            "app",
            "--helper-repo",
            "docs",
            "--helper-mode",
            "copy",
            "--base-ref",
            "HEAD",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
        ];
        create.extend(&flag);
        let output = run_lifecycle_output(&create);
        assert!(output.status.success(), "{:?}", output.stderr);
        let stderr = String::from_utf8(output.stderr).unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        if mode == "human" {
            for phase in [
                "Preparing workspace creation",
                "Fetching",
                "Creating worktree",
                "Copying helper",
                "Hashing helper",
                "entries processed",
                "Saving workspace metadata",
            ] {
                assert!(stderr.contains(phase), "{phase}: {stderr}");
                assert!(!stdout.contains(phase), "{stdout}");
            }
            for label in ["Copying helper", "Hashing helper"] {
                assert!(
                    stderr
                        .lines()
                        .any(|line| line.starts_with(label)
                            && line.ends_with(": 3 entries processed")),
                    "{stderr}"
                );
            }
            assert!(stdout.contains("Created workspace: demo"));
        } else {
            assert!(stderr.is_empty(), "{mode}: {stderr}");
            if mode == "json" {
                let payload: Value = serde_json::from_str(&stdout).unwrap();
                assert_envelope(&payload);
                assert_eq!(payload["success"], true);
            } else {
                assert!(stdout.contains("Created workspace: demo"));
            }
        }
        assert!(!stderr.contains('\u{1b}'));

        let mut update = vec![
            "update",
            "demo",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
            "--no-fetch",
            "--remove-helper-repo",
            "docs",
            "--add-helper-repo",
            "extra",
        ];
        update.extend(&flag);
        let output = run_lifecycle_output(&update);
        assert!(output.status.success(), "{:?}", output.stderr);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            stderr.contains("Preparing workspace update"),
            mode == "human"
        );
        assert!(!stderr.contains("Fetching"), "{stderr}");
        assert!(!work.join("demo").join("helpers").join("docs").exists());
        assert!(work
            .join("demo")
            .join("helpers")
            .join("extra")
            .join("README")
            .exists());
        if mode == "human" {
            assert!(stderr.contains("Hashing helper"), "{stderr}");
            assert!(stderr.contains("Copying helper"), "{stderr}");
            assert!(stderr.contains("Deleting files"), "{stderr}");
        }
        if mode == "json" {
            assert!(stderr.is_empty(), "{stderr}");
            assert_envelope(&serde_json::from_slice::<Value>(&output.stdout).unwrap());
        }

        let mut preview = vec![
            "remove",
            "demo",
            "--dry-run",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
        ];
        preview.extend(&flag);
        let output = run_lifecycle_output(&preview);
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(work.join("demo").join("app").exists());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.contains("Scanning workspace"), mode == "human");
        assert!(!stderr.contains("Staging workspace"));
        assert!(!stderr.contains("Deleting files"));
        if mode == "json" {
            assert!(stderr.is_empty(), "{stderr}");
            assert_envelope(&serde_json::from_slice::<Value>(&output.stdout).unwrap());
        } else {
            assert!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .contains("Dry run"),
                "{mode}"
            );
        }

        let mut remove = vec![
            "remove",
            "demo",
            "--force",
            "--no-delete-branch",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
        ];
        remove.extend(&flag);
        let output = run_lifecycle_output(&remove);
        assert!(output.status.success(), "{:?}", output.stderr);
        let stderr = String::from_utf8(output.stderr).unwrap();
        if mode == "human" {
            assert_eq!(
                stderr
                    .lines()
                    .filter(|line| line.starts_with("Scanning workspace") && line.ends_with("..."))
                    .count(),
                1,
                "{stderr}"
            );
            assert_eq!(
                stderr
                    .lines()
                    .filter(|line| line.starts_with("Checking changes in"))
                    .count(),
                1,
                "{stderr}"
            );
            for phase in [
                "Scanning workspace",
                "entries processed",
                "Staging worktree",
                "Removing worktree",
                "Deleting files",
                "Finalizing workspace removal",
            ] {
                assert!(stderr.contains(phase), "{phase}: {stderr}");
            }
        } else if mode == "json" {
            assert!(stderr.is_empty(), "{stderr}");
            assert_envelope(&serde_json::from_slice::<Value>(&output.stdout).unwrap());
        } else {
            assert!(!stderr.contains("Scanning workspace"), "{stderr}");
            assert!(!stderr.contains("Deleting files"), "{stderr}");
        }
        assert!(!stderr.contains('\u{1b}'));
        assert!(!work.join("demo").exists());
    }
}

#[test]
fn quiet_keeps_warnings_errors_results_and_removal_confirmation_requirements() {
    let temp = TempDir::new().unwrap();
    let source = git_repository(temp.path(), "app");
    let work = temp.path().join("work");
    let output = run_lifecycle_output(&[
        "new",
        "demo",
        "--active-repo",
        "app",
        "--no-profile",
        "--no-fetch",
        "--no-terminal-profile",
        "--quiet",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{:?}", output.stderr);
    let workspace = work.join("demo");
    fs::write(workspace.join("AGENTS.md"), "user edits").unwrap();
    let output = run_lifecycle_output(&[
        "update",
        "demo",
        "--quiet",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{:?}", output.stderr);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("warning:"), "{stderr}");
    assert!(
        stderr.contains("preserving unowned or modified generated file"),
        "{stderr}"
    );
    assert!(!stderr.contains("Preparing workspace"), "{stderr}");
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("Updated workspace: demo"));
    fs::write(workspace.join("app").join("dirty.txt"), "uncommitted").unwrap();
    let output = run_lifecycle_output(&[
        "remove",
        "demo",
        "--quiet",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("confirm removal"), "{stderr}");
    assert!(!stderr.contains("Scanning workspace"), "{stderr}");
    assert!(workspace.exists());
    assert!(source.exists());

    for command in ["new", "update"] {
        let mut args = vec![
            command,
            "invalid/name",
            "--quiet",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
        ];
        if command == "new" {
            args.extend(["--no-profile", "--no-active-repos", "--no-terminal-profile"]);
        }
        let output = run_lifecycle_output(&args);
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!stderr.is_empty());
        assert!(!stderr.contains("Preparing workspace"));
    }
}

#[test]
fn json_lifecycle_failures_never_emit_progress() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    for command in ["new", "update", "remove"] {
        let output = run_lifecycle_output(&[
            command,
            "invalid/name",
            "--work-root",
            work.to_str().unwrap(),
            "--json",
        ]);
        assert!(!output.status.success());
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_envelope(&payload);
        assert_eq!(payload["success"], false);
    }
}

#[test]
fn failed_creation_reports_rollback_without_success_output() {
    let temp = TempDir::new().unwrap();
    git_repository(temp.path(), "app");
    let work = temp.path().join("work");
    let output = run_lifecycle_output(&[
        "new",
        "demo",
        "--active-repo",
        "app",
        "--no-profile",
        "--no-fetch",
        "--no-terminal-profile",
        "--base-ref",
        "missing-fixture-ref",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("Rolling back incomplete workspace changes"),
        "{stderr}"
    );
    assert!(!stderr.contains("Fetching"), "{stderr}");
    assert!(!String::from_utf8(output.stdout)
        .unwrap()
        .contains("Created workspace"));
    assert!(!work.join("demo").exists());
}

#[test]
fn update_list_only_v9_metadata_reports_missing_helper_path_in_json() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let workspace = work.join("demo");
    let path = loci::store::metadata_path(&workspace);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "schema_version": 9,
        "name": "demo",
        "path": workspace,
        "branch": "demo",
        "active_repos": [],
        "helper_repos": ["missing-helper"],
        "helper_mode": "junction",
        "repositories": [],
        "generated_files": {}
    }))
    .unwrap();
    fs::write(&path, &bytes).unwrap();
    let (status, result) = run_lifecycle(&[
        "update",
        "demo",
        "--work-root",
        work.to_str().unwrap(),
        "--json",
    ]);
    assert_ne!(status, 0, "{result}");
    let message = result["error"]["message"].as_str().unwrap();
    assert!(message.contains("inspect legacy helper"), "{message}");
    assert!(message.contains("missing-helper"), "{message}");
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn workspace_metadata_compatibility_preserves_versions_and_reports_requirements() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let workspace = work.join("demo");
    let path = loci::store::metadata_path(&workspace);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut document = serde_json::json!({
        "schema_version": 10,
        "min_reader_version": 9,
        "name": "demo",
        "path": workspace,
        "branch": "demo",
        "active_repos": [],
        "helper_repos": [],
        "future_option": {"Name": "unchanged"}
    });
    let bytes = serde_json::to_vec(&document).unwrap();
    fs::write(&path, &bytes).unwrap();
    let (status, result) = run_lifecycle(&[
        "get",
        "demo",
        "--work-root",
        work.to_str().unwrap(),
        "--json",
    ]);
    assert_status(status, 0, &result);
    assert_eq!(result["data"]["schema_version"], 10);
    assert_eq!(fs::read(&path).unwrap(), bytes);

    let (status, result) = run_lifecycle(&[
        "update",
        "demo",
        "--work-root",
        work.to_str().unwrap(),
        "--json",
    ]);
    assert_status(status, 0, &result);
    let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["schema_version"], 10);
    assert_eq!(saved["min_reader_version"], 9);
    assert_eq!(saved["future_option"], document["future_option"]);

    document["min_reader_version"] = 10.into();
    let bytes = serde_json::to_vec(&document).unwrap();
    fs::write(&path, &bytes).unwrap();
    for command in ["get", "update", "open"] {
        let (status, result) = run_lifecycle(&[
            command,
            "demo",
            "--work-root",
            work.to_str().unwrap(),
            "--json",
        ]);
        assert_ne!(status, 0, "{result}");
        let message = result["error"]["message"].as_str().unwrap();
        assert!(message.contains("requires reader version 10"), "{message}");
        assert!(message.contains("workspace.json"), "{message}");
        assert!(!message.contains("workspace not found"), "{message}");
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    let (status, result) = run_lifecycle(&["get", "--work-root", work.to_str().unwrap(), "--json"]);
    assert_status(status, 0, &result);
    assert_eq!(result["data"], serde_json::json!([]));
    assert!(result["warnings"][0]
        .as_str()
        .unwrap()
        .contains("requires reader version 10"));
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn get_lists_valid_workspaces_and_warns_about_invalid_metadata() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let valid = work.join("valid");
    let invalid = work.join("invalid");
    fs::create_dir_all(valid.join(".loci")).unwrap();
    fs::create_dir_all(invalid.join(".loci")).unwrap();
    fs::write(
        valid.join(".loci").join("workspace.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 9,
            "name": "valid",
            "path": valid,
            "branch": "valid",
            "active_repos": [],
            "helper_repos": []
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        invalid.join(".loci").join("workspace.json"),
        r#"{"name":"invalid","path":"invalid","branch":"invalid","active_repos":[],"helper_repos":[]}"#,
    )
    .unwrap();

    let (status, result) = run_lifecycle(&[
        "get",
        "--detailed",
        "--work-root",
        work.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{result}");
    assert_eq!(result["data"].as_array().unwrap().len(), 1);
    assert_eq!(result["data"][0]["name"], "valid");
    assert_eq!(result["warnings"].as_array().unwrap().len(), 1);
    assert!(result["warnings"][0].as_str().unwrap().contains("invalid"));

    let output = run_lifecycle_output(&["get", "--work-root", work.to_str().unwrap()]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.starts_with("Name  | Branch"));
    assert!(stdout.contains("valid | valid"));
    assert!(!stdout.contains('{'));
    assert!(stderr.contains("warning:"));
    assert!(stderr.contains("invalid"));
}

#[test]
fn get_human_output_uses_tables_and_named_sections() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let workspace = work.join("demo");
    fs::create_dir_all(workspace.join(".loci")).unwrap();
    fs::write(
        workspace.join(".loci").join("workspace.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 9,
            "name": "demo",
            "path": workspace,
            "branch": "feature/demo",
            "active_repos": ["app", "api"],
            "helper_repos": ["docs"],
            "agent": "copilot",
            "updated_at": "2026-09-14T00:00:00Z"
        }))
        .unwrap(),
    )
    .unwrap();

    let output = run_lifecycle_output(&["get", "--work-root", work.to_str().unwrap()]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with(
        "Name | Branch       | Active | Helpers | Agent   | Updated              | Path"
    ));
    assert!(
        stdout.contains("demo | feature/demo | 2      | 1       | copilot | 2026-09-14T00:00:00Z")
    );
    assert!(!stdout.contains('{'));

    let output = run_lifecycle_output(&[
        "get",
        "demo",
        "--detailed",
        "--work-root",
        work.to_str().unwrap(),
    ]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Workspace\nField"));
    assert!(stdout.contains("Repositories\nRole"));
    assert!(stdout.contains("Dirty"));
    assert!(stdout.contains("Unpushed"));
    assert!(stdout.contains("Agent and launch\nField"));
    assert!(stdout.contains("Integrations\nField"));
    assert!(stdout.contains("Terminal profile"));
    assert!(!stdout.contains('{'));

    let output =
        run_lifecycle_output(&["get", "--detailed", "--work-root", work.to_str().unwrap()]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("Name | Branch"));
    assert!(stdout.contains("\n\nWorkspace\nField"));
    assert!(stdout.contains("Repositories\nRole"));
}

#[test]
fn get_human_output_reports_an_empty_inventory() {
    let temp = TempDir::new().unwrap();
    let output = run_lifecycle_output(&["get", "--work-root", temp.path().to_str().unwrap()]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "No workspaces found.\n"
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn remove_checks_dirty_worktrees_without_relying_on_metadata() {
    for metadata_state in ["inconsistent", "missing", "malformed"] {
        let temp = TempDir::new().unwrap();
        git_repository(temp.path(), "app");
        let work = temp.path().join("work");
        let (status, created) = run_lifecycle(&[
            "new",
            "demo",
            "--no-profile",
            "--active-repo",
            "app",
            "--no-fetch",
            "--no-terminal-profile",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(status, 0, "{created}");
        let workspace = work.join("demo");
        let metadata = workspace.join(".loci").join("workspace.json");
        if metadata_state == "missing" {
            fs::remove_file(&metadata).unwrap();
        } else if metadata_state == "malformed" {
            fs::write(&metadata, "broken metadata").unwrap();
        } else {
            let mut document: Value =
                serde_json::from_slice(&fs::read(&metadata).unwrap()).unwrap();
            document["active_repos"] = serde_json::json!([]);
            document["repositories"] = serde_json::json!([]);
            document["generated_files"] = serde_json::json!({});
            fs::write(&metadata, serde_json::to_vec(&document).unwrap()).unwrap();
        }
        let metadata_before = fs::read(&metadata).ok();
        let guidance_before = fs::read(workspace.join("AGENTS.md")).unwrap();
        fs::write(workspace.join("app").join("README"), "keep this edit\n").unwrap();
        for _ in 0..2 {
            let (status, refused) = run_lifecycle(&[
                "remove",
                "demo",
                "--work-root",
                work.to_str().unwrap(),
                "--code-root",
                temp.path().to_str().unwrap(),
                "--json",
            ]);
            assert_ne!(status, 0, "{refused}");
            assert_eq!(refused["success"], false);
            assert_eq!(status, 2, "{refused}");
            assert_eq!(refused["error"]["code"], "dirty_worktree");
            assert!(
                refused["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("app"),
                "{refused}"
            );
            assert_eq!(fs::read(&metadata).ok(), metadata_before);
            assert_eq!(
                fs::read(workspace.join("AGENTS.md")).unwrap(),
                guidance_before
            );
            assert!(workspace.join("app").join(".git").is_file());
            assert_eq!(
                fs::read_to_string(workspace.join("app").join("README")).unwrap(),
                "keep this edit\n"
            );
        }
        let (status, removed) = run_lifecycle(&[
            "remove",
            "demo",
            "--force",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(status, 0, "{removed}");
        assert_eq!(removed["data"]["status"], "removed");
        assert!(!workspace.exists());
        assert!(temp.path().join("app").join(".git").is_dir());
        let (status, absent) = run_lifecycle(&[
            "remove",
            "demo",
            "--work-root",
            work.to_str().unwrap(),
            "--code-root",
            temp.path().to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(status, 0, "{absent}");
        assert_eq!(absent["data"]["status"], "not_found");
    }
}

#[test]
fn no_active_repos_creates_empty_workspace_and_supports_later_additions() {
    let temp = TempDir::new().unwrap();
    git_repository(temp.path(), "app");
    let work = temp.path().join("work");
    let code = temp.path().to_str().unwrap();
    let work_arg = work.to_str().unwrap();
    let (status, rejected) = run_lifecycle(&[
        "new",
        "scratch",
        "--no-profile",
        "--no-terminal-profile",
        "--work-root",
        work_arg,
        "--code-root",
        code,
        "--json",
    ]);
    assert_status(status, 2, &rejected);
    assert!(rejected["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--no-active-repos"));
    let (status, created) = run_lifecycle(&[
        "new",
        "scratch",
        "--no-active-repos",
        "--no-profile",
        "--no-terminal-profile",
        "--agent",
        "copilot",
        "--work-root",
        work_arg,
        "--code-root",
        code,
        "--json",
    ]);
    assert_eq!(status, 0, "{created}");
    assert_eq!(created["data"]["active_repos"], serde_json::json!([]));
    assert!(work.join("scratch").join("AGENTS.md").is_file());
    let (status, got) = run_lifecycle(&["get", "scratch", "--work-root", work_arg, "--json"]);
    assert_eq!(status, 0, "{created}");
    assert_eq!(got["data"]["active_repos"], serde_json::json!([]));
    let (status, updated) = run_lifecycle(&[
        "update",
        "scratch",
        "--add-active-repo",
        "app",
        "--no-fetch",
        "--code-root",
        code,
        "--work-root",
        work_arg,
        "--json",
    ]);
    assert_eq!(status, 0, "{created}");
    assert_eq!(updated["data"]["active_repos"], serde_json::json!(["app"]));
    let (status, rejected) = run_lifecycle(&[
        "new",
        "scratch",
        "--no-active-repos",
        "--no-profile",
        "--no-terminal-profile",
        "--code-root",
        code,
        "--work-root",
        work_arg,
        "--json",
    ]);
    assert_eq!(status, 2, "{rejected}");
    assert!(work.join("scratch").join("app").join(".git").exists());
}

#[test]
fn no_active_repos_overrides_profile_active_list_but_keeps_helpers() {
    let temp = TempDir::new().unwrap();
    git_repository(temp.path(), "docs");
    let config = temp.path().join("profiles.json");
    fs::write(&config, r#"{"schema_version":2,"default_profile":"default","profiles":{"default":{"active_repos":["does-not-exist"],"helper_repos":["docs"],"helper_mode":"copy"}}}"#).unwrap();
    let work = temp.path().join("work");
    let (status, created) = run_lifecycle(&[
        "new",
        "scratch",
        "--no-active-repos",
        "--config",
        config.to_str().unwrap(),
        "--no-terminal-profile",
        "--code-root",
        temp.path().to_str().unwrap(),
        "--work-root",
        work.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{created}");
    assert_eq!(created["data"]["active_repos"], serde_json::json!([]));
    assert_eq!(created["data"]["helper_repos"], serde_json::json!(["docs"]));
    assert!(work
        .join("scratch")
        .join("helpers")
        .join("docs")
        .join("README")
        .exists());
    let (status, removed) = run_lifecycle(&[
        "remove",
        "scratch",
        "--work-root",
        work.to_str().unwrap(),
        "--code-root",
        temp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(status, 0, "{removed}");
    assert!(!work.join("scratch").exists());
}

#[test]
fn no_active_repos_rejects_explicit_active_repository() {
    let output = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args([
            "new",
            "scratch",
            "--no-active-repos",
            "--active-repo",
            "app",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_envelope(&payload);
    assert_eq!(payload["success"], false);
}

#[test]
fn lifecycle_json_commands_use_workspace_service() {
    let temp = TempDir::new().unwrap();
    let source = git_repository(temp.path(), "app");
    git_repository(temp.path(), "extra");
    let code_root = temp.path().to_string_lossy().to_string();
    let work_root = temp.path().join("work").to_string_lossy().to_string();

    let (status, created) = run_lifecycle(&[
        "new",
        "demo",
        "--no-profile",
        "--no-fetch",
        "--active-repo",
        "app",
        "--code-root",
        &code_root,
        "--work-root",
        &work_root,
        "--agent",
        "copilot",
        "--model",
        "gpt-5.3-codex",
        "--yolo",
        "--neovim",
        "--json",
    ]);
    assert_eq!(status, 0, "{created}");
    assert_eq!(created["command"], "new");
    assert_eq!(created["schema_version"], 2);
    assert_eq!(created["data"]["name"], "demo");
    assert_eq!(created["data"]["model"], "gpt-5.3-codex");
    assert_eq!(
        created["data"]["launch_command"],
        "copilot --yolo --model gpt-5.3-codex"
    );
    assert!(source.join(".git").exists());

    let (status, updated) = run_lifecycle(&[
        "update",
        "demo",
        "--no-fetch",
        "--add-active-repo",
        "extra",
        "--code-root",
        &code_root,
        "--work-root",
        &work_root,
        "--json",
    ]);
    assert_eq!(status, 0, "{updated}");
    assert_eq!(updated["command"], "update");
    assert_eq!(updated["data"]["active_repos"][0], "app");
    assert_eq!(updated["data"]["active_repos"][1], "extra");
    assert_eq!(updated["data"]["agent"], "copilot");
    assert_eq!(updated["data"]["yolo"], true);
    assert_eq!(updated["data"]["neovim"], true);

    let (status, listed) = run_lifecycle(&["get", "--work-root", &work_root, "--json"]);
    assert_eq!(status, 0, "{listed}");
    assert_eq!(listed["data"][0]["name"], "demo");

    let (status, detailed) = run_lifecycle(&[
        "get",
        "demo",
        "--work-root",
        &work_root,
        "--detailed",
        "--json",
    ]);
    assert_eq!(status, 0, "{detailed}");
    assert!(detailed["data"]["repositories"].is_array());

    let (status, removed) = run_lifecycle(&[
        "remove",
        "demo",
        "--work-root",
        &work_root,
        "--force",
        "--json",
    ]);
    assert_eq!(status, 0, "{removed}");
    assert_eq!(removed["data"]["removed"], true);
    assert!(!temp.path().join("work/demo").exists());
}

#[test]
fn repository_role_conflict_checks_resolved_paths_before_creation() {
    let temp = TempDir::new().unwrap();
    let source = git_repository(temp.path(), "app");
    let config = temp.path().join("profiles.json");
    fs::write(
        &config,
        r#"{"schema_version":2,"default_profile":"default","profiles":{"default":{"active_repos":["app"]}}}"#,
    )
    .unwrap();
    let code_root = temp.path().to_string_lossy().to_string();
    let work_root = temp.path().join("work").to_string_lossy().to_string();
    let helper = source.to_string_lossy().to_string();

    let (status, failure) = run_lifecycle(&[
        "new",
        "conflict",
        "--config",
        config.to_str().unwrap(),
        "--helper-repo",
        &helper,
        "--code-root",
        &code_root,
        "--work-root",
        &work_root,
        "--json",
    ]);
    assert_status(status, 2, &failure);
    assert!(!failure["success"].as_bool().unwrap());
    assert!(!temp.path().join("work/conflict").exists());
}

#[cfg(windows)]
#[test]
fn remove_cleans_terminal_profile_when_workspace_folder_is_missing() {
    let temp = TempDir::new().unwrap();
    git_repository(temp.path(), "app");
    let settings = temp.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    let code_root = temp.path().to_string_lossy().to_string();
    let work_root = temp.path().join("work").to_string_lossy().to_string();

    let (status, created) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "new",
            "orphaned",
            "--no-profile",
            "--no-fetch",
            "--active-repo",
            "app",
            "--code-root",
            &code_root,
            "--work-root",
            &work_root,
            "--json",
        ],
    );
    assert_status(status, 0, &created);
    assert_eq!(created["data"]["name"], "orphaned");
    fs::remove_dir_all(temp.path().join("work/orphaned")).unwrap();

    let (status, removed) = run_lifecycle_with_terminal_settings(
        &settings,
        &["remove", "orphaned", "--work-root", &work_root, "--json"],
    );
    assert_status(status, 0, &removed);
    assert_eq!(removed["data"]["removed"], true);
    let settings_text = fs::read_to_string(settings).unwrap();
    assert!(!settings_text.contains("LOCI: orphaned"));
}

#[test]
fn profile_values_flow_into_workspace_metadata_without_persisting_profile_name() {
    let temp = TempDir::new().unwrap();
    let source = git_repository(temp.path(), "app");
    let config = temp.path().join("profiles.json");
    fs::write(
        &config,
        r#"{
          "schema_version": 2,
          "default_profile": "shared",
          "profiles": {
            "shared": {
              "branch": "profile-branch",
              "shell": "bash",
              "agent": "copilot",
              "model": "gpt-5.3-codex",
              "agency": true,
              "yolo": true,
              "work_item": "WORK-123",
              "helper_mode": "copy"
            }
          }
        }"#,
    )
    .unwrap();
    let code_root = temp.path().to_string_lossy().to_string();
    let work_root = temp.path().join("work").to_string_lossy().to_string();

    let (status, created) = run_lifecycle(&[
        "new",
        "profiled",
        "--config",
        config.to_str().unwrap(),
        "--no-fetch",
        "--active-repo",
        "app",
        "--code-root",
        &code_root,
        "--work-root",
        &work_root,
        "--json",
    ]);
    assert_status(status, 0, &created);
    assert_eq!(created["data"]["branch"], "profile-branch");
    assert_eq!(created["data"]["shell"], "bash");
    assert_eq!(created["data"]["agent"], "copilot");
    assert_eq!(created["data"]["model"], "gpt-5.3-codex");
    assert_eq!(
        created["data"]["launch_command"],
        "agency copilot --yolo --model gpt-5.3-codex"
    );
    assert_eq!(created["data"]["agency"], true);
    assert_eq!(created["data"]["yolo"], true);
    assert_eq!(created["data"]["work_item"], "WORK-123");
    assert!(created["data"].get("profile").is_none());
    assert!(source.join(".git").exists());
}

#[cfg(windows)]
#[test]
fn new_json_applies_windows_terminal_profile_to_injected_settings() {
    let temp = TempDir::new().unwrap();
    let source = git_repository(temp.path(), "app");
    let settings = temp.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    let code_root = temp.path().to_string_lossy().to_string();
    let work_root = temp.path().join("work").to_string_lossy().to_string();

    let (status, created) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "new",
            "demo",
            "--no-profile",
            "--no-fetch",
            "--active-repo",
            "app",
            "--shell",
            "pwsh",
            "--code-root",
            &code_root,
            "--work-root",
            &work_root,
            "--json",
        ],
    );
    assert_status(status, 0, &created);
    assert_eq!(created["success"], true);
    let document: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    let profiles = document["profiles"]["list"].as_array().unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0]["name"], "LOCI: demo");
    assert!(source.join(".git").exists());
}

#[test]
fn no_terminal_profile_keeps_settings_fixture_untouched_and_skips_vscode() {
    let temp = TempDir::new().unwrap();
    let source = git_repository(temp.path(), "app");
    let settings = temp.path().join("settings.json");
    let original = r#"{"theme":"dark","profiles":{"list":[]}}"#;
    fs::write(&settings, original).unwrap();
    let code_root = temp.path().to_string_lossy().to_string();
    let work_root = temp.path().join("work").to_string_lossy().to_string();

    let (status, created) = run_lifecycle_with_terminal_settings(
        &settings,
        &[
            "new",
            "demo",
            "--no-profile",
            "--no-terminal-profile",
            "--no-fetch",
            "--active-repo",
            "app",
            "--code-root",
            &code_root,
            "--work-root",
            &work_root,
            "--json",
        ],
    );
    assert_status(status, 0, &created);
    assert_eq!(created["success"], true);
    assert_eq!(fs::read_to_string(&settings).unwrap(), original);
    assert!(!temp.path().join("work/demo/.vscode/settings.json").exists());
    assert!(source.join(".git").exists());
}

#[test]
fn no_agents_file_preserves_existing_file_on_update() {
    let temp = TempDir::new().unwrap();
    let source = git_repository(temp.path(), "app");
    let code_root = temp.path().to_string_lossy().to_string();
    let work_root = temp.path().join("work").to_string_lossy().to_string();

    let (status, created) = run_lifecycle(&[
        "new",
        "demo",
        "--no-profile",
        "--no-terminal-profile",
        "--no-fetch",
        "--active-repo",
        "app",
        "--code-root",
        &code_root,
        "--work-root",
        &work_root,
        "--json",
    ]);
    assert_status(status, 0, &created);
    assert_eq!(created["success"], true);

    let agents = temp.path().join("work/demo/AGENTS.md");
    fs::write(&agents, "# User guidance\n\nDo not replace me.\n").unwrap();
    let original = fs::read_to_string(&agents).unwrap();

    let (status, updated) = run_lifecycle(&[
        "update",
        "demo",
        "--no-agents-file",
        "--no-fetch",
        "--code-root",
        &code_root,
        "--work-root",
        &work_root,
        "--json",
    ]);
    assert_status(status, 0, &updated);
    assert_eq!(updated["success"], true);
    assert_eq!(fs::read_to_string(agents).unwrap(), original);
    assert!(source.join(".git").exists());
}
