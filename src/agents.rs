//! Shared agent registry semantics from contracts/agents.json.

use serde::Deserialize;
use thiserror::Error;

const CONTRACT: &str = include_str!("../contracts/agents.json");

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct AgentDefinition {
    pub base_command: String,
    pub composer: String,
    pub start_template: Option<String>,
    pub resume_template: Option<String>,
    pub yolo_flag: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
struct Contract {
    schema_version: u32,
    agents: std::collections::BTreeMap<String, AgentDefinition>,
}

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("unable to load agent registry: {0}")]
    Invalid(String),
    #[error("unknown agent '{0}'")]
    Unknown(String),
    #[error("--agency requires --agent copilot")]
    AgencyRequiresCopilot,
    #[error("--yolo requires a known --agent")]
    YoloRequiresAgent,
    #[error("--yolo is not supported by agent '{0}'")]
    YoloUnsupported(String),
    #[error("--agent cannot be combined with command templates")]
    AgentTemplateConflict,
}

#[derive(Debug, Clone)]
pub struct AgentRegistry {
    contract: Contract,
}

impl AgentRegistry {
    pub fn load() -> Result<Self, AgentError> {
        let contract: Contract =
            serde_json::from_str(CONTRACT).map_err(|e| AgentError::Invalid(e.to_string()))?;
        if contract.schema_version != 2 || contract.agents.is_empty() {
            return Err(AgentError::Invalid(
                "unsupported or empty agent registry".into(),
            ));
        }
        if contract.agents.iter().any(|(name, agent)| {
            name.is_empty()
                || agent.base_command.trim().is_empty()
                || !matches!(agent.composer.as_str(), "copilot" | "template")
                || agent
                    .yolo_flag
                    .as_deref()
                    .is_some_and(|flag| flag.trim().is_empty())
        }) {
            return Err(AgentError::Invalid("invalid agent definition".into()));
        }
        Ok(Self { contract })
    }

    pub fn get(&self, name: &str) -> Option<&AgentDefinition> {
        self.contract.agents.get(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.contract.agents.keys().map(String::as_str)
    }

    pub fn yolo_capable_names(&self) -> impl Iterator<Item = &str> {
        self.contract
            .agents
            .iter()
            .filter_map(|(name, agent)| agent.yolo_flag.as_ref().map(|_| name.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_registry_uses_v2_snake_case_fields() {
        let registry = AgentRegistry::load().unwrap();
        let claude = registry.get("claude").unwrap();
        assert_eq!(claude.base_command, "claude");
        assert_eq!(
            claude.start_template.as_deref(),
            Some("claude --session-id {SessionId}")
        );
        assert_eq!(
            claude.resume_template.as_deref(),
            Some("claude --resume {SessionId}")
        );
        assert_eq!(
            registry.get("codex").unwrap().resume_template.as_deref(),
            Some("codex resume")
        );
    }

    #[test]
    fn registry_rejects_legacy_and_future_schema_versions() {
        for version in [1, 3] {
            let contract = serde_json::from_str::<Contract>(&format!(
                r#"{{"schema_version":{version},"agents":{{}}}}"#
            ))
            .unwrap();
            assert_ne!(contract.schema_version, 2);
        }

        assert!(serde_json::from_str::<Contract>(r#"{"schemaVersion":2,"agents":{}}"#).is_err());
    }
}
