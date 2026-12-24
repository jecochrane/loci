//! Persistent agent-session markers and portable launch composition.
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

pub const MARKER_FILE: &str = "session.started";
pub const SUPPORTED_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("invalid session marker: {0}")]
    Invalid(String),
    #[error("unsupported session marker schema version {0}")]
    Unsupported(u32),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("session command exited with status {0}")]
    Exit(i32),
    #[error("{launch}; restoring the session marker also failed: {cleanup}")]
    Cleanup {
        #[source]
        launch: Box<SessionError>,
        cleanup: std::io::Error,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct SessionMarker {
    pub schema_version: u32,
    pub state: String,
    pub identity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(flatten)]
    pub unknown_fields: serde_json::Map<String, serde_json::Value>,
}
pub fn read_marker(path: &Path) -> Result<Option<SessionMarker>, SessionError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| SessionError::Invalid(error.to_string()))?;
    let marker: SessionMarker =
        serde_json::from_value(value).map_err(|e| SessionError::Invalid(e.to_string()))?;
    if marker.schema_version != SUPPORTED_SCHEMA_VERSION {
        return Err(SessionError::Unsupported(marker.schema_version));
    }
    if !matches!(marker.state.as_str(), "started" | "not_started") || !is_guid(&marker.identity) {
        return Err(SessionError::Invalid(
            "state and identity must be valid".into(),
        ));
    }
    Ok(Some(marker))
}

fn is_guid(value: &str) -> bool {
    let groups = [8, 4, 4, 4, 12];
    let mut parts = value.split('-');
    groups.iter().all(|length| {
        parts.next().is_some_and(|part| {
            part.len() == *length && part.bytes().all(|b| b.is_ascii_hexdigit())
        })
    }) && parts.next().is_none()
}

pub fn is_valid_session_id(value: &str) -> bool {
    is_guid(value)
}
pub fn write_marker_atomic(path: &Path, marker: &SessionMarker) -> Result<(), SessionError> {
    crate::persistence::atomic_write(
        path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(marker)
                .map_err(|e| SessionError::Invalid(e.to_string()))?
        )
        .as_bytes(),
    )?;
    Ok(())
}
pub fn remove_marker(path: &Path) -> Result<(), SessionError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
pub fn stable_guid(text: &str) -> String {
    crate::integrations::stable_guid(text)
}

pub fn new_session_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut value = stable_guid(&format!("LociSessionId:{}:{nanos}", std::process::id()))
        .chars()
        .collect::<Vec<_>>();
    value[14] = '4';
    value[19] = '8';
    value.into_iter().collect()
}
pub fn expand_command_template(
    t: &str,
    id: &str,
    name: &str,
    workspace: &str,
    path: &str,
    launch: &str,
) -> String {
    [
        ("{SessionId}", id),
        ("{SessionName}", name),
        ("{WorkspaceName}", workspace),
        ("{WorkspacePath}", path),
        ("{LaunchCommand}", launch),
    ]
    .into_iter()
    .fold(t.to_owned(), |s, (k, v)| s.replace(k, v))
}
pub fn build_session_launch_command(
    path: &Path,
    identity: &str,
    start: &str,
    resume: &str,
) -> String {
    let e = |v: &str| base64::engine::general_purpose::STANDARD.encode(v);
    format!(
        "loci session-launch --marker-b64 {} --identity {} --start-b64 {} --resume-b64 {}",
        e(&path.join(".loci").join(MARKER_FILE).to_string_lossy()),
        identity,
        e(start),
        e(resume)
    )
}
pub fn run_persistent_session(
    marker: &Path,
    identity: &str,
    start: &str,
    resume: &str,
) -> Result<i32, SessionError> {
    let _lock = crate::locking::acquire(marker)?;
    run_persistent_session_with(marker, identity, start, resume, run_shell)
}

