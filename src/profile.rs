//! Creation-profile discovery, strict validation, selection, and persistence.

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};
use thiserror::Error;

pub const SCHEMA_VERSION: u32 = 2;
pub const CONFIG_ENV: &str = "LOCI_CONFIG";

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("{0}")]
    Invalid(String),
    #[error("cannot read profile configuration {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot write profile configuration {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot parse profile configuration {path}: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Profile {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_repos: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub helper_repos: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub helper_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prune_helpers: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agency: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yolo: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persist_agent_session: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_session_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_command_template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_command_template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub neovim: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub neovim_layout_script: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_app_title: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_item: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_profile: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents_file: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_workspace: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct ProfileDocument {
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_profile: Option<String>,
    pub profiles: BTreeMap<String, Profile>,
}

#[derive(Debug, Clone)]
pub struct ProfileSelection {
    pub path: PathBuf,
    pub name: Option<String>,
    pub profile: Option<Profile>,
}

#[derive(Debug, Clone, Default)]
pub struct ResolveOptions {
    pub config_path: Option<PathBuf>,
    pub profile: Option<String>,
    pub no_profile: bool,
}

fn reject_nulls(value: &serde_json::Value, location: &str) -> Result<(), ProfileError> {
    if value.is_null() {
        return Err(ProfileError::Invalid(format!(
            "{location} must not be null"
        )));
    }
    match value {
        serde_json::Value::Object(values) => values
            .iter()
            .try_for_each(|(key, value)| reject_nulls(value, &format!("{location}.{key}"))),
        serde_json::Value::Array(values) => values
            .iter()
            .enumerate()
            .try_for_each(|(i, value)| reject_nulls(value, &format!("{location}[{i}]"))),
        _ => Ok(()),
    }
}
pub fn validate(document: &ProfileDocument) -> Result<(), ProfileError> {
    if document.schema_version != SCHEMA_VERSION {
        return Err(ProfileError::Invalid(format!(
            "unsupported profile schema version {}",
            document.schema_version
        )));
    }
    if let Some(default) = &document.default_profile {
        if default.is_empty() {
            return Err(ProfileError::Invalid(
                "default_profile must be non-empty".into(),
            ));
        }
        if !document.profiles.contains_key(default) {
            return Err(ProfileError::Invalid(format!(
                "default_profile {default:?} is not present in profiles"
            )));
        }
    }
    for (name, profile) in &document.profiles {
        if name.is_empty() {
            return Err(ProfileError::Invalid(
                "profile names must be non-empty".into(),
            ));
        }
        for (field, values) in [
            ("active_repos", profile.active_repos.as_ref()),
            ("helper_repos", profile.helper_repos.as_ref()),
        ] {
            if let Some(values) = values {
                if values.iter().any(String::is_empty) {
                    return Err(ProfileError::Invalid(format!(
                        "profile {name:?} field {field} must contain only non-empty strings"
                    )));
                }
            }
        }
        let strings = [
            ("branch", profile.branch.as_ref()),
            ("base_ref", profile.base_ref.as_ref()),
            ("helper_mode", profile.helper_mode.as_ref()),
            ("shell", profile.shell.as_ref()),
            ("launch_command", profile.launch_command.as_ref()),
            ("model", profile.model.as_ref()),
            ("agent", profile.agent.as_ref()),
            ("agent_session_id", profile.agent_session_id.as_ref()),
            ("agent_session_name", profile.agent_session_name.as_ref()),
            (
                "resume_command_template",
                profile.resume_command_template.as_ref(),
            ),
            (
                "start_command_template",
                profile.start_command_template.as_ref(),
            ),
            (
                "neovim_layout_script",
                profile.neovim_layout_script.as_ref(),
            ),
        ];
        if strings
            .iter()
            .any(|(_, value)| value.is_some_and(|v| v.is_empty()))
        {
            let (field, _) = strings
                .iter()
                .find(|(_, value)| value.is_some_and(|v| v.is_empty()))
                .unwrap();
            return Err(ProfileError::Invalid(format!(
                "profile {name:?} field {field} must be non-empty"
            )));
        }
        if profile
            .helper_mode
            .as_deref()
            .is_some_and(|v| !matches!(v, "junction" | "copy"))
        {
            return Err(ProfileError::Invalid(format!(
                "profile {name:?} field helper_mode must be junction or copy"
            )));
        }
        if profile
            .agent
            .as_deref()
            .is_some_and(|v| !matches!(v, "copilot" | "claude" | "codex"))
        {
            return Err(ProfileError::Invalid(format!(
                "profile {name:?} field agent must be copilot, claude, or codex"
            )));
        }
    }
    Ok(())
}

