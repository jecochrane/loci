//! Built-in creation defaults that never read personal profile configuration.

use crate::{model::WorkspacePurpose, profile::Profile};
use clap::ValueEnum;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Preset {
    Orchestrator,
}

impl Preset {
    pub fn profile(self) -> Profile {
        match self {
            Self::Orchestrator => Profile {
                agent: Some("copilot".into()),
                icon: Some("🤖".into()),
                persist_agent_session: Some(true),
                agents_file: Some(true),
                open_workspace: Some(false),
                neovim: Some(false),
                agency: Some(false),
                yolo: Some(false),
                ..Default::default()
            },
        }
    }

    pub fn purpose(self) -> WorkspacePurpose {
        match self {
            Self::Orchestrator => WorkspacePurpose::Orchestrator,
        }
    }
}
