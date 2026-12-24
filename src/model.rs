//! Shared serialized domain models.

use serde::{Deserialize, Serialize};

pub const METADATA_DIRECTORY: &str = ".loci";
pub const METADATA_FILE: &str = "workspace.json";

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct WorkspaceMetadata {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_reader_version: Option<u32>,
    pub name: String,
    pub path: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<WorkspacePurpose>,
    pub active_repos: Vec<String>,
    pub helper_repos: Vec<String>,
    #[serde(default)]
    pub helper_mode: HelperMode,
    #[serde(default)]
    pub repositories: Vec<RepositoryIdentity>,
    #[serde(default)]
    pub generated_files: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_launch_command: Option<String>,
    #[serde(default)]
    pub persist_agent_session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default)]
    pub agency: bool,
    #[serde(default)]
    pub yolo: bool,
    #[serde(default)]
    pub neovim: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neovim_layout_script: Option<String>,
    #[serde(default = "default_vscode_profile")]
    pub vscode_profile: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_app_title: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_command_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_command_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(flatten)]
    pub unknown_fields: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePurpose {
    Orchestrator,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HelperMode {
    #[default]
    Junction,
    Copy,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryRole {
    Active,
    Helper,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct RepositoryIdentity {
    pub name: String,
    pub source: String,
    pub destination: String,
    pub role: RepositoryRole,
    pub helper_mode: Option<HelperMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default, flatten)]
    pub unknown_fields: serde_json::Map<String, serde_json::Value>,
}

pub const CURRENT_SCHEMA_VERSION: u32 = 9;

fn default_vscode_profile() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_uses_snake_case_contract_names_and_preserves_unknown_properties() {
        let metadata: WorkspaceMetadata = serde_json::from_value(serde_json::json!({
            "schema_version": 9,
            "name": "demo",
            "path": "C:/work/demo",
            "branch": "demo",
            "active_repos": ["api"],
            "helper_repos": [],
            "helper_mode": "copy",
            "FutureSetting": {"enabled": true}
        }))
        .unwrap();

        assert_eq!(metadata.schema_version, 9);
        assert_eq!(metadata.helper_mode, HelperMode::Copy);
        assert!(metadata.vscode_profile);
        let encoded = serde_json::to_value(metadata).unwrap();
        assert_eq!(encoded["FutureSetting"]["enabled"], true);
        assert_eq!(encoded["name"], "demo");
        assert!(encoded.get("Name").is_none());
    }

    #[test]
    fn metadata_defaults_optional_fields() {
        let metadata: WorkspaceMetadata = serde_json::from_str(
            r#"{"schema_version":9,"name":"demo","path":"C:/work/demo","branch":"demo","active_repos":[],"helper_repos":[]}"#,
        )
        .unwrap();
        assert_eq!(metadata.schema_version, 9);
        assert_eq!(metadata.helper_mode, HelperMode::Junction);
        assert!(metadata.vscode_profile);
    }

    #[test]
    fn metadata_rejects_old_property_casing() {
        assert!(serde_json::from_str::<WorkspaceMetadata>(
            r#"{"SchemaVersion":8,"Name":"demo","Path":"C:/work/demo","Branch":"demo","ActiveRepos":[],"HelperRepos":[]}"#,
        )
        .is_err());
    }

    #[test]
    fn workspace_purpose_is_optional_typed_and_matches_schema() {
        let mut metadata = WorkspaceMetadata::default();
        assert!(serde_json::to_value(&metadata)
            .unwrap()
            .get("purpose")
            .is_none());
        metadata.purpose = Some(WorkspacePurpose::Orchestrator);
        let encoded = serde_json::to_value(&metadata).unwrap();
        assert_eq!(encoded["purpose"], "orchestrator");
        assert_eq!(
            serde_json::from_value::<WorkspaceMetadata>(encoded)
                .unwrap()
                .purpose,
            Some(WorkspacePurpose::Orchestrator)
        );
        assert!(serde_json::from_str::<WorkspacePurpose>("\"unknown\"").is_err());
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../contracts/workspace.schema.json")).unwrap();
        assert_eq!(schema["properties"]["purpose"]["enum"][0], "orchestrator");
    }
}