pub fn decode(data: &[u8], path: &Path) -> Result<ProfileDocument, ProfileError> {
    let value: serde_json::Value =
        serde_json::from_slice(data).map_err(|source| ProfileError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    reject_nulls(&value, "configuration")?;
    let document: ProfileDocument =
        serde_json::from_value(value).map_err(|source| ProfileError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    validate(&document)?;
    Ok(document)
}

pub fn load(path: &Path) -> Result<ProfileDocument, ProfileError> {
    let data = fs::read(path).map_err(|source| ProfileError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    decode(&data, path)
}

pub fn default_config_path() -> Result<PathBuf, ProfileError> {
    crate::paths::config_directory()
        .map(|dir| dir.join("profiles.json"))
        .ok_or_else(|| {
            ProfileError::Invalid("cannot determine user configuration directory".into())
        })
}

pub fn config_path(options: &ResolveOptions) -> Result<Option<PathBuf>, ProfileError> {
    if options.no_profile {
        if options.config_path.is_some() || options.profile.is_some() {
            return Err(ProfileError::Invalid(
                "--no-profile cannot be combined with --config or --profile".into(),
            ));
        }
        return Ok(None);
    }
    if let Some(path) = &options.config_path {
        if path.as_os_str().is_empty() {
            return Err(ProfileError::Invalid(
                "--config requires a non-empty path".into(),
            ));
        }
        return Ok(Some(path.clone()));
    }
    if let Ok(value) = env::var(CONFIG_ENV) {
        if !value.is_empty() {
            return Ok(Some(PathBuf::from(value)));
        }
    }
    Ok(Some(default_config_path()?))
}

pub fn resolve(options: &ResolveOptions) -> Result<Option<ProfileSelection>, ProfileError> {
    let Some(path) = config_path(options)? else {
        return Ok(None);
    };
    let required = options.config_path.is_some()
        || options.profile.is_some()
        || env::var(CONFIG_ENV).is_ok_and(|v| !v.is_empty());
    let Some(document) = load_optional(&path, required)? else {
        return Ok(None);
    };
    let name = options.profile.clone().or(document.default_profile.clone());
    let Some(name) = name else {
        return Ok(Some(ProfileSelection {
            path,
            name: None,
            profile: None,
        }));
    };
    let profile = document
        .profiles
        .get(&name)
        .cloned()
        .ok_or_else(|| ProfileError::Invalid(format!("profile {name:?} was not found")))?;
    Ok(Some(ProfileSelection {
        path,
        name: Some(name),
        profile: Some(profile),
    }))
}

fn load_optional(path: &Path, required: bool) -> Result<Option<ProfileDocument>, ProfileError> {
    match load(path) {
        Ok(document) => Ok(Some(document)),
        Err(ProfileError::Read { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound && !required =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

pub fn stable_merge_repositories(profile: Option<&[String]>, command: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for value in profile.into_iter().flatten().chain(command) {
        if seen.insert(value.to_lowercase()) {
            result.push(value.clone());
        }
    }
    result
}

/// Merge command-supplied values over a selected profile. Repository lists are
/// additive; every other field uses the command value when it is present.
pub fn merge(profile: Option<&Profile>, command: &Profile) -> Profile {
    let mut merged = profile.cloned().unwrap_or_default();
    merged.active_repos = Some(stable_merge_repositories(
        profile.and_then(|p| p.active_repos.as_deref()),
        command.active_repos.as_deref().unwrap_or_default(),
    ));
    merged.helper_repos = Some(stable_merge_repositories(
        profile.and_then(|p| p.helper_repos.as_deref()),
        command.helper_repos.as_deref().unwrap_or_default(),
    ));
    macro_rules! override_field {
        ($($field:ident),+ $(,)?) => { $(if command.$field.is_some() { merged.$field = command.$field.clone(); })+ };
    }
    override_field!(
        branch,
        base_ref,
        helper_mode,
        prune_helpers,
        shell,
        launch_command,
        model,
        agent,
        agency,
        yolo,
        persist_agent_session,
        agent_session_id,
        agent_session_name,
        resume_command_template,
        start_command_template,
        neovim,
        neovim_layout_script,
        allow_app_title,
        description,
        work_item,
        terminal_profile,
        agents_file,
        fetch,
        open_workspace,
        icon,
        tab_color
    );
    merged
}

/// Persist a validated document using atomic replacement.
pub fn write_atomic(path: &Path, document: &ProfileDocument) -> Result<(), ProfileError> {
    validate(document)?;
    let mut data =
        serde_json::to_vec_pretty(document).map_err(|e| ProfileError::Invalid(e.to_string()))?;
    data.push(b'\n');
    crate::persistence::atomic_write(path, &data).map_err(|source| ProfileError::Write {
        path: path.to_path_buf(),
        source,
    })
}

pub fn empty_document() -> ProfileDocument {
    ProfileDocument {
        schema_version: SCHEMA_VERSION,
        default_profile: Some("default".into()),
        profiles: BTreeMap::from([("default".into(), Profile::default())]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        PathBuf::from("target").join(format!("loci-{name}-{}", std::process::id()))
    }

    #[test]
    fn rejects_unknown_and_malformed_documents() {
        let path = temp_path("invalid.json");
        assert!(decode(br#"{"schema_version":2,"profiles":{},"extra":true}"#, &path).is_err());
        assert!(decode(br#"{"schema_version":1,"profiles":{}}"#, &path).is_err());
        assert!(decode(br#"{"schema_version":3,"profiles":{}}"#, &path).is_err());
        assert!(decode(br#"{"schemaVersion":1,"profiles":{}}"#, &path).is_err());
        assert!(decode(
            br#"{"schema_version":2,"profiles":{"x":{"agent":"unknown"}}}"#,
            &path
        )
        .is_err());
        assert!(decode(b"{", &path).is_err());
    }

    #[test]
    fn selection_and_merge_are_case_sensitive_and_stable() {
        let path = temp_path("selection.json");
        let document = br#"{"schema_version":2,"default_profile":"Linux","profiles":{"Linux":{"active_repos":["API","api"],"helper_repos":["docs"]}}}"#;
        let parsed = decode(document, &path).unwrap();
        assert_eq!(parsed.default_profile.as_deref(), Some("Linux"));
        assert_eq!(
            stable_merge_repositories(
                parsed.profiles["Linux"].active_repos.as_deref(),
                &["Api".into(), "web".into()]
            ),
            vec!["API", "web"]
        );
        assert!(resolve(&ResolveOptions {
            config_path: Some(path),
            ..Default::default()
        })
        .is_err());
    }

    #[test]
    fn scalar_command_values_override_profile_values() {
        let profile = Profile {
            branch: Some("profile".into()),
            active_repos: Some(vec!["api".into()]),
            ..Default::default()
        };
        let command = Profile {
            branch: Some("command".into()),
            active_repos: Some(vec!["API".into(), "web".into()]),
            ..Default::default()
        };
        let merged = merge(Some(&profile), &command);
        assert_eq!(merged.branch.as_deref(), Some("command"));
        assert_eq!(
            merged.active_repos.as_deref(),
            Some(&["api".into(), "web".into()][..])
        );
    }

    #[test]
    fn every_scalar_override_and_omission_uses_the_same_precedence() {
        let profile = Profile {
            active_repos: Some(vec!["api".into()]),
            helper_repos: Some(vec!["docs".into()]),
            branch: Some("profile".into()),
            base_ref: Some("main".into()),
            helper_mode: Some("copy".into()),
            prune_helpers: Some(true),
            shell: Some("profile".into()),
            launch_command: Some("profile".into()),
            model: Some("profile".into()),
            agent: Some("copilot".into()),
            agency: Some(true),
            yolo: Some(true),
            persist_agent_session: Some(true),
            agent_session_id: Some("profile".into()),
            agent_session_name: Some("profile".into()),
            resume_command_template: Some("profile".into()),
            start_command_template: Some("profile".into()),
            neovim: Some(true),
            neovim_layout_script: Some("profile".into()),
            allow_app_title: Some(true),
            description: Some("profile".into()),
            work_item: Some("profile".into()),
            terminal_profile: Some(true),
            agents_file: Some(true),
            fetch: Some(true),
            open_workspace: Some(true),
            icon: Some("profile".into()),
            tab_color: Some("profile".into()),
        };
        let baseline = serde_json::to_value(&profile).unwrap();
        assert_eq!(
            serde_json::to_value(merge(Some(&profile), &Profile::default())).unwrap(),
            baseline
        );
        for (field, value) in baseline.as_object().unwrap() {
            if value.is_array() {
                continue;
            }
            let replacement = if value.is_boolean() {
                serde_json::Value::Bool(false)
            } else {
                serde_json::Value::String("command".into())
            };
            let mut overrides = serde_json::Map::new();
            overrides.insert(field.clone(), replacement.clone());
            let command: Profile =
                serde_json::from_value(serde_json::Value::Object(overrides)).unwrap();
            let mut expected = baseline.clone();
            expected[field] = replacement;
            assert_eq!(
                serde_json::to_value(merge(Some(&profile), &command)).unwrap(),
                expected,
                "{field}"
            );
        }
    }

    #[test]
    fn repository_lists_are_additive_and_explicit_empty_is_not_a_reset() {
        let profile = Profile {
            active_repos: Some(vec!["API".into()]),
            helper_repos: Some(vec!["Docs".into()]),
            ..Default::default()
        };
        let command = Profile {
            active_repos: Some(Vec::new()),
            helper_repos: Some(vec!["docs".into(), "tools".into()]),
            ..Default::default()
        };
        let merged = merge(Some(&profile), &command);
        assert_eq!(merged.active_repos.unwrap(), vec!["API"]);
        assert_eq!(merged.helper_repos.unwrap(), vec!["Docs", "tools"]);
        let merged = merge(None, &command);
        assert!(merged.active_repos.unwrap().is_empty());
        assert_eq!(merged.helper_repos.unwrap(), vec!["docs", "tools"]);
    }

    #[test]
    fn optional_discovery_ignores_only_missing_files() {
        fs::create_dir_all("target").unwrap();
        let directory = tempfile::Builder::new()
            .prefix("profile-discovery-")
            .tempdir_in("target")
            .unwrap();
        let path = directory.path().join("profiles.json");
        assert!(load_optional(&path, false).unwrap().is_none());
        assert!(load_optional(&path, true).is_err());
        fs::create_dir(&path).unwrap();
        assert!(matches!(
            load_optional(&path, false),
            Err(ProfileError::Read { .. })
        ));
        fs::remove_dir(&path).unwrap();
        fs::write(&path, b"{").unwrap();
        assert!(matches!(
            load_optional(&path, false),
            Err(ProfileError::Parse { .. })
        ));
    }

    #[test]
    fn atomic_write_round_trips_configuration() {
        let path = temp_path("roundtrip").join("nested/profiles.json");
        let document = empty_document();
        write_atomic(&path, &document).unwrap();
        assert_eq!(
            load(&path).unwrap().default_profile.as_deref(),
            Some("default")
        );
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }
}
