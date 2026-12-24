use loci::{
    helpers::{add_helper, remove_helper},
    integrations::{wrap_command_for_shell, LaunchProfile, VsCodeIntegration},
    model::HelperMode,
    neovim::{write_layout, LAYOUT_FILE},
    profile::{self, Profile, ProfileDocument},
    session::{read_marker, run_persistent_session},
};
#[cfg(windows)]
use std::path::PathBuf;
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

#[cfg(windows)]
fn create_directory_junction(destination: &Path, source: &Path) {
    use std::os::windows::process::CommandExt;

    let command = format!(
        r#" /C mklink /J "{}" "{}""#,
        destination.display(),
        source.display()
    );
    let output = Command::new("cmd").raw_arg(&command).output().unwrap();
    assert!(
        output.status.success(),
        "failed to create directory junction with {command:?}\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn profile(directory: &Path, shell: &str, launch: &str) -> LaunchProfile {
    LaunchProfile {
        name: "LOCI: test".into(),
        starting_directory: directory.to_owned(),
        shell_executable: shell.into(),
        launch_command: launch.into(),
        tab_title: String::new(),
        icon: String::new(),
        tab_color: String::new(),
        suppress_app_title: true,
    }
}

#[test]
fn vscode_uses_workspace_fixture_and_preserves_settings_on_each_platform() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    let settings = workspace.join(".vscode/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, r#"{"editor.tabSize":2}"#).unwrap();

    for (platform, os_name, shell) in [
        ("win32", "nt", "pwsh.exe"),
        ("linux", "posix", "bash"),
        ("darwin", "posix", "/bin/zsh"),
    ] {
        let integration = VsCodeIntegration {
            platform: Some(platform.into()),
            os_name: Some(os_name.into()),
        };
        assert!(
            integration
                .apply(&profile(&workspace, shell, "echo hello"))
                .applied
        );
        let document: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(document["editor.tabSize"], 2);
        assert!(document[integration_key(platform)]["LOCI: test"].is_object());
    }
}

#[test]
fn vscode_bash_preserves_launch_command_and_quotes_external_paths() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    let integration = VsCodeIntegration {
        platform: Some("linux".into()),
        os_name: Some("posix".into()),
    };
    let profile = profile(
        &workspace,
        r"\\?\C:\Program Files\Git\bin\bash.exe",
        "copilot --resume",
    );

    assert!(integration.apply(&profile).applied);
    let document: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(workspace.join(".vscode/settings.json")).unwrap())
            .unwrap();
    let created = &document["terminal.integrated.profiles.linux"]["LOCI: test"];
    assert_eq!(created["path"], r"C:\Program Files\Git\bin\bash.exe");
    let command = created["args"][1].as_str().unwrap();
    assert!(command.contains("copilot --resume"));
    assert!(command.contains(r"exec 'C:\Program Files\Git\bin\bash.exe'"));

    let wrapped =
        wrap_command_for_shell(r"\\?\C:\Program Files\Git\bin\bash.exe", "echo hello").unwrap();
    assert!(wrapped.starts_with(r#""C:\Program Files\Git\bin\bash.exe" -c "#));
}

fn integration_key(platform: &str) -> &'static str {
    match platform {
        "win32" => "terminal.integrated.profiles.windows",
        "darwin" => "terminal.integrated.profiles.osx",
        _ => "terminal.integrated.profiles.linux",
    }
}

#[test]
fn helpers_are_fixture_scoped_and_never_remove_the_source() {
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("important.txt"), "keep").unwrap();
    let root = temp.path().join("workspace/helpers");

    let modes = vec![HelperMode::Copy, HelperMode::Junction];
    for mode in modes {
        let destination = add_helper(&root, &source, mode).unwrap();
        assert_eq!(
            fs::read_to_string(destination.join("important.txt")).unwrap(),
            "keep"
        );
        assert!(remove_helper(&destination).unwrap());
        assert!(source.join("important.txt").exists());
    }
}