fn run_persistent_session_with(
    marker: &Path,
    identity: &str,
    start: &str,
    resume: &str,
    launch: impl FnOnce(&str) -> Result<i32, SessionError>,
) -> Result<i32, SessionError> {
    if !is_valid_session_id(identity) {
        return Err(SessionError::Invalid("identity must be a GUID".into()));
    }
    let old = read_marker(marker)?;
    let previous_bytes = match fs::read(marker) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let resume_now = old
        .as_ref()
        .is_some_and(|m| m.identity == identity && m.state == "started");
    if !resume_now {
        write_marker_atomic(
            marker,
            &SessionMarker {
                schema_version: SUPPORTED_SCHEMA_VERSION,
                state: "started".into(),
                identity: identity.into(),
                updated_at: Some(timestamp()),
                unknown_fields: old.map(|m| m.unknown_fields).unwrap_or_default(),
            },
        )?
    }
    let result = launch(if resume_now { resume } else { start });
    if !resume_now && !matches!(result, Ok(0)) {
        let restore = match previous_bytes {
            Some(bytes) => crate::persistence::atomic_write(marker, &bytes),
            None => match fs::remove_file(marker) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        };
        if let Err(cleanup) = restore {
            return Err(SessionError::Cleanup {
                launch: Box::new(match result {
                    Ok(code) => SessionError::Exit(code),
                    Err(error) => error,
                }),
                cleanup,
            });
        }
    }
    result
}
fn run_shell(command: &str) -> Result<i32, SessionError> {
    #[cfg(windows)]
    let s = {
        use std::os::windows::process::CommandExt;
        Command::new(std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into()))
            .raw_arg(format!("/d /s /c \"{command}\""))
            .status()?
    };
    #[cfg(not(windows))]
    let s = Command::new("/bin/sh").args(["-c", command]).status()?;
    Ok(s.code().unwrap_or(1))
}
fn timestamp() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = duration.as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        day_seconds / 3_600,
        day_seconds / 60 % 60,
        day_seconds % 60,
        duration.subsec_millis()
    )
}
pub fn add_copilot_session_arguments(command: &str, id: &str) -> Result<String, SessionError> {
    for t in shell_words(command) {
        if [
            "--session-id",
            "--resume",
            "-r",
            "--continue",
            "--name",
            "-n",
        ]
        .iter()
        .any(|f| t == *f || t.starts_with(&format!("{f}=")))
        {
            return Err(SessionError::Invalid(
                "launch command already contains a Copilot session flag".into(),
            ));
        }
    }
    Ok(format!("{} --session-id {}", command.trim(), id))
}

#[derive(Debug, Clone, Default)]
pub struct EffectiveLaunchCommandRequest {
    pub launch_command: String,
    pub model: Option<String>,
    pub persist_agent_session: bool,
    pub agent_session_id: String,
    pub agent_session_name: String,
    pub workspace_name: String,
    pub workspace_path: String,
    pub resume_command_template: String,
    pub start_command_template: String,
    pub agent: String,
    pub agency: bool,
    pub yolo: bool,
}

pub fn compute_effective_launch_command(
    request: &EffectiveLaunchCommandRequest,
) -> Result<String, SessionError> {
    let registry = crate::agents::AgentRegistry::load()
        .map_err(|error| SessionError::Invalid(error.to_string()))?;
    compute_effective_launch_command_with_registry(request, &registry)
}

