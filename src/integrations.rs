//! Optional terminal and editor integrations.

use serde_json::{Map, Value};
use sha2::Digest;
use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchProfile {
    pub name: String,
    pub starting_directory: PathBuf,
    pub shell_executable: String,
    pub launch_command: String,
    pub tab_title: String,
    pub icon: String,
    pub tab_color: String,
    pub suppress_app_title: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IntegrationResult {
    pub applied: bool,
    pub identifier: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Error)]
pub enum IntegrationError {
    #[error("unsupported shell {0:?}")]
    UnsupportedShell(String),
    #[error("invalid JSON in {0}")]
    InvalidJson(PathBuf),
    #[error("{0}")]
    InvalidInput(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("settings changed after removal was prepared: {0}; retry removal")]
    SettingsChanged(PathBuf),
    #[error("cannot access or update settings {path}: {source}")]
    SettingsWrite {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{cause}; settings rollback incomplete: {failures:?}")]
    SettingsRollback {
        #[source]
        cause: Box<IntegrationError>,
        failures: Vec<String>,
    },
}

pub fn shell_leaf(shell: &str) -> String {
    shell
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shell)
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_owned()
}

pub fn bash_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn terminal_launcher_script_contents(
    workspace_dir: &Path,
    launch_command: Option<&str>,
    default_shell: &str,
) -> Vec<u8> {
    let exec_line = match launch_command {
        Some(command) if !command.is_empty() => {
            format!("exec /bin/sh -c {}", bash_single_quote(command))
        }
        _ => format!("exec \"${{SHELL:-{default_shell}}}\""),
    };
    let body = format!(
        "cd -- {} || exit 1\n{exec_line}\n",
        bash_single_quote(&workspace_dir.to_string_lossy())
    );
    let fingerprint = crate::helpers::bytes_fingerprint(body.as_bytes());
    format!("#!/bin/sh\n# LOCI launcher: {fingerprint}\n{body}").into_bytes()
}

pub fn is_generated_terminal_launcher(contents: &[u8]) -> bool {
    let Some(rest) = contents.strip_prefix(b"#!/bin/sh\n# LOCI launcher: ") else {
        return false;
    };
    let Some(newline) = rest.iter().position(|byte| *byte == b'\n') else {
        return false;
    };
    let Ok(recorded) = std::str::from_utf8(&rest[..newline]) else {
        return false;
    };
    crate::helpers::bytes_fingerprint(&rest[newline + 1..]) == recorded
}