#[cfg(windows)]
#[test]
fn directory_junction_removal_never_removes_source_contents() {
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    let destination = temp.path().join("workspace/helpers/source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("important.txt"), "keep").unwrap();
    fs::create_dir_all(destination.parent().unwrap()).unwrap();

    create_directory_junction(&destination, &source);

    assert!(remove_helper(&destination).unwrap());
    assert_eq!(
        fs::read_to_string(source.join("important.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn neovim_layout_and_persistent_session_round_trip_in_a_fixture() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    let command = write_layout(&workspace, "echo hello", None).unwrap();
    assert_eq!(command, "nvim -S .loci/nvim-dev-layout.lua");
    assert!(
        fs::read_to_string(workspace.join(".loci").join(LAYOUT_FILE))
            .unwrap()
            .contains("nvim-rpc.lua")
    );
    assert!(workspace.join(".loci").join(LAYOUT_FILE).exists());

    let marker = workspace.join(".loci/session.started");
    let success = if cfg!(windows) { "exit /b 0" } else { "true" };
    assert_eq!(
        run_persistent_session(
            &marker,
            "00000000-0000-0000-0000-000000000001",
            success,
            success
        )
        .unwrap(),
        0
    );
    assert_eq!(read_marker(&marker).unwrap().unwrap().state, "started");
}

#[test]
fn profile_config_is_strict_and_atomic_inside_fixture() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("profiles.json");
    let document = ProfileDocument {
        schema_version: profile::SCHEMA_VERSION,
        default_profile: Some("test".into()),
        profiles: [(
            "test".into(),
            Profile {
                shell: Some("bash".into()),
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
    };
    profile::write_atomic(&path, &document).unwrap();
    assert_eq!(
        profile::load(&path).unwrap().default_profile.as_deref(),
        Some("test")
    );
}

#[test]
fn human_lifecycle_output_does_not_touch_user_settings() {
    let temp = TempDir::new().unwrap();
    let settings = temp.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    let repo = temp.path().join("app");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    git(&["init", "-q"]);
    fs::write(repo.join("README"), "fixture").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "initial",
    ]);
    let output = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args([
            "new",
            "human",
            "--no-profile",
            "--no-fetch",
            "--active-repo",
            "app",
            "--code-root",
            temp.path().to_str().unwrap(),
            "--work-root",
            temp.path().join("work").to_str().unwrap(),
        ])
        .env("LOCI_WINDOWS_TERMINAL_SETTINGS", &settings)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Created workspace: human"));
    assert!(stdout.contains("Active repos: app"));
    assert!(!stdout.contains("\"SchemaVersion\""));
}

#[cfg(windows)]
#[test]
fn windows_terminal_uses_only_the_fixture_settings_file() {
    use loci::integrations::windows_terminal;
    let temp = TempDir::new().unwrap();
    let settings = temp.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":{"list":[]}}"#).unwrap();
    let mut launch = profile(
        temp.path(),
        r"\\?\C:\Program Files\PowerShell\pwsh.exe",
        "echo hello",
    );
    launch.starting_directory = PathBuf::from(r"\\?\C:\work\demo");
    let result = windows_terminal::apply(&settings, &launch).unwrap();
    assert!(result.applied);
    let document: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(settings).unwrap()).unwrap();
    assert_eq!(document["profiles"]["list"].as_array().unwrap().len(), 1);
    let created = &document["profiles"]["list"][0];
    assert_eq!(created["startingDirectory"], r"C:\work\demo");
    assert!(created["commandline"]
        .as_str()
        .unwrap()
        .starts_with(r#""C:\Program Files\PowerShell\pwsh.exe" "#));
}

#[cfg(windows)]
#[test]
fn windows_terminal_rejects_malformed_profile_shapes_without_panicking() {
    use loci::integrations::windows_terminal;
    let temp = TempDir::new().unwrap();
    let settings = temp.path().join("settings.json");
    fs::write(&settings, r#"{"profiles":[]}"#).unwrap();

    let error = windows_terminal::apply(&settings, &profile(temp.path(), "pwsh.exe", "echo hello"))
        .unwrap_err();
    assert!(matches!(
        error,
        loci::integrations::IntegrationError::InvalidJson(path) if path == settings
    ));
}

#[test]
fn vscode_merges_managed_fields_without_discarding_custom_settings() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    let settings = workspace.join(".vscode/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(
        &settings,
        r#"{"terminal.integrated.profiles.linux":{"LOCI: test":{"env":{"KEEP":"yes"},"icon":"beaker","color":"terminal.ansiBlue","path":"old","args":[]}}}"#,
    )
    .unwrap();
    let integration = VsCodeIntegration::default();
    assert!(
        integration
            .apply(&profile(&workspace, "sh", "echo updated"))
            .applied
    );
    let document: serde_json::Value = serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
    let entry = &document["terminal.integrated.profiles.linux"]["LOCI: test"];
    assert_eq!(entry["env"]["KEEP"], "yes");
    assert_eq!(entry["icon"], "beaker");
    assert_eq!(entry["color"], "terminal.ansiBlue");
    assert_eq!(entry["path"], "sh");
}

#[test]
fn vscode_removal_cleans_all_workspace_profiles_and_defaults_only() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    let settings = workspace.join(".vscode").join("settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let mut document = serde_json::json!({"editor.fontSize": 16});
    for platform in ["windows", "linux", "osx"] {
        document[format!("terminal.integrated.profiles.{platform}")] =
            serde_json::json!({"LOCI: test":{"path":"sh"},"Other":{"path":"sh"}});
        document[format!("terminal.integrated.defaultProfile.{platform}")] =
            serde_json::json!("LOCI: test");
    }
    fs::write(&settings, serde_json::to_vec(&document).unwrap()).unwrap();
    let result = VsCodeIntegration::default().remove("LOCI: test", &workspace);
    assert!(result.applied, "{:?}", result.warnings);
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(document["editor.fontSize"], 16);
    for platform in ["windows", "linux", "osx"] {
        let profiles = &document[format!("terminal.integrated.profiles.{platform}")];
        assert_eq!(profiles.as_object().unwrap().len(), 1);
        assert!(profiles.get("Other").is_some());
        assert!(document
            .get(format!("terminal.integrated.defaultProfile.{platform}"))
            .is_none());
    }
}

#[cfg(windows)]
#[test]
fn windows_terminal_removal_cleans_default_reference_and_preserves_other_profiles() {
    use loci::integrations::windows_terminal;
    let temp = TempDir::new().unwrap();
    let settings = temp.path().join("settings.json");
    let guid = windows_terminal::profile_guid("LOCI: test");
    fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({
            "defaultProfile": guid,
            "theme": "dark",
            "profiles": {"list": [
                {"guid": guid, "name": "customized workspace name"},
                {"guid": "{00000000-0000-0000-0000-000000000000}", "name": "LOCI: test"}
            ]}
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(
        windows_terminal::remove(&settings, "LOCI: test")
            .unwrap()
            .applied
    );
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert!(document.get("defaultProfile").is_none());
    assert_eq!(document["theme"], "dark");
    assert_eq!(document["profiles"]["list"].as_array().unwrap().len(), 1);
    assert_eq!(document["profiles"]["list"][0]["name"], "LOCI: test");
    fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({"defaultProfile": guid})).unwrap(),
    )
    .unwrap();
    assert!(
        windows_terminal::remove(&settings, "LOCI: test")
            .unwrap()
            .applied
    );
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(document, serde_json::json!({}));
}

#[test]
fn vscode_profile_operations_do_not_create_lock_files() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    let integration = VsCodeIntegration::default();
    assert!(
        integration
            .apply(&profile(&workspace, "sh", "echo hello"))
            .applied
    );
    assert!(integration.remove("LOCI: test", &workspace).applied);
    assert!(!workspace.join(".vscode").exists());
    assert_eq!(fs::read_dir(&workspace).unwrap().count(), 0);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn terminal_removal_does_not_remove_same_named_workspace_in_another_root() {
    use loci::integrations::windows_terminal;
    let temp = TempDir::new().unwrap();
    let settings = temp.path().join("settings.json");
    let selected = temp.path().join("selected").join("demo");
    let other = temp.path().join("other").join("demo");
    let guid = windows_terminal::profile_guid("LOCI: demo");
    let mut document = serde_json::json!({
        "defaultProfile": guid,
        "profiles": {"list": [{"guid": guid, "name": "LOCI: demo", "startingDirectory": other}]}
    });
    let original = serde_json::to_vec(&document).unwrap();
    fs::write(&settings, &original).unwrap();
    assert!(
        !windows_terminal::remove_for_workspace(&settings, "LOCI: demo", &selected)
            .unwrap()
            .applied
    );
    assert_eq!(fs::read(&settings).unwrap(), original);
    document["profiles"]["list"][0]["startingDirectory"] = serde_json::json!(selected);
    fs::write(&settings, serde_json::to_vec(&document).unwrap()).unwrap();
    assert!(
        windows_terminal::remove_for_workspace(&settings, "LOCI: demo", &selected)
            .unwrap()
            .applied
    );
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert!(saved.get("defaultProfile").is_none());
    assert!(saved["profiles"]["list"].as_array().unwrap().is_empty());
}

#[cfg(windows)]
#[test]
fn terminal_removal_matches_an_aliased_starting_directory() {
    use loci::integrations::windows_terminal;

    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    let alias = temp.path().join("workspace-alias");
    fs::create_dir(&workspace).unwrap();
    create_directory_junction(&alias, &workspace);

    let settings = temp.path().join("settings.json");
    let guid = windows_terminal::profile_guid("LOCI: demo");
    fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({
            "defaultProfile": guid,
            "profiles": {
                "list": [{
                    "guid": guid,
                    "name": "LOCI: demo",
                    "startingDirectory": alias
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    assert!(
        windows_terminal::remove_for_workspace(&settings, "LOCI: demo", &workspace)
            .unwrap()
            .applied
    );
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert!(saved.get("defaultProfile").is_none());
    assert!(saved["profiles"]["list"].as_array().unwrap().is_empty());
}

#[test]
fn terminal_settings_preserve_sequential_updates_without_workspace_lock_sidecars() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    for name in ["one", "two", "three", "four"] {
        for index in 0..8 {
            let mut launch = profile(&workspace, "sh", "echo hello");
            launch.name = format!("LOCI: {name}-{index}");
            let result = VsCodeIntegration::default().apply(&launch);
            assert!(result.applied, "{:?}", result.warnings);
            #[cfg(windows)]
            loci::integrations::windows_terminal::apply(
                &workspace.join("terminal-settings.json"),
                &launch,
            )
            .unwrap();
        }
    }
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(workspace.join(".vscode/settings.json")).unwrap())
            .unwrap();
    assert_eq!(
        document["terminal.integrated.profiles.linux"]
            .as_object()
            .unwrap()
            .len(),
        32
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    assert_eq!(fs::read_dir(workspace.join(".vscode")).unwrap().count(), 1);
    #[cfg(windows)]
    {
        let document: serde_json::Value =
            serde_json::from_slice(&fs::read(workspace.join("terminal-settings.json")).unwrap())
                .unwrap();
        assert_eq!(document["profiles"]["list"].as_array().unwrap().len(), 32);
        assert!(!workspace.join(".terminal-settings.json.lock").exists());
    }
}

#[test]
fn persistent_session_command_fixture_child() {
    let Some(root) = std::env::var_os("AW_SESSION_TEST_ROOT") else {
        return;
    };
    let root = Path::new(&root);
    fs::write(root.join("ready"), "started").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !root.join("release").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "fixture release timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn simultaneous_session_launches_are_serialized_by_os_locks() {
    use base64::Engine;
    let temp = TempDir::new().unwrap();
    let marker = temp.path().join("session.started");
    let executable = std::env::current_exe().unwrap();
    #[cfg(windows)]
    let executable = format!("\"{}\"", executable.display());
    #[cfg(unix)]
    let executable = loci::integrations::bash_single_quote(&executable.to_string_lossy());
    let command = format!("{executable} --exact persistent_session_command_fixture_child");
    let encode = |value: &str| base64::engine::general_purpose::STANDARD.encode(value);
    let child = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args([
            "session-launch",
            "--marker-b64",
            &encode(&marker.to_string_lossy()),
            "--identity",
            "00000000-0000-0000-0000-000000000001",
            "--start-b64",
            &encode(&command),
            "--resume-b64",
            &encode(&command),
        ])
        .env("AW_SESSION_TEST_ROOT", temp.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !temp.path().join("ready").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let ready = temp.path().join("ready").exists();
    let success = if cfg!(windows) { "exit /b 0" } else { "true" };
    let (sender, receiver) = std::sync::mpsc::channel();
    let marker_for_thread = marker.clone();
    let success_for_thread = success.to_owned();
    let overlapping = std::thread::spawn(move || {
        sender
            .send(run_persistent_session(
                &marker_for_thread,
                "00000000-0000-0000-0000-000000000001",
                &success_for_thread,
                &success_for_thread,
            ))
            .unwrap();
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(matches!(
        receiver.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    fs::write(temp.path().join("release"), "").unwrap();
    let result = child.wait_with_output().unwrap();
    let overlapping_result = receiver
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    overlapping.join().unwrap();
    assert!(
        ready,
        "session command failed to become ready: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(overlapping_result.unwrap(), 0);
    assert!(!temp.path().join(".session.started.lock").exists());
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let before_resume = fs::read(&marker).unwrap();
    assert_eq!(
        run_persistent_session(
            &marker,
            "00000000-0000-0000-0000-000000000001",
            "not-a-real-command",
            success,
        )
        .unwrap(),
        0
    );
    assert_eq!(fs::read(&marker).unwrap(), before_resume);
}

#[cfg(windows)]
#[test]
fn windows_terminal_merges_managed_identity_and_preserves_duplicate_names() {
    use loci::integrations::windows_terminal;
    let temp = TempDir::new().unwrap();
    let settings = temp.path().join("settings.json");
    let unrelated = serde_json::json!({"guid":"unrelated","name":"LOCI: test","custom":"keep"});
    fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({"profiles":{"list":[
            unrelated,
            {"guid":windows_terminal::profile_guid("test"),"name":"LOCI: test",
             "font":{"face":"Custom Font"},"environment":{"KEEP":"yes"},
             "icon":"custom.ico","tabColor":"#123456"}
        ]}}))
        .unwrap(),
    )
    .unwrap();
    let mut launch = profile(temp.path(), "cmd.exe", "echo updated");
    launch.icon = "updated.ico".into();
    launch.tab_color = "#abcdef".into();
    windows_terminal::apply(&settings, &launch).unwrap();
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    let entries = document["profiles"]["list"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0], unrelated);
    assert_eq!(
        entries[1]["guid"],
        windows_terminal::profile_guid("LOCI: test")
    );
    assert_eq!(entries[1]["font"]["face"], "Custom Font");
    assert_eq!(entries[1]["environment"]["KEEP"], "yes");
    assert_eq!(entries[1]["icon"], "updated.ico");
    assert_eq!(entries[1]["tabColor"], "#abcdef");
    let unchanged = fs::read(&settings).unwrap();
    windows_terminal::apply(&settings, &launch).unwrap();
    assert_eq!(fs::read(&settings).unwrap(), unchanged);
    launch.icon.clear();
    launch.tab_color.clear();
    windows_terminal::apply(&settings, &launch).unwrap();
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert!(document["profiles"]["list"][1].get("icon").is_none());
    assert!(document["profiles"]["list"][1].get("tabColor").is_none());
    assert_eq!(
        document["profiles"]["list"][1]["font"]["face"],
        "Custom Font"
    );
    windows_terminal::remove(&settings, "LOCI: test").unwrap();
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(document["profiles"]["list"], serde_json::json!([unrelated]));
}

#[cfg(windows)]
#[test]
fn cmd_launch_executes_quoted_fixture_paths_and_preserves_exit_status() {
    use std::os::windows::process::CommandExt;
    let temp = TempDir::new().unwrap();
    let fixture = temp.path().join("fixture tool.cmd");
    let output = temp.path().join("captured output.txt");
    fs::write(
        &fixture,
        "@echo off\r\necho \"%~1\">\"%~2\"\r\nexit /b 17\r\n",
    )
    .unwrap();
    let launch = format!(
        "\"{}\" \"spaces & literal\" \"{}\"",
        fixture.display(),
        output.display()
    );
    let shell = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
    let wrapped = wrap_command_for_shell(&shell.to_string_lossy(), &launch).unwrap();
    let executable = wrap_command_for_shell(&shell.to_string_lossy(), "").unwrap();
    let arguments = wrapped
        .strip_prefix(&executable)
        .unwrap()
        .replacen("/k", "/c", 1);
    let status = Command::new(&shell).raw_arg(arguments).status().unwrap();
    assert_eq!(status.code(), Some(17));
    assert_eq!(
        fs::read_to_string(&output).unwrap().trim(),
        "\"spaces & literal\""
    );
    fs::remove_file(&output).unwrap();
    let marker = temp.path().join("session.started");
    assert_eq!(
        run_persistent_session(
            &marker,
            "00000000-0000-0000-0000-000000000001",
            &launch,
            "exit /b 0",
        )
        .unwrap(),
        17
    );
    assert!(output.exists());
    assert!(!marker.exists());
}

#[cfg(windows)]
#[test]
fn missing_session_shell_does_not_leave_a_started_marker() {
    use base64::Engine;
    let temp = TempDir::new().unwrap();
    let marker = temp.path().join("session.started");
    let encode = |value: &str| base64::engine::general_purpose::STANDARD.encode(value);
    let result = Command::new(env!("CARGO_BIN_EXE_loci"))
        .args([
            "session-launch",
            "--marker-b64",
            &encode(&marker.to_string_lossy()),
            "--identity",
            "00000000-0000-0000-0000-000000000001",
            "--start-b64",
            &encode("exit /b 0"),
            "--resume-b64",
            &encode("exit /b 0"),
        ])
        .env("COMSPEC", temp.path().join("missing-shell.exe"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!marker.exists());
}

#[cfg(unix)]
#[test]
fn linux_terminal_fixtures_execute_each_fallback_and_compound_commands() {
    use loci::integrations::{
        bash_single_quote, resolve_linux_terminal_command_in_path, write_terminal_launcher_script,
    };
    use std::os::unix::fs::PermissionsExt;
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace 'quotes' $dollar café");
    fs::create_dir(&workspace).unwrap();
    let result = workspace.join("result.txt");
    let command = format!(
        "VALUE='Unicode café & spaces'; printf '%s\\n' \"$VALUE\" > {}; printf '%s\\n' second >> {}; exit 17",
        bash_single_quote(&result.to_string_lossy()),
        bash_single_quote(&result.to_string_lossy())
    );
    let script =
        write_terminal_launcher_script(&workspace, Some(&command), "/bin/sh", "launch.sh").unwrap();
    for (terminal, arguments) in [
        ("xdg-terminal-exec", vec!["--"]),
        ("x-terminal-emulator", vec!["-e"]),
        ("gnome-terminal", vec!["--"]),
        ("konsole", vec!["-e"]),
        ("xfce4-terminal", vec!["--disable-server", "--execute"]),
        ("xterm", vec!["-e"]),
    ] {
        let bin = temp.path().join(terminal);
        fs::create_dir(&bin).unwrap();
        let fixture = bin.join(terminal);
        let mut contents = "#!/bin/sh\n".to_owned();
        for argument in arguments {
            contents.push_str(&format!("[ \"$1\" = '{}' ] || exit 90\nshift\n", argument));
        }
        contents.push_str("[ \"$#\" = 1 ] || exit 91\nexec \"$@\"\n");
        fs::write(&fixture, contents).unwrap();
        fs::set_permissions(&fixture, fs::Permissions::from_mode(0o755)).unwrap();
        let argv = resolve_linux_terminal_command_in_path(&script, bin.as_os_str()).unwrap();
        let status = Command::new(&argv[0]).args(&argv[1..]).status().unwrap();
        assert_eq!(status.code(), Some(17), "{terminal}");
        assert_eq!(
            fs::read_to_string(&result).unwrap(),
            "Unicode café & spaces\nsecond\n"
        );
        fs::remove_file(&result).unwrap();
    }
}

#[test]
fn headless_neovim_executes_custom_wrapper_without_shell_interpolation() {
    if Command::new("nvim").arg("--version").output().is_err() {
        assert!(
            std::env::var_os("LOCI_REQUIRE_NVIM").is_none(),
            "headless Neovim coverage requires nvim on PATH"
        );
        return;
    }
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().join("workspace café & $value");
    fs::create_dir(&workspace).unwrap();
    let custom = workspace.join("custom 'layout' & $value.lua");
    let result = workspace.join("captured.json");
    let agent = r#"agent "quoted value" 'single' $HOME `echo no` & echo ]==] café"#;
    fs::write(
        &custom,
        format!(
            "assert(vim.g.loci_agent_cmd == {})\nvim.fn.writefile({{vim.fn.json_encode({{agent=vim.g.loci_agent_cmd,workspace=vim.g.loci_workspace_path}})}}, {})\nvim.cmd('qa!')\n",
            loci::neovim::lua_long_bracket(agent),
            loci::neovim::lua_long_bracket(&result.to_string_lossy()),
        ),
    ).unwrap();
    let generated = write_layout(&workspace, agent, Some(&custom)).unwrap();
    let command = format!("{generated} --headless -u NONE -i NONE -n");
    #[cfg(windows)]
    let output = {
        use std::os::windows::process::CommandExt;
        Command::new("cmd.exe")
            .raw_arg(format!("/d /s /c \"{command}\""))
            .current_dir(&workspace)
            .output()
            .unwrap()
    };
    #[cfg(unix)]
    let output = Command::new("/bin/sh")
        .args(["-c", &command])
        .current_dir(&workspace)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let captured: serde_json::Value = serde_json::from_slice(&fs::read(result).unwrap()).unwrap();
    assert_eq!(captured["agent"], agent);
    assert_eq!(captured["workspace"], workspace.to_string_lossy().as_ref());
}