pub fn compute_effective_launch_command_with_registry(
    request: &EffectiveLaunchCommandRequest,
    registry: &crate::agents::AgentRegistry,
) -> Result<String, SessionError> {
    if request.yolo && request.agent.is_empty() {
        return Err(SessionError::Invalid(
            "--yolo requires a known --agent".into(),
        ));
    }
    let mut launch = request.launch_command.clone();
    let mut resume_template = request.resume_command_template.clone();
    let mut start_template = request.start_command_template.clone();
    if request.agency
        && ((!launch.is_empty() && !is_copilot_command(&launch))
            || (launch.is_empty() && request.agent != "copilot")
            || (!launch.is_empty() && !request.agent.is_empty() && request.agent != "copilot"))
    {
        return Err(SessionError::Invalid(
            "--agency requires a Copilot launch command".into(),
        ));
    }
    if request.agency && !launch.is_empty() && is_copilot_command(&launch) {
        let first = shell_words(&launch)
            .first()
            .and_then(|word| command_executable_name(word))
            .map(|name| name.to_ascii_lowercase());
        if !matches!(first.as_deref(), Some("agency" | "agency.exe")) {
            launch = format!("agency {launch}");
        }
    }
    if !request.agent.is_empty() {
        if !resume_template.is_empty() || !start_template.is_empty() {
            return Err(SessionError::Invalid(
                "--agent cannot be combined with command templates".into(),
            ));
        }
        let entry = registry
            .get(&request.agent)
            .ok_or_else(|| SessionError::Invalid(format!("unknown agent '{}'", request.agent)))?;
        if request.yolo {
            let flag = entry.yolo_flag.as_deref().ok_or_else(|| {
                SessionError::Invalid(format!(
                    "--yolo is not supported by agent '{}'",
                    request.agent
                ))
            })?;
            if launch.is_empty() {
                launch = format!(
                    "{} {}",
                    if request.agency { "agency" } else { "" }.trim(),
                    entry.base_command
                )
                .trim()
                .to_owned();
            }
            if !shell_words(&launch).iter().any(|token| token == flag) {
                launch = format!("{} {}", launch, flag);
            }
        } else if launch.is_empty() {
            launch = if request.agency {
                format!("agency {}", entry.base_command)
            } else {
                entry.base_command.clone()
            };
        }
        if entry.composer == "template" {
            resume_template = entry.resume_template.clone().unwrap_or_default();
            start_template = entry.start_template.clone().unwrap_or_default();
            if request.yolo {
                let flag = entry.yolo_flag.as_deref().unwrap();
                resume_template = format!("{} {}", resume_template, flag);
                if !start_template.is_empty() {
                    start_template = format!("{} {}", start_template, flag);
                }
            }
        }
    }
    if let Some(model) = request.model.as_deref() {
        if request.agent != "copilot" && !is_copilot_command(&launch) {
            return Err(SessionError::Invalid(
                "--model requires a Copilot launch command".into(),
            ));
        }
        if !shell_words(&launch)
            .iter()
            .any(|token| token == "--model" || token.starts_with("--model="))
        {
            launch = format!("{launch} --model {model}");
        }
    }
    if !request.persist_agent_session {
        return Ok(launch);
    }
    if request.agent_session_id.is_empty() {
        return Err(SessionError::Invalid(
            "persistent sessions require an agent session id".into(),
        ));
    }
    let name = if request.agent_session_name.is_empty() {
        format!("LOCI: {}", request.workspace_name)
    } else {
        request.agent_session_name.clone()
    };
    if !start_template.is_empty() && resume_template.is_empty() {
        return Err(SessionError::Invalid(
            "start command template requires resume command template".into(),
        ));
    }
    if !resume_template.is_empty() {
        let resume = expand_command_template(
            &resume_template,
            &request.agent_session_id,
            &name,
            &request.workspace_name,
            &request.workspace_path,
            &launch,
        );
        if start_template.is_empty() {
            return Ok(resume);
        }
        let start = expand_command_template(
            &start_template,
            &request.agent_session_id,
            &name,
            &request.workspace_name,
            &request.workspace_path,
            &launch,
        );
        let identity = stable_guid(&format!(
            "LociSession:{}\n{}",
            if request.agent.is_empty() {
                "custom"
            } else {
                &request.agent
            },
            request.agent_session_id
        ));
        return Ok(build_session_launch_command(
            Path::new(&request.workspace_path),
            &identity,
            &start,
            &resume,
        ));
    }
    if launch.is_empty() {
        return Err(SessionError::Invalid(
            "persistent sessions require a launch command".into(),
        ));
    }
    if is_copilot_command(&launch) {
        add_copilot_session_arguments(&launch, &request.agent_session_id)
    } else {
        Err(SessionError::Invalid(
            "persistent sessions require a resume command template for non-Copilot agents".into(),
        ))
    }
}