/// Writes a POSIX launcher script under `<workspace>/.loci/<script_name>`
/// that `cd`s into the workspace and execs the launch command (or a default
/// interactive shell when no launch command is configured). Returns the
/// script path. Used by the macOS Terminal.app and Linux desktop-terminal
/// integrations.
pub fn write_terminal_launcher_script(
    workspace_dir: &Path,
    launch_command: Option<&str>,
    default_shell: &str,
    script_name: &str,
) -> std::io::Result<PathBuf> {
    let launcher_dir = workspace_dir.join(".loci");
    fs::create_dir_all(&launcher_dir)?;
    let launcher_path = launcher_dir.join(script_name);
    let contents = terminal_launcher_script_contents(workspace_dir, launch_command, default_shell);
    crate::persistence::atomic_write(&launcher_path, &contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&launcher_path)?.permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&launcher_path, permissions)?;
    }
    Ok(launcher_path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchPlatform {
    Windows,
    Macos,
    Linux,
    Other,
}

impl LaunchPlatform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalBackend {
    Auto,
    WindowsTerminal,
    TerminalApp,
    XdgTerminalExec,
    XTerminalEmulator,
    GnomeTerminal,
    Konsole,
    Xfce4Terminal,
    Xterm,
}

impl TerminalBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::WindowsTerminal => "windows-terminal",
            Self::TerminalApp => "terminal-app",
            Self::XdgTerminalExec => "xdg-terminal-exec",
            Self::XTerminalEmulator => "x-terminal-emulator",
            Self::GnomeTerminal => "gnome-terminal",
            Self::Konsole => "konsole",
            Self::Xfce4Terminal => "xfce4-terminal",
            Self::Xterm => "xterm",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCommand {
    pub terminal: TerminalBackend,
    pub program: OsString,
    pub arguments: Vec<OsString>,
}

impl TerminalCommand {
    pub fn manual_command(&self) -> String {
        std::iter::once(&self.program)
            .chain(self.arguments.iter())
            .map(|part| {
                let value = part.to_string_lossy();
                if value.contains([' ', '\t', '"']) {
                    format!("\"{}\"", value.replace('"', "\\\""))
                } else {
                    value.into_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub fn resolve_executable_in_path(name: &str, search_path: &OsStr) -> Option<OsString> {
    let extensions: &[&str] = if cfg!(windows) {
        &["", ".exe", ".com"]
    } else {
        &[""]
    };
    std::env::split_paths(search_path).find_map(|dir| {
        extensions.iter().find_map(|extension| {
            let candidate = dir.join(format!("{name}{extension}"));
            let metadata = fs::metadata(&candidate).ok()?;
            if !metadata.is_file() {
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    return None;
                }
            }
            Some(candidate.into_os_string())
        })
    })
}

fn linux_terminal_arguments(
    terminal: TerminalBackend,
    script_path: &Path,
) -> Option<Vec<OsString>> {
    let prefix: &[&str] = match terminal {
        TerminalBackend::XdgTerminalExec | TerminalBackend::GnomeTerminal => &["--"],
        TerminalBackend::XTerminalEmulator | TerminalBackend::Konsole | TerminalBackend::Xterm => {
            &["-e"]
        }
        TerminalBackend::Xfce4Terminal => &["--disable-server", "--execute"],
        _ => return None,
    };
    Some(
        prefix
            .iter()
            .map(OsString::from)
            .chain(std::iter::once(script_path.as_os_str().to_owned()))
            .collect(),
    )
}

pub fn build_terminal_command(
    platform: LaunchPlatform,
    requested: TerminalBackend,
    metadata: &crate::model::WorkspaceMetadata,
    script_path: Option<&Path>,
    windows_command_override: Option<&str>,
    search_path: &OsStr,
) -> Result<TerminalCommand, String> {
    let explicit = requested != TerminalBackend::Auto;
    let selected = match (platform, requested) {
        (LaunchPlatform::Windows, TerminalBackend::Auto) => TerminalBackend::WindowsTerminal,
        (LaunchPlatform::Macos, TerminalBackend::Auto) => TerminalBackend::TerminalApp,
        (LaunchPlatform::Linux, TerminalBackend::Auto) => {
            const LINUX: [TerminalBackend; 6] = [
                TerminalBackend::XdgTerminalExec,
                TerminalBackend::XTerminalEmulator,
                TerminalBackend::GnomeTerminal,
                TerminalBackend::Konsole,
                TerminalBackend::Xfce4Terminal,
                TerminalBackend::Xterm,
            ];
            LINUX
                .into_iter()
                .find(|backend| resolve_executable_in_path(backend.as_str(), search_path).is_some())
                .ok_or_else(|| "no supported Linux terminal emulator was found".to_owned())?
        }
        (LaunchPlatform::Windows, TerminalBackend::WindowsTerminal)
        | (LaunchPlatform::Macos, TerminalBackend::TerminalApp)
        | (
            LaunchPlatform::Linux,
            TerminalBackend::XdgTerminalExec
            | TerminalBackend::XTerminalEmulator
            | TerminalBackend::GnomeTerminal
            | TerminalBackend::Konsole
            | TerminalBackend::Xfce4Terminal
            | TerminalBackend::Xterm,
        ) => requested,
        (_, TerminalBackend::Auto) => {
            return Err("opening workspaces is unsupported on this platform".into())
        }
        _ => {
            return Err(format!(
                "terminal '{}' is incompatible with this platform",
                requested.as_str()
            ))
        }
    };
    let (program_name, arguments) = match selected {
        TerminalBackend::WindowsTerminal => {
            let mut arguments = if metadata.vscode_profile {
                vec![
                    OsString::from("-p"),
                    OsString::from(format!("LOCI: {}", metadata.name)),
                ]
            } else {
                vec![OsString::from("-d"), OsString::from(&metadata.path)]
            };
            if let Some(command) = windows_command_override {
                arguments.push(OsString::from(command));
            }
            ("wt", arguments)
        }
        TerminalBackend::TerminalApp => (
            "open",
            vec![
                OsString::from("-a"),
                OsString::from("Terminal"),
                script_path
                    .ok_or_else(|| "Terminal.app launch requires a launcher script".to_owned())?
                    .as_os_str()
                    .to_owned(),
            ],
        ),
        backend => (
            backend.as_str(),
            linux_terminal_arguments(
                backend,
                script_path
                    .ok_or_else(|| "Linux terminal launch requires a launcher script".to_owned())?,
            )
            .unwrap(),
        ),
    };
    let program = if explicit || platform == LaunchPlatform::Linux {
        resolve_executable_in_path(program_name, search_path).ok_or_else(|| {
            format!(
                "terminal '{}' is unavailable (executable '{program_name}' was not found on PATH)",
                selected.as_str()
            )
        })?
    } else {
        OsString::from(program_name)
    };
    Ok(TerminalCommand {
        terminal: selected,
        program,
        arguments,
    })
}

/// Resolves the first available Linux terminal launcher command for running
/// `script_path`, preferring `xdg-terminal-exec` and falling back through a
/// list of common terminal emulators. Returns `None` when nothing is found.
pub fn resolve_linux_terminal_command(script_path: &Path) -> Option<Vec<String>> {
    resolve_linux_terminal_command_in_path(
        script_path,
        std::env::var_os("PATH").as_deref().unwrap_or_default(),
    )
}

pub fn resolve_linux_terminal_command_in_path(
    script_path: &Path,
    search_path: &std::ffi::OsStr,
) -> Option<Vec<String>> {
    let metadata = crate::model::WorkspaceMetadata::default();
    build_terminal_command(
        LaunchPlatform::Linux,
        TerminalBackend::Auto,
        &metadata,
        Some(script_path),
        None,
        search_path,
    )
    .ok()
    .map(|command| {
        std::iter::once(command.program)
            .chain(command.arguments)
            .map(|part| part.to_string_lossy().into_owned())
            .collect()
    })
}

#[cfg(test)]
mod launcher_script_tests {
    use super::*;
    use tempfile::TempDir;

    fn executable(root: &Path, name: &str) {
        let path = root.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        });
        fs::write(&path, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn writes_launcher_script_with_launch_command() {
        let temp = TempDir::new().unwrap();
        let path = write_terminal_launcher_script(
            temp.path(),
            Some("echo hi"),
            "/bin/bash",
            "launch-linux-terminal.sh",
        )
        .unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.starts_with("#!/bin/sh\n"));
        assert!(contents.contains("# LOCI launcher: "));
        assert!(contents.contains("exec /bin/sh -c 'echo hi'"));
        assert!(contents.contains(&bash_single_quote(&temp.path().to_string_lossy())));
        assert!(is_generated_terminal_launcher(contents.as_bytes()));
        let mut edited = contents.into_bytes();
        edited.extend_from_slice(b"# user edit\n");
        assert!(!is_generated_terminal_launcher(&edited));
    }

    #[test]
    fn writes_launcher_script_with_default_shell_when_no_launch_command() {
        let temp = TempDir::new().unwrap();
        let path = write_terminal_launcher_script(
            temp.path(),
            None,
            "/bin/zsh",
            "launch-macos-terminal.sh",
        )
        .unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("exec \"${SHELL:-/bin/zsh}\""));
    }

    #[test]
    fn terminal_builders_use_platform_conventions_and_strict_compatibility() {
        let temp = TempDir::new().unwrap();
        let script = temp.path().join("launch.sh");
        let metadata = crate::model::WorkspaceMetadata {
            name: "demo".into(),
            path: temp.path().join("demo").to_string_lossy().into_owned(),
            vscode_profile: true,
            ..Default::default()
        };
        for terminal in [
            TerminalBackend::WindowsTerminal,
            TerminalBackend::TerminalApp,
            TerminalBackend::XdgTerminalExec,
            TerminalBackend::XTerminalEmulator,
            TerminalBackend::GnomeTerminal,
            TerminalBackend::Konsole,
            TerminalBackend::Xfce4Terminal,
            TerminalBackend::Xterm,
        ] {
            executable(
                temp.path(),
                match terminal {
                    TerminalBackend::WindowsTerminal => "wt",
                    TerminalBackend::TerminalApp => "open",
                    _ => terminal.as_str(),
                },
            );
        }
        let windows = build_terminal_command(
            LaunchPlatform::Windows,
            TerminalBackend::WindowsTerminal,
            &metadata,
            None,
            None,
            temp.path().as_os_str(),
        )
        .unwrap();
        assert_eq!(
            windows.arguments,
            [OsString::from("-p"), OsString::from("LOCI: demo")]
        );
        let windows_override = build_terminal_command(
            LaunchPlatform::Windows,
            TerminalBackend::WindowsTerminal,
            &metadata,
            None,
            Some("pwsh -NoExit -EncodedCommand fixture"),
            temp.path().as_os_str(),
        )
        .unwrap();
        assert_eq!(
            windows_override.arguments,
            [
                OsString::from("-p"),
                OsString::from("LOCI: demo"),
                OsString::from("pwsh -NoExit -EncodedCommand fixture")
            ]
        );
        assert!(windows_override
            .manual_command()
            .contains("EncodedCommand fixture"));
        let mut directory_metadata = metadata.clone();
        directory_metadata.vscode_profile = false;
        let windows = build_terminal_command(
            LaunchPlatform::Windows,
            TerminalBackend::WindowsTerminal,
            &directory_metadata,
            None,
            None,
            temp.path().as_os_str(),
        )
        .unwrap();
        assert_eq!(
            windows.arguments,
            [
                OsString::from("-d"),
                OsString::from(&directory_metadata.path)
            ]
        );
        let macos = build_terminal_command(
            LaunchPlatform::Macos,
            TerminalBackend::TerminalApp,
            &metadata,
            Some(&script),
            None,
            temp.path().as_os_str(),
        )
        .unwrap();
        assert_eq!(
            macos.arguments,
            [
                OsString::from("-a"),
                OsString::from("Terminal"),
                script.as_os_str().to_owned()
            ]
        );
        for (terminal, prefix) in [
            (TerminalBackend::XdgTerminalExec, vec!["--"]),
            (TerminalBackend::XTerminalEmulator, vec!["-e"]),
            (TerminalBackend::GnomeTerminal, vec!["--"]),
            (TerminalBackend::Konsole, vec!["-e"]),
            (
                TerminalBackend::Xfce4Terminal,
                vec!["--disable-server", "--execute"],
            ),
            (TerminalBackend::Xterm, vec!["-e"]),
        ] {
            let command = build_terminal_command(
                LaunchPlatform::Linux,
                terminal,
                &metadata,
                Some(&script),
                None,
                temp.path().as_os_str(),
            )
            .unwrap();
            let mut expected = prefix.into_iter().map(OsString::from).collect::<Vec<_>>();
            expected.push(script.as_os_str().to_owned());
            assert_eq!(command.arguments, expected, "{terminal:?}");
        }
        assert!(build_terminal_command(
            LaunchPlatform::Windows,
            TerminalBackend::Xterm,
            &metadata,
            Some(&script),
            None,
            temp.path().as_os_str(),
        )
        .unwrap_err()
        .contains("incompatible"));
    }

    #[test]
    fn linux_auto_uses_documented_fallback_order_and_explicit_is_unavailable() {
        let temp = TempDir::new().unwrap();
        let script = temp.path().join("launch.sh");
        let metadata = crate::model::WorkspaceMetadata::default();
        executable(temp.path(), "xterm");
        executable(temp.path(), "gnome-terminal");
        let command = build_terminal_command(
            LaunchPlatform::Linux,
            TerminalBackend::Auto,
            &metadata,
            Some(&script),
            None,
            temp.path().as_os_str(),
        )
        .unwrap();
        assert_eq!(command.terminal, TerminalBackend::GnomeTerminal);
        let empty = TempDir::new().unwrap();
        let error = build_terminal_command(
            LaunchPlatform::Linux,
            TerminalBackend::Konsole,
            &metadata,
            Some(&script),
            None,
            empty.path().as_os_str(),
        )
        .unwrap_err();
        assert!(error.contains("unavailable"));
        assert!(error.contains("konsole"));
    }
}

pub fn encode_powershell_command(command: &str) -> String {
    let mut bytes = Vec::with_capacity(command.encode_utf16().count() * 2);
    for unit in command.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes)
}

pub fn stable_guid(text: &str) -> String {
    let digest = sha2::Sha256::digest(text.as_bytes());
    let data1 = u32::from_le_bytes(digest[0..4].try_into().unwrap());
    let data2 = u16::from_le_bytes(digest[4..6].try_into().unwrap());
    let data3 = u16::from_le_bytes(digest[6..8].try_into().unwrap());
    format!(
        "{data1:08x}-{data2:04x}-{data3:04x}-{:02x}{:02x}-{}",
        digest[8],
        digest[9],
        hex(&digest[10..16])
    )
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn wrap_command_for_shell(shell: &str, command: &str) -> Result<String, IntegrationError> {
    let shell = crate::paths::normalize_extended_path(Path::new(shell))
        .to_string_lossy()
        .into_owned();
    if command.is_empty() {
        return Ok(windows_command_line_argument(&shell));
    }
    let leaf = shell_leaf(&shell);
    match leaf.as_str() {
        "pwsh" | "powershell" => Ok(join_windows_command_line(
            &shell,
            &[
                "-NoExit",
                "-EncodedCommand",
                &encode_powershell_command(command),
            ],
        )),
        "cmd" => Ok(format!(
            "{} /d /s /k \"{}\"",
            windows_command_line_argument(&shell),
            command
        )),
        "bash" | "dash" | "fish" | "ksh" | "sh" | "zsh" => Ok(join_windows_command_line(
            &shell,
            &[
                "-c",
                &format!("{command}; exec {}", bash_single_quote(&leaf)),
            ],
        )),
        "wsl" => Ok(join_windows_command_line(
            &shell,
            &["--", "bash", "-c", &format!("{command}; exec bash")],
        )),
        _ => Err(IntegrationError::UnsupportedShell(shell.to_owned())),
    }
}

fn windows_command_line_argument(value: &str) -> String {
    if !value.is_empty() && !value.chars().any(|c| c.is_whitespace() || c == '"') {
        return value.to_owned();
    }

    let mut result = String::from("\"");
    let mut backslashes = 0;
    for character in value.chars() {
        if character == '\\' {
            backslashes += 1;
        } else if character == '"' {
            result.push_str(&"\\".repeat(backslashes * 2 + 1));
            result.push('"');
            backslashes = 0;
        } else {
            if backslashes > 0 {
                result.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
            }
            result.push(character);
        }
    }
    if backslashes > 0 {
        result.push_str(&"\\".repeat(backslashes * 2));
    }
    result.push('"');
    result
}

fn join_windows_command_line(executable: &str, arguments: &[&str]) -> String {
    std::iter::once(windows_command_line_argument(executable))
        .chain(
            arguments
                .iter()
                .map(|argument| windows_command_line_argument(argument)),
        )
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_json(path: &Path) -> Result<Map<String, Value>, IntegrationError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(error.into()),
    };
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| IntegrationError::InvalidJson(path.to_owned()))?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))
}