fn shell_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for ch in command.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '\'' | '"') => quote = Some(ch),
            (None, c) if c.is_whitespace() => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            (None, c) => current.push(c),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Extracts the final path component of a launch command token, treating
/// both `/` and `\` as separators regardless of the host platform. Launch
/// commands may reference Windows-style paths even when evaluated on
/// non-Windows CI runners (and vice versa), so this must not rely on
/// `std::path::Path`, whose separator handling is platform-specific.
fn command_executable_name(word: &str) -> Option<String> {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    if name.is_empty() {
        None
    } else {
        Some(name.to_owned())
    }
}

fn is_copilot_command(command: &str) -> bool {
    let words = shell_words(command);
    let executable =
        |word: &str| command_executable_name(word).map(|name| name.to_ascii_lowercase());
    let Some(first) = words.first().and_then(|word| executable(word)) else {
        return false;
    };
    if matches!(first.as_str(), "copilot" | "copilot.exe") {
        return true;
    }

    if !matches!(first.as_str(), "agency" | "agency.exe") {
        return false;
    }
    let mut index = 1;
    while index < words.len() {
        let token = &words[index];
        if token.starts_with('-') {
            if !token.contains('=') && matches!(token.as_str(), "--verbosity" | "--log-dir") {
                index += 1;
            }
            index += 1;
            continue;
        }
        return executable(token)
            .is_some_and(|name| matches!(name.as_str(), "copilot" | "copilot.exe" | "cp"));
    }
    false
}