fn write_json_atomic(path: &Path, document: &Map<String, Value>) -> Result<(), IntegrationError> {
    crate::persistence::atomic_write(
        path,
        format!("{}\n", serde_json::to_string_pretty(document)?).as_bytes(),
    )?;
    Ok(())
}

#[derive(Debug)]
struct SettingsEdit {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

/// The exact settings targets captured before confirming workspace removal.
#[derive(Debug)]
pub struct SettingsRemovalPlan {
    edits: Vec<SettingsEdit>,
    vscode_directory: PathBuf,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SettingsRemovalChange {
    pub path: PathBuf,
    pub action: &'static str,
}

impl SettingsRemovalPlan {
    pub fn prepare(
        workspace: &Path,
        name: &str,
        terminal_settings: &[PathBuf],
    ) -> Result<Self, IntegrationError> {
        Self::prepare_selected(workspace, name, terminal_settings, true)
    }

    pub fn prepare_external(
        workspace: &Path,
        name: &str,
        terminal_settings: &[PathBuf],
    ) -> Result<Self, IntegrationError> {
        Self::prepare_selected(workspace, name, terminal_settings, false)
    }

    fn prepare_selected(
        workspace: &Path,
        name: &str,
        terminal_settings: &[PathBuf],
        include_vscode: bool,
    ) -> Result<Self, IntegrationError> {
        let profile_name = format!("LOCI: {name}");
        let mut edits = Vec::new();
        #[cfg(windows)]
        for path in terminal_settings {
            if edits.iter().any(|edit: &SettingsEdit| edit.path == *path) {
                continue;
            }
            edits.push(prepare_settings_edit(path, false, |document| {
                windows_terminal::remove_profile_document(
                    document,
                    path,
                    &profile_name,
                    Some(workspace),
                )
            })?);
        }
        #[cfg(not(windows))]
        let _ = terminal_settings;
        let vscode_directory = workspace.join(".vscode");
        let path = vscode_directory.join("settings.json");
        if include_vscode {
            edits.push(prepare_settings_edit(&path, true, |document| {
                remove_vscode_profile(document, &path, &profile_name)
            })?);
        }
        Ok(Self {
            edits,
            vscode_directory,
        })
    }

    pub fn has_changes(&self) -> bool {
        self.edits.iter().any(|edit| edit.before != edit.after)
    }

    pub fn changes(&self) -> Vec<SettingsRemovalChange> {
        self.edits
            .iter()
            .filter(|edit| edit.before != edit.after)
            .map(|edit| SettingsRemovalChange {
                path: edit.path.clone(),
                action: if edit.after.is_some() {
                    "update"
                } else {
                    "remove"
                },
            })
            .collect()
    }

    pub fn revalidate(&self) -> Result<(), IntegrationError> {
        for edit in &self.edits {
            if read_settings_bytes(&edit.path)? != edit.before {
                return Err(IntegrationError::SettingsChanged(edit.path.clone()));
            }
        }
        Ok(())
    }

    pub fn apply(&self) -> Result<(), IntegrationError> {
        self.apply_with(write_settings_bytes)
    }

    fn apply_with(
        &self,
        mut write: impl FnMut(&Path, Option<&[u8]>) -> Result<(), IntegrationError>,
    ) -> Result<(), IntegrationError> {
        let mut paths = self
            .edits
            .iter()
            .map(|edit| edit.path.clone())
            .collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        let _locks = paths
            .iter()
            .map(|path| crate::locking::acquire(path))
            .collect::<Result<Vec<_>, _>>()?;
        self.revalidate()?;
        let mut written: Vec<&SettingsEdit> = Vec::new();
        for edit in &self.edits {
            if edit.before == edit.after {
                continue;
            }
            let result = (|| {
                if read_settings_bytes(&edit.path)? != edit.before {
                    return Err(IntegrationError::SettingsChanged(edit.path.clone()));
                }
                write(&edit.path, edit.after.as_deref())
            })();
            if let Err(cause) = result {
                return Err(rollback_settings(cause, &written, &mut write));
            }
            written.push(edit);
        }
        if self
            .edits
            .iter()
            .any(|edit| edit.path == self.vscode_directory.join("settings.json"))
        {
            if let Err(source) = crate::helpers::remove_empty_directory(&self.vscode_directory) {
                let cause = IntegrationError::SettingsWrite {
                    path: self.vscode_directory.clone(),
                    source,
                };
                return Err(rollback_settings(cause, &written, &mut write));
            }
        }
        Ok(())
    }
}

fn rollback_settings(
    cause: IntegrationError,
    written: &[&SettingsEdit],
    write: &mut impl FnMut(&Path, Option<&[u8]>) -> Result<(), IntegrationError>,
) -> IntegrationError {
    let mut failures = Vec::new();
    for edit in written.iter().rev() {
        let result = (|| {
            let current = read_settings_bytes(&edit.path)?;
            if current == edit.before {
                return Ok(());
            }
            if current != edit.after {
                return Err(IntegrationError::SettingsChanged(edit.path.clone()));
            }
            write(&edit.path, edit.before.as_deref())
        })();
        if let Err(error) = result {
            failures.push(error.to_string());
        }
    }
    if failures.is_empty() {
        cause
    } else {
        IntegrationError::SettingsRollback {
            cause: Box::new(cause),
            failures,
        }
    }
}

fn read_settings_bytes(path: &Path) -> Result<Option<Vec<u8>>, IntegrationError> {
    crate::paths::reject_redirect(path)?;
    if let Some(parent) = path.parent() {
        crate::paths::reject_redirect(parent)?;
    }
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(IntegrationError::SettingsWrite {
            path: path.into(),
            source,
        }),
    }
}

fn prepare_settings_edit(
    path: &Path,
    delete_empty: bool,
    transform: impl FnOnce(&mut Map<String, Value>) -> Result<bool, IntegrationError>,
) -> Result<SettingsEdit, IntegrationError> {
    let before = read_settings_bytes(path)?;
    let mut document = match &before {
        Some(bytes) => serde_json::from_slice::<Value>(bytes)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .ok_or_else(|| IntegrationError::InvalidJson(path.into()))?,
        None => Map::new(),
    };
    let after = if transform(&mut document)? {
        if delete_empty && document.is_empty() {
            None
        } else {
            Some(format!("{}\n", serde_json::to_string_pretty(&document)?).into_bytes())
        }
    } else {
        before.clone()
    };
    Ok(SettingsEdit {
        path: path.into(),
        before,
        after,
    })
}

fn write_settings_bytes(path: &Path, bytes: Option<&[u8]>) -> Result<(), IntegrationError> {
    let result = match bytes {
        Some(bytes) => crate::persistence::atomic_write(path, bytes),
        None => fs::remove_file(path),
    };
    result.map_err(|source| IntegrationError::SettingsWrite {
        path: path.into(),
        source,
    })
}

fn remove_vscode_profile(
    doc: &mut Map<String, Value>,
    path: &Path,
    name: &str,
) -> Result<bool, IntegrationError> {
    let mut removed = false;
    for platform in ["windows", "linux", "osx"] {
        let key = format!("terminal.integrated.profiles.{platform}");
        if let Some(value) = doc.get_mut(&key) {
            let profiles = value
                .as_object_mut()
                .ok_or_else(|| IntegrationError::InvalidJson(path.into()))?;
            if profiles.remove(name).is_some() {
                removed = true;
                if profiles.is_empty() {
                    doc.remove(&key);
                }
            }
        }
        let default_key = format!("terminal.integrated.defaultProfile.{platform}");
        if doc.get(&default_key).and_then(Value::as_str) == Some(name) {
            doc.remove(&default_key);
            removed = true;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod settings_removal_tests {
    use super::*;
    use tempfile::TempDir;

    fn fixture_plan(root: &Path) -> SettingsRemovalPlan {
        let edits = ["first.json", "second.json"]
            .into_iter()
            .map(|name| {
                let path = root.join(name);
                let before = Some(b"{\"owned\":true,\"keep\":1}".to_vec());
                fs::write(&path, before.as_ref().unwrap()).unwrap();
                SettingsEdit {
                    path,
                    before,
                    after: Some(b"{\"keep\":1}".to_vec()),
                }
            })
            .collect();
        SettingsRemovalPlan {
            edits,
            vscode_directory: root.join("unused"),
        }
    }

    #[test]
    fn settings_inventory_is_read_only_and_revalidates_all_targets() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join(".vscode").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = br#"{"editor.fontSize":16,"terminal.integrated.profiles.linux":{"LOCI: demo":{"path":"sh"}}}"#;
        fs::write(&path, original).unwrap();
        let plan = SettingsRemovalPlan::prepare(temp.path(), "demo", &[]).unwrap();
        assert!(plan.has_changes());
        assert_eq!(fs::read(&path).unwrap(), original);
        plan.apply().unwrap();
        let result: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(result, serde_json::json!({"editor.fontSize":16}));

        let plan = fixture_plan(temp.path());
        fs::write(&plan.edits[1].path, b"concurrent edit").unwrap();
        assert!(matches!(
            plan.apply(),
            Err(IntegrationError::SettingsChanged(_))
        ));
        assert_eq!(
            read_settings_bytes(&plan.edits[0].path).unwrap(),
            plan.edits[0].before
        );
        assert_eq!(fs::read(&plan.edits[1].path).unwrap(), b"concurrent edit");
    }

    #[test]
    fn malformed_settings_fail_during_preparation_without_changes() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join(".vscode").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bytes in [
            b"broken".as_slice(),
            br#"{"terminal.integrated.profiles.linux":[]}"#,
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(matches!(
                SettingsRemovalPlan::prepare(temp.path(), "demo", &[]),
                Err(IntegrationError::InvalidJson(_))
            ));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn failed_later_settings_write_restores_exact_earlier_bytes() {
        let temp = TempDir::new().unwrap();
        let plan = fixture_plan(temp.path());
        let result = plan.apply_with(|path, bytes| {
            if path == plan.edits[1].path {
                return Err(IntegrationError::SettingsWrite {
                    path: path.into(),
                    source: std::io::Error::other("injected"),
                });
            }
            write_settings_bytes(path, bytes)
        });
        assert!(matches!(
            result,
            Err(IntegrationError::SettingsWrite { .. })
        ));
        for edit in &plan.edits {
            assert_eq!(read_settings_bytes(&edit.path).unwrap(), edit.before);
        }
    }

    #[test]
    fn settings_rollback_never_overwrites_an_unrelated_concurrent_edit() {
        let temp = TempDir::new().unwrap();
        let plan = fixture_plan(temp.path());
        let result = plan.apply_with(|path, bytes| {
            if path == plan.edits[1].path {
                fs::write(&plan.edits[0].path, b"concurrent edit").unwrap();
                return Err(IntegrationError::SettingsWrite {
                    path: path.into(),
                    source: std::io::Error::other("injected"),
                });
            }
            write_settings_bytes(path, bytes)
        });
        assert!(matches!(
            result,
            Err(IntegrationError::SettingsRollback { .. })
        ));
        assert_eq!(fs::read(&plan.edits[0].path).unwrap(), b"concurrent edit");
    }

    #[cfg(windows)]
    #[test]
    fn all_integration_files_are_preflighted_before_any_write() {
        let temp = TempDir::new().unwrap();
        let terminal = temp.path().join("terminal.json");
        let vscode = temp.path().join(".vscode").join("settings.json");
        fs::create_dir_all(vscode.parent().unwrap()).unwrap();
        let original = serde_json::to_vec(&serde_json::json!({
            "profiles": {"list": [{
                "guid": windows_terminal::profile_guid("LOCI: demo"),
                "name": "LOCI: demo",
                "startingDirectory": temp.path(),
            }]},
        }))
        .unwrap();
        fs::write(&terminal, &original).unwrap();
        fs::write(&vscode, b"broken").unwrap();
        assert!(matches!(
            SettingsRemovalPlan::prepare(temp.path(), "demo", std::slice::from_ref(&terminal)),
            Err(IntegrationError::InvalidJson(_))
        ));
        assert_eq!(fs::read(&terminal).unwrap(), original);
        fs::write(
            &vscode,
            br#"{"terminal.integrated.defaultProfile.windows":"LOCI: demo"}"#,
        )
        .unwrap();
        let plan = SettingsRemovalPlan::prepare(
            temp.path(),
            "demo",
            &[terminal.clone(), terminal.clone()],
        )
        .unwrap();
        assert_eq!(plan.edits.len(), 2);
        plan.apply().unwrap();
        assert!(!vscode.exists());
        assert!(!vscode.parent().unwrap().exists());
        let remaining: Value = serde_json::from_slice(&fs::read(&terminal).unwrap()).unwrap();
        assert!(remaining["profiles"]["list"].as_array().unwrap().is_empty());
    }
}

#[derive(Debug, Clone, Default)]
pub struct VsCodeIntegration {
    pub platform: Option<String>,
    pub os_name: Option<String>,
}

impl VsCodeIntegration {
    fn key(&self) -> &'static str {
        if self.os_name.as_deref() == Some("nt")
            || self
                .platform
                .as_deref()
                .is_some_and(|p| p.starts_with("win"))
        {
            "terminal.integrated.profiles.windows"
        } else if self.platform.as_deref() == Some("darwin") {
            "terminal.integrated.profiles.osx"
        } else {
            "terminal.integrated.profiles.linux"
        }
    }
    pub fn apply(&self, profile: &LaunchProfile) -> IntegrationResult {
        let path = profile.starting_directory.join(".vscode/settings.json");
        let _lock = match crate::locking::acquire(&path) {
            Ok(lock) => lock,
            Err(error) => {
                return IntegrationResult {
                    identifier: profile.name.clone(),
                    warnings: vec![error.to_string()],
                    ..Default::default()
                };
            }
        };
        let mut doc = match read_json(&path) {
            Ok(v) => v,
            Err(_) => {
                return IntegrationResult {
                    identifier: profile.name.clone(),
                    warnings: vec![format!(
                        "Could not parse {}. Skipping VS Code terminal profile.",
                        path.display()
                    )],
                    ..Default::default()
                }
            }
        };
        let args = match profile_arguments(profile) {
            Ok(v) => v,
            Err(e) => {
                return IntegrationResult {
                    identifier: profile.name.clone(),
                    warnings: vec![e.to_string()],
                    ..Default::default()
                }
            }
        };
        let Some(profiles) = doc
            .entry(self.key())
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
        else {
            return IntegrationResult {
                identifier: profile.name.clone(),
                warnings: vec![format!(
                    "Could not parse {}. Skipping VS Code terminal profile.",
                    path.display()
                )],
                ..Default::default()
            };
        };
        let shell = crate::paths::normalize_extended_path(Path::new(&profile.shell_executable));
        let Some(entry) = profiles
            .entry(profile.name.clone())
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
        else {
            return IntegrationResult {
                identifier: profile.name.clone(),
                warnings: vec![format!(
                    "Invalid terminal profile in {}. Preserving it.",
                    path.display()
                )],
                ..Default::default()
            };
        };
        entry.extend(
            serde_json::json!({"path": shell, "args": args, "overrideName": true})
                .as_object()
                .unwrap()
                .clone(),
        );
        match write_json_atomic(&path, &doc) {
            Ok(()) => IntegrationResult {
                applied: true,
                identifier: profile.name.clone(),
                ..Default::default()
            },
            Err(e) => IntegrationResult {
                identifier: profile.name.clone(),
                warnings: vec![e.to_string()],
                ..Default::default()
            },
        }
    }
    pub fn remove(&self, name: &str, workspace: &Path) -> IntegrationResult {
        let path = workspace.join(".vscode/settings.json");
        let _lock = match crate::locking::acquire(&path) {
            Ok(lock) => lock,
            Err(error) => {
                return IntegrationResult {
                    identifier: name.into(),
                    warnings: vec![error.to_string()],
                    ..Default::default()
                };
            }
        };
        if !path.exists() {
            return IntegrationResult {
                identifier: name.into(),
                ..Default::default()
            };
        }
        let mut doc = match read_json(&path) {
            Ok(v) => v,
            Err(_) => {
                return IntegrationResult {
                    identifier: name.into(),
                    warnings: vec![format!(
                        "Could not parse {}. Skipping VS Code terminal profile removal.",
                        path.display()
                    )],
                    ..Default::default()
                }
            }
        };
        let removed = match remove_vscode_profile(&mut doc, &path, name) {
            Ok(removed) => removed,
            Err(error) => {
                return IntegrationResult {
                    identifier: name.into(),
                    warnings: vec![error.to_string()],
                    ..Default::default()
                }
            }
        };
        if !removed {
            return IntegrationResult {
                identifier: name.into(),
                ..Default::default()
            };
        }
        let result = if doc.is_empty() {
            fs::remove_file(&path).map_err(IntegrationError::Io)
        } else {
            write_json_atomic(&path, &doc)
        };
        match result {
            Ok(()) => {
                if let Some(parent) = path.parent() {
                    if let Err(error) = crate::helpers::remove_empty_directory(parent) {
                        return IntegrationResult {
                            applied: true,
                            identifier: name.into(),
                            warnings: vec![format!(
                                "could not remove {}: {error}",
                                parent.display()
                            )],
                        };
                    }
                }
                IntegrationResult {
                    applied: true,
                    identifier: name.into(),
                    ..Default::default()
                }
            }
            Err(e) => IntegrationResult {
                identifier: name.into(),
                warnings: vec![e.to_string()],
                ..Default::default()
            },
        }
    }
}

fn profile_arguments(profile: &LaunchProfile) -> Result<Vec<String>, IntegrationError> {
    let leaf = shell_leaf(&profile.shell_executable);
    let dir = crate::paths::normalize_extended_path(&profile.starting_directory)
        .to_string_lossy()
        .into_owned();
    let shell = crate::paths::normalize_extended_path(Path::new(&profile.shell_executable))
        .to_string_lossy()
        .into_owned();
    match leaf.as_str() {
        "pwsh" | "powershell" => Ok(vec![
            "-NoExit".into(),
            "-EncodedCommand".into(),
            encode_powershell_command(&format!(
                "Set-Location -LiteralPath '{}';{}",
                dir.replace('\'', "''"),
                if profile.launch_command.is_empty() {
                    String::new()
                } else {
                    format!(" {}", profile.launch_command)
                }
            )),
        ]),
        "cmd" => Ok(vec![
            "/k".into(),
            format!(
                "cd /d \"{}\"{}",
                dir.replace('"', "\\\""),
                if profile.launch_command.is_empty() {
                    String::new()
                } else {
                    format!(" && {}", profile.launch_command)
                }
            ),
        ]),
        "bash" | "dash" | "fish" | "ksh" | "sh" | "zsh" => Ok(vec![
            "-c".into(),
            format!(
                "cd -- {}{}; exec {}",
                bash_single_quote(&dir.replace('\\', "/")),
                if profile.launch_command.is_empty() {
                    String::new()
                } else {
                    format!("; {}", profile.launch_command)
                },
                bash_single_quote(&shell)
            ),
        ]),
        "wsl" => Ok(vec![
            "--".into(),
            "bash".into(),
            "-c".into(),
            format!(
                "cd -- \"$(wslpath -u {})\"{}; exec bash",
                bash_single_quote(&dir),
                if profile.launch_command.is_empty() {
                    String::new()
                } else {
                    format!("; {}", profile.launch_command)
                }
            ),
        ]),
        _ => Err(IntegrationError::UnsupportedShell(
            profile.shell_executable.clone(),
        )),
    }
}

#[cfg(windows)]
pub mod windows_terminal {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    pub fn settings_candidates(local_app_data: Option<&Path>) -> Vec<PathBuf> {
        let root = local_app_data
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from));
        let Some(root) = root else { return vec![] };
        [
            "Packages/Microsoft.WindowsTerminal_8wekyb3d8bbwe/LocalState/settings.json",
            "Packages/Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe/LocalState/settings.json",
            "Microsoft/Windows Terminal/settings.json",
        ]
        .iter()
        .map(|p| root.join(p))
        .collect()
    }

    pub fn profile_guid(name: &str) -> String {
        format!("{{{}}}", stable_guid(&format!("LOCI:{name}")))
    }
    pub fn is_available(path: Option<&Path>) -> bool {
        path.map(|p| p.is_file())
            .unwrap_or_else(|| settings_candidates(None).iter().any(|p| p.is_file()))
    }

    /// Read a managed profile without creating settings files.
    pub fn owned_profile(path: &Path, name: &str) -> Result<Option<Value>, IntegrationError> {
        let document = read_json(path)?;
        let Some(profiles) = document.get("profiles") else {
            return Ok(None);
        };
        let profiles = profiles
            .as_object()
            .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
        let Some(list) = profiles.get("list") else {
            return Ok(None);
        };
        let list = list
            .as_array()
            .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
        Ok(list
            .iter()
            .find(|profile| matches_managed_profile(profile, name))
            .cloned())
    }

    pub fn apply(
        path: &Path,
        profile: &LaunchProfile,
    ) -> Result<IntegrationResult, IntegrationError> {
        let _lock = crate::locking::acquire(path)?;
        let guid = profile_guid(&profile.name);
        let mut doc = read_json(path)?;
        let profiles = doc
            .entry("profiles")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
        let list = profiles
            .entry("list")
            .or_insert_with(|| Value::Array(vec![]))
            .as_array_mut()
            .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
        let starting_directory = crate::paths::normalize_extended_path(&profile.starting_directory);
        let mut entry = serde_json::json!({"guid":guid,"name":profile.name,"startingDirectory":starting_directory,"commandline":wrap_command_for_shell(&profile.shell_executable,&profile.launch_command)?,"tabTitle":if profile.tab_title.is_empty(){profile.name.clone()}else{profile.tab_title.clone()},"suppressApplicationTitle":profile.suppress_app_title,"hidden":false});
        if !profile.icon.is_empty() {
            entry["icon"] = Value::String(profile.icon.clone());
        }
        if !profile.tab_color.is_empty() {
            entry["tabColor"] = Value::String(profile.tab_color.clone());
        }
        if let Some(existing) = list
            .iter_mut()
            .find(|v| matches_managed_profile(v, &profile.name))
        {
            let existing = existing
                .as_object_mut()
                .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
            existing.extend(entry.as_object().unwrap().clone());
            if profile.icon.is_empty() {
                existing.remove("icon");
            }
            if profile.tab_color.is_empty() {
                existing.remove("tabColor");
            }
        } else {
            list.push(entry)
        }
        write_json_atomic(path, &doc)?;
        Ok(IntegrationResult {
            applied: true,
            identifier: guid,
            ..Default::default()
        })
    }
    pub fn remove(path: &Path, name: &str) -> Result<IntegrationResult, IntegrationError> {
        remove_matching(path, name, None)
    }

    pub fn remove_for_workspace(
        path: &Path,
        name: &str,
        workspace: &Path,
    ) -> Result<IntegrationResult, IntegrationError> {
        remove_matching(path, name, Some(workspace))
    }

    fn remove_matching(
        path: &Path,
        name: &str,
        workspace: Option<&Path>,
    ) -> Result<IntegrationResult, IntegrationError> {
        let _lock = crate::locking::acquire(path)?;
        let guid = profile_guid(name);
        let mut doc = read_json(path)?;
        let removed = remove_profile_document(&mut doc, path, name, workspace)?;
        if removed {
            write_json_atomic(path, &doc)?;
        }
        Ok(IntegrationResult {
            applied: removed,
            identifier: guid,
            ..Default::default()
        })
    }

    pub(super) fn remove_profile_document(
        doc: &mut Map<String, Value>,
        path: &Path,
        name: &str,
        workspace: Option<&Path>,
    ) -> Result<bool, IntegrationError> {
        let guid = profile_guid(name);
        let mut removed = false;
        let mut removed_guids = Vec::new();
        let mut retained_matching_profile = false;
        if let Some(profiles) = doc.get_mut("profiles") {
            let profiles = profiles
                .as_object_mut()
                .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
            if let Some(list) = profiles.get_mut("list") {
                let list = list
                    .as_array_mut()
                    .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
                let before = list.len();
                list.retain(|profile| {
                    if matches_managed_profile(profile, name) {
                        if let Some(workspace) = workspace {
                            let matches_workspace = profile
                                .get("startingDirectory")
                                .and_then(Value::as_str)
                                .is_some_and(|directory| {
                                    crate::paths::same_identity(Path::new(directory), workspace)
                                        .unwrap_or(false)
                                });
                            if !matches_workspace {
                                retained_matching_profile = true;
                                return true;
                            }
                        }
                        if let Some(guid) = profile.get("guid").and_then(Value::as_str) {
                            removed_guids.push(guid.to_owned());
                        }
                        false
                    } else {
                        true
                    }
                });
                removed = before != list.len();
            }
        }
        if doc
            .get("defaultProfile")
            .and_then(Value::as_str)
            .is_some_and(|value| {
                !retained_matching_profile
                    && (value.eq_ignore_ascii_case(&guid)
                        || removed_guids
                            .iter()
                            .any(|guid| value.eq_ignore_ascii_case(guid)))
            })
        {
            doc.remove("defaultProfile");
            removed = true;
        }
        Ok(removed)
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CleanupResult {
        pub removed: Vec<String>,
        pub backup: Option<PathBuf>,
    }

    fn workspace_name(profile_name: &str) -> Option<&str> {
        profile_name
            .strip_prefix("LOCI: ")
            .filter(|name| !name.is_empty())
    }

    fn matches_managed_profile(profile: &Value, name: &str) -> bool {
        let Some(guid) = profile.get("guid").and_then(Value::as_str) else {
            return false;
        };
        guid.eq_ignore_ascii_case(&profile_guid(name))
            || workspace_name(name).is_some_and(|workspace| {
                profile.get("name").and_then(Value::as_str) == Some(name)
                    && guid.eq_ignore_ascii_case(&profile_guid(workspace))
            })
    }

    fn is_loci_profile(profile: &Value, workspace: &str) -> bool {
        let name = format!("LOCI: {workspace}");
        profile.get("name").and_then(Value::as_str) == Some(&name)
            && matches_managed_profile(profile, &name)
    }

    fn is_stale(profile_name: &str, work_root: &Path) -> Result<bool, IntegrationError> {
        let Some(name) = workspace_name(profile_name) else {
            return Ok(false);
        };
        let Ok(workspace) = crate::paths::workspace_path(name, work_root) else {
            return Ok(false);
        };
        match crate::store::read(&workspace) {
            Ok(_) => Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error.into()),
        }
    }

    pub fn cleanup(
        path: &Path,
        requested_names: &[String],
        review: bool,
        work_root: &Path,
    ) -> Result<CleanupResult, IntegrationError> {
        let _lock = if review {
            None
        } else {
            Some(crate::locking::acquire(path)?)
        };
        if requested_names.is_empty() && !review {
            return Err(IntegrationError::InvalidInput(
                "cleanup requires profile names or --review".into(),
            ));
        }
        let doc = read_json(path)?;
        let list = doc
            .get("profiles")
            .and_then(Value::as_object)
            .and_then(|p| p.get("list"))
            .and_then(Value::as_array)
            .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
        let mut stale = Vec::new();
        for profile in list {
            let Some(name) = profile.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(workspace) = workspace_name(name) else {
                continue;
            };
            if is_loci_profile(profile, workspace) && is_stale(name, work_root)? {
                stale.push(name.to_owned());
            }
        }
        if review {
            return Ok(CleanupResult {
                removed: stale,
                backup: None,
            });
        }
        let mut selected = Vec::new();
        for requested in requested_names {
            if !stale.iter().any(|name| name == requested) {
                return Err(IntegrationError::InvalidInput(format!(
                    "profile {requested:?} is not a stale LOCI profile"
                )));
            }
            selected.push(requested.clone());
        }
        let selected_set: std::collections::HashSet<_> = selected.iter().cloned().collect();
        let mut changed = doc.clone();
        let list = changed
            .get_mut("profiles")
            .and_then(Value::as_object_mut)
            .and_then(|p| p.get_mut("list"))
            .and_then(Value::as_array_mut)
            .ok_or_else(|| IntegrationError::InvalidJson(path.to_owned()))?;
        list.retain(|profile| {
            let Some(name) = profile.get("name").and_then(Value::as_str) else {
                return true;
            };
            let Some(workspace) = workspace_name(name) else {
                return true;
            };
            !(selected_set.contains(name) && is_loci_profile(profile, workspace))
        });
        let backup = if selected.is_empty() {
            None
        } else {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let backup = path.with_file_name(format!(
                "{}.{}.bak",
                path.file_name().unwrap_or_default().to_string_lossy(),
                stamp
            ));
            fs::copy(path, &backup)?;
            write_json_atomic(path, &changed)?;
            Some(backup)
        };
        Ok(CleanupResult {
            removed: selected,
            backup,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tempfile::TempDir;

        #[test]
        fn vscode_profile_round_trips_and_removes() {
            let temp = TempDir::new().unwrap();
            let workspace = temp.path().join("workspace");
            let profile = LaunchProfile {
                name: "demo".into(),
                starting_directory: workspace.clone(),
                shell_executable: "bash".into(),
                launch_command: "echo hi".into(),
                tab_title: String::new(),
                icon: String::new(),
                tab_color: String::new(),
                suppress_app_title: false,
            };
            let integration = VsCodeIntegration::default();
            assert!(integration.apply(&profile).applied);
            assert!(integration.remove("demo", &workspace).applied);
        }

        #[test]
        fn cleanup_creates_backup_and_preserves_unrelated_profiles() {
            let temp = TempDir::new().unwrap();
            let settings = temp.path().join("settings.json");
            let stale = "LOCI: gone";
            let unrelated = serde_json::json!({"guid":"other","name":"Other","source":"keep"});
            let original = serde_json::json!({"theme":"dark","profiles":{"list":[
                {"guid":profile_guid("gone"),"name":stale,"hidden":false},
                unrelated
            ]}});
            fs::write(&settings, serde_json::to_vec(&original).unwrap()).unwrap();
            let result = cleanup(
                &settings,
                &[stale.to_owned()],
                false,
                &temp.path().join("work"),
            )
            .unwrap();
            assert_eq!(result.removed, vec![stale]);
            assert!(result.backup.as_ref().is_some_and(|path| path.is_file()));
            let document: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
            assert_eq!(document["theme"], "dark");
            assert_eq!(document["profiles"]["list"], serde_json::json!([unrelated]));
        }

        #[test]
        fn cleanup_rejects_missing_or_non_stale_names_without_mutating() {
            let temp = TempDir::new().unwrap();
            let settings = temp.path().join("settings.json");
            let original = br#"{"profiles":{"list":[{"guid":"other","name":"Other"}]}}"#;
            fs::write(&settings, original).unwrap();
            let error =
                cleanup(&settings, &["LOCI: missing".to_owned()], false, temp.path()).unwrap_err();
            assert!(matches!(error, IntegrationError::InvalidInput(_)));
            assert_eq!(fs::read(&settings).unwrap(), original);
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        }

        #[test]
        fn cleanup_review_is_read_only() {
            let temp = TempDir::new().unwrap();
            let settings = temp.path().join("settings.json");
            let original = serde_json::json!({"profiles":{"list":[
                {"guid":profile_guid("LOCI: gone"),"name":"LOCI: gone"}
            ]}});
            fs::write(&settings, serde_json::to_vec(&original).unwrap()).unwrap();
            let result = cleanup(&settings, &[], true, &temp.path().join("work")).unwrap();
            assert_eq!(result.removed, vec!["LOCI: gone"]);
            assert!(result.backup.is_none());
            assert_eq!(
                serde_json::from_slice::<Value>(&fs::read(&settings).unwrap()).unwrap(),
                original
            );
        }

        #[test]
        fn cleanup_accepts_legacy_loci_guid_by_reserved_name() {
            let temp = TempDir::new().unwrap();
            let settings = temp.path().join("settings.json");
            let original = serde_json::json!({"profiles":{"list":[
                {"guid":profile_guid("legacy"),"name":"LOCI: legacy"}
            ]}});
            fs::write(&settings, serde_json::to_vec(&original).unwrap()).unwrap();
            let result = cleanup(&settings, &[], true, &temp.path().join("work")).unwrap();
            assert_eq!(result.removed, vec!["LOCI: legacy"]);
        }

        #[test]
        fn owned_profile_recovers_only_managed_current_or_legacy_identity() {
            let temp = TempDir::new().unwrap();
            let settings = temp.path().join("settings.json");
            for guid in [profile_guid("LOCI: example"), profile_guid("example")] {
                let managed = serde_json::json!({
                    "guid":guid.to_uppercase(), "name":"LOCI: example",
                    "icon":"custom.ico", "tabColor":"#123456", "suppressApplicationTitle":false
                });
                let original = serde_json::to_vec(&serde_json::json!({"profiles":{"list":[
                    {"guid":"unrelated", "name":"LOCI: example", "icon":"not-ours.ico"},
                    managed
                ]}}))
                .unwrap();
                fs::write(&settings, &original).unwrap();
                assert_eq!(
                    owned_profile(&settings, "LOCI: example").unwrap(),
                    Some(managed)
                );
                assert!(owned_profile(&settings, "LOCI: absent").unwrap().is_none());
                assert_eq!(fs::read(&settings).unwrap(), original);
                assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
            }
        }

        #[test]
        fn owned_profile_distinguishes_absence_from_invalid_settings() {
            let temp = TempDir::new().unwrap();
            let settings = temp.path().join("settings.json");
            assert!(owned_profile(&settings, "LOCI: absent").unwrap().is_none());
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
            for invalid in [r#"{"profiles":[]}"#, r#"{"profiles":{"list":{}}}"#, "{"] {
                fs::write(&settings, invalid).unwrap();
                assert!(matches!(
                    owned_profile(&settings, "LOCI: absent"),
                    Err(IntegrationError::InvalidJson(_))
                ));
            }
        }

        #[test]
        fn cleanup_does_not_treat_invalid_metadata_as_an_orphan() {
            let temp = TempDir::new().unwrap();
            let settings = temp.path().join("settings.json");
            let workspace = temp.path().join("work").join("invalid");
            let metadata = crate::store::metadata_path(&workspace);
            fs::create_dir_all(metadata.parent().unwrap()).unwrap();
            fs::write(metadata, "{broken").unwrap();
            fs::write(
                &settings,
                serde_json::to_vec(&serde_json::json!({"profiles":{"list":[
                    {"guid":profile_guid("LOCI: invalid"),"name":"LOCI: invalid"}
                ]}}))
                .unwrap(),
            )
            .unwrap();
            let before = fs::read(&settings).unwrap();
            for review in [true, false] {
                let error = cleanup(
                    &settings,
                    &["LOCI: invalid".into()],
                    review,
                    &temp.path().join("work"),
                )
                .unwrap_err();
                assert!(error.to_string().contains("workspace.json"));
                assert_eq!(fs::read(&settings).unwrap(), before);
            }
            let future = serde_json::json!({
                "schema_version": 10,
                "min_reader_version": 10,
                "name": "invalid",
                "path": workspace,
                "branch": "main",
                "active_repos": [],
                "helper_repos": []
            });
            fs::write(
                crate::store::metadata_path(&workspace),
                serde_json::to_vec(&future).unwrap(),
            )
            .unwrap();
            let error = cleanup(&settings, &[], true, &temp.path().join("work")).unwrap_err();
            assert!(error.to_string().contains("requires reader version 10"));
            assert_eq!(fs::read(&settings).unwrap(), before);

            let mut compatible = future;
            compatible["min_reader_version"] = 9.into();
            fs::write(
                crate::store::metadata_path(&workspace),
                serde_json::to_vec(&compatible).unwrap(),
            )
            .unwrap();
            assert!(cleanup(&settings, &[], true, &temp.path().join("work"))
                .unwrap()
                .removed
                .is_empty());
            assert_eq!(fs::read(&settings).unwrap(), before);
        }

        #[test]
        fn malformed_settings_json_returns_invalid_json() {
            let temp = TempDir::new().unwrap();
            let settings = temp.path().join("settings.json");
            fs::write(&settings, b"{").unwrap();
            let profile = LaunchProfile {
                name: "LOCI: malformed".into(),
                starting_directory: temp.path().into(),
                shell_executable: "pwsh.exe".into(),
                launch_command: String::new(),
                tab_title: String::new(),
                icon: String::new(),
                tab_color: String::new(),
                suppress_app_title: true,
            };
            let error = apply(&settings, &profile).unwrap_err();
            assert!(matches!(
                error,
                IntegrationError::InvalidJson(path) if path == settings
            ));
        }

        #[test]
        fn shell_leaf_accepts_uppercase_exe_suffix() {
            assert_eq!(shell_leaf(r"C:\Windows\System32\CMD.EXE"), "cmd");
        }
    }
}