pub fn remove_agency_prefix(command: &str) -> String {
    command
        .strip_prefix("agency ")
        .or_else(|| command.strip_prefix("agency.exe "))
        .unwrap_or(command)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn marker_preserves_unknown_fields() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("session.started");
        let marker = SessionMarker {
            schema_version: SUPPORTED_SCHEMA_VERSION,
            state: "started".into(),
            identity: "00000000-0000-0000-0000-000000000001".into(),
            updated_at: Some("2026-08-10T00:00:00Z".into()),
            unknown_fields: serde_json::Map::from_iter([(
                "future".into(),
                serde_json::json!(true),
            )]),
        };
        write_marker_atomic(&path, &marker).unwrap();
        assert_eq!(
            read_marker(&path).unwrap().unwrap().unknown_fields["future"],
            true
        );
        let serialized = fs::read_to_string(&path).unwrap();
        assert!(serialized.contains("\"schema_version\": 2"));
        assert!(serialized.contains("\"updated_at\""));
        assert!(!serialized.contains("\"updatedAt\""));
    }

    #[test]
    fn marker_rejects_invalid_state_and_unsupported_schema_versions() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("session.started");
        fs::write(
            &path,
            r#"{"schema_version":1,"state":"started","identity":"00000000-0000-0000-0000-000000000001"}"#,
        )
        .unwrap();
        assert!(matches!(
            read_marker(&path),
            Err(SessionError::Unsupported(1))
        ));

        fs::write(
            &path,
            r#"{"schema_version":3,"state":"started","identity":"00000000-0000-0000-0000-000000000001"}"#,
        )
        .unwrap();
        assert!(matches!(
            read_marker(&path),
            Err(SessionError::Unsupported(3))
        ));

        fs::write(
            &path,
            r#"{"schemaVersion":2,"state":"started","identity":"00000000-0000-0000-0000-000000000001"}"#,
        )
        .unwrap();
        assert!(matches!(read_marker(&path), Err(SessionError::Invalid(_))));
    }

    #[test]
    fn marker_rejects_plaintext_and_invalid_json_without_migration() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("session.started");
        fs::write(&path, "00000000-0000-0000-0000-000000000001").unwrap();
        assert!(matches!(read_marker(&path), Err(SessionError::Invalid(_))));

        fs::write(&path, "{not-json").unwrap();
        assert!(matches!(read_marker(&path), Err(SessionError::Invalid(_))));
    }

    #[test]
    fn persistent_session_resumes_then_removes_marker_after_failed_start() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("session.started");
        let failing = if cfg!(windows) { "exit /b 7" } else { "exit 7" };
        assert_eq!(
            run_persistent_session(
                &path,
                "00000000-0000-0000-0000-000000000001",
                failing,
                failing
            )
            .unwrap(),
            7
        );
        assert!(!path.exists());

        let succeeding = if cfg!(windows) { "exit /b 0" } else { "true" };
        assert_eq!(
            run_persistent_session(
                &path,
                "00000000-0000-0000-0000-000000000001",
                succeeding,
                succeeding
            )
            .unwrap(),
            0
        );
        let marker = read_marker(&path).unwrap().unwrap();
        assert_eq!(marker.identity, "00000000-0000-0000-0000-000000000001");
        assert_eq!(marker.state, "started");
        assert_eq!(
            run_persistent_session(
                &path,
                "00000000-0000-0000-0000-000000000001",
                failing,
                succeeding
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn failed_spawn_restores_previous_identity_and_exact_bytes() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join(MARKER_FILE);
        let original = br#"{"schema_version":2,"state":"started","identity":"00000000-0000-0000-0000-000000000001","custom":42}"#;
        fs::write(&path, original).unwrap();
        let error = run_persistent_session_with(
            &path,
            "00000000-0000-0000-0000-000000000002",
            "start",
            "resume",
            |_| Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing shell").into()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("missing shell"));
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::remove_file(&path).unwrap();
        assert!(run_persistent_session_with(
            &path,
            "00000000-0000-0000-0000-000000000002",
            "start",
            "resume",
            |_| Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing shell").into()),
        )
        .is_err());
        assert!(!path.exists());
    }

    #[test]
    fn failed_resume_preserves_existing_marker() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join(MARKER_FILE);
        let original = br#"{"schema_version":2,"state":"started","identity":"00000000-0000-0000-0000-000000000001"}"#;
        fs::write(&path, original).unwrap();
        assert_eq!(
            run_persistent_session_with(
                &path,
                "00000000-0000-0000-0000-000000000001",
                "start",
                "resume",
                |command| {
                    assert_eq!(command, "resume");
                    Ok(7)
                },
            )
            .unwrap(),
            7
        );
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn persistent_session_resumes_after_successful_start() {
        fs::create_dir_all("target").unwrap();
        let temp = tempfile::Builder::new()
            .prefix("session-test-")
            .tempdir_in("target")
            .unwrap();
        let path = temp.path().join(MARKER_FILE);
        let other = temp.path().join("other.started");
        let id = "00000000-0000-0000-0000-000000000001";
        run_persistent_session_with(&path, id, "start", "resume", |command| {
            assert_eq!(command, "start");
            let overlapping =
                run_persistent_session_with(&path, id, "start", "resume", |command| {
                    assert_eq!(command, "resume");
                    Ok(0)
                })
                .unwrap();
            assert_eq!(overlapping, 0);
            assert_eq!(
                run_persistent_session_with(&other, id, "start", "resume", |_| Ok(0)).unwrap(),
                0
            );
            Ok(0)
        })
        .unwrap();
        assert_eq!(read_marker(&path).unwrap().unwrap().state, "started");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    }

    #[test]
    fn workspace_session_launch_creates_only_its_marker() {
        fs::create_dir_all("target").unwrap();
        let temp = tempfile::Builder::new()
            .prefix("session-test-")
            .tempdir_in("target")
            .unwrap();
        let workspace = temp.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        let marker = workspace.join(".loci").join(MARKER_FILE);
        run_persistent_session_with(
            &marker,
            "00000000-0000-0000-0000-000000000001",
            "start",
            "resume",
            |command| {
                assert_eq!(command, "start");
                assert_eq!(read_marker(&marker)?.unwrap().state, "started");
                Ok(0)
            },
        )
        .unwrap();
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&workspace).unwrap().count(), 1);
        assert_eq!(fs::read_dir(marker.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn cleanup_failure_retains_original_spawn_error_as_source() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join(MARKER_FILE);
        let error = run_persistent_session_with(
            &path,
            "00000000-0000-0000-0000-000000000001",
            "start",
            "resume",
            |_| {
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
                Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing shell").into())
            },
        )
        .unwrap_err();
        assert!(matches!(error, SessionError::Cleanup { .. }));
        assert!(error.to_string().contains("missing shell"));
        assert!(std::error::Error::source(&error)
            .unwrap()
            .to_string()
            .contains("missing shell"));
    }

    #[test]
    fn known_agent_templates_and_yolo_use_registry_flags() {
        let request = EffectiveLaunchCommandRequest {
            launch_command: String::new(),
            model: None,
            persist_agent_session: true,
            agent_session_id: "session-1".into(),
            agent_session_name: String::new(),
            workspace_name: "demo".into(),
            workspace_path: "C:\\work\\demo".into(),
            resume_command_template: String::new(),
            start_command_template: String::new(),
            agent: "claude".into(),
            agency: false,
            yolo: true,
        };
        let result = compute_effective_launch_command(&request).unwrap();
        assert!(result.starts_with("loci session-launch "));
        assert!(result.contains("--resume-b64"));
    }

    #[test]
    fn quoted_copilot_commands_are_not_wrapped_recursively() {
        let request = EffectiveLaunchCommandRequest {
            launch_command: "\"C:\\Program Files\\copilot.exe\" --model fast".into(),
            model: None,
            persist_agent_session: true,
            agent_session_id: "session-1".into(),
            agent_session_name: String::new(),
            workspace_name: "demo".into(),
            workspace_path: "C:\\work\\demo".into(),
            resume_command_template: String::new(),
            start_command_template: String::new(),
            agent: String::new(),
            agency: false,
            yolo: false,
        };
        let result = compute_effective_launch_command(&request).unwrap();
        assert!(result.contains("--session-id session-1"));
        assert!(result.starts_with("\"C:\\Program Files\\copilot.exe\""));
    }

    #[test]
    fn agency_copilot_commands_receive_persistent_session_arguments() {
        let request = EffectiveLaunchCommandRequest {
            launch_command: "agency copilot --yolo".into(),
            model: None,
            persist_agent_session: true,
            agent_session_id: "session-1".into(),
            agent_session_name: String::new(),
            workspace_name: "demo".into(),
            workspace_path: "C:\\work\\demo".into(),
            resume_command_template: String::new(),
            start_command_template: String::new(),
            agent: String::new(),
            agency: false,
            yolo: false,
        };
        assert_eq!(
            compute_effective_launch_command(&request).unwrap(),
            "agency copilot --yolo --session-id session-1"
        );
    }

    #[test]
    fn agency_prefixes_an_explicit_copilot_launch_command() {
        let request = EffectiveLaunchCommandRequest {
            launch_command: "copilot --model fast".into(),
            model: None,
            persist_agent_session: false,
            agent_session_id: String::new(),
            agent_session_name: String::new(),
            workspace_name: "demo".into(),
            workspace_path: "C:\\work\\demo".into(),
            resume_command_template: String::new(),
            start_command_template: String::new(),
            agent: String::new(),
            agency: true,
            yolo: false,
        };
        assert_eq!(
            compute_effective_launch_command(&request).unwrap(),
            "agency copilot --model fast"
        );
    }

    #[test]
    fn model_is_added_to_generated_copilot_launches() {
        let request = EffectiveLaunchCommandRequest {
            launch_command: "copilot".into(),
            model: Some("gpt-5.3-codex".into()),
            persist_agent_session: false,
            ..Default::default()
        };
        assert_eq!(
            compute_effective_launch_command(&request).unwrap(),
            "copilot --model gpt-5.3-codex"
        );
    }

    #[test]
    fn generated_session_ids_are_guid_shaped() {
        assert!(is_guid(&new_session_id()));
    }

    #[test]
    fn session_ids_only_require_the_contract_guid_shape() {
        assert!(is_valid_session_id("01234567-89ab-cdef-0123-456789abcdef"));
        assert!(is_valid_session_id("01234567-89ab-6123-7123-456789abcdef"));
        assert!(!is_valid_session_id("01234567-89ab-cdef-0123-456789abcde"));
    }
}
