use anyhow::{bail, Error, Result};
use base64::Engine;
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{generate, Shell};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
};

#[derive(Debug, Parser)]
#[command(
    name = "loci",
    version = env!("LOCI_VERSION"),
    about = "LOCI: Lifecycle Operations for Context Isolation",
    next_display_order = None,
    visible_alias = "lc"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a workspace.
    New(NewArgs),
    /// Update a workspace.
    Update(UpdateArgs),
    /// Open an existing workspace without updating it.
    Open(OpenArgs),
    /// Inspect a workspace.
    Get(GetArgs),
    /// Remove a workspace.
    Remove(RemoveArgs),
    /// Manage profile configuration.
    Config(ConfigArgs),
    /// Install bundled agent skills.
    Skills(SkillsArgs),
    /// Generate shell completion scripts.
    Completions { shell: Shell },
    /// Select and run a persistent agent session.
    #[command(hide = true)]
    SessionLaunch(SessionLaunchArgs),
}

#[derive(Debug, Args)]
#[command(
    next_display_order = None,
    after_help = "Use --help to show all options, including advanced settings.",
    after_long_help = ""
)]
pub struct NewArgs {
    pub name: String,
    /// Parent directory for workspaces (default: ~/work).
    #[arg(long, help_heading = "Workspace")]
    pub work_root: Option<String>,
    /// Root for resolving relative repository paths (default: ~/code).
    #[arg(long, help_heading = "Workspace")]
    pub code_root: Option<String>,
    /// Add an active repository; repeat for multiple repositories.
    #[arg(long, value_name = "REPO", help_heading = "Repositories")]
    pub active_repo: Vec<String>,
    /// Create without active repositories, ignoring profile active repositories.
    #[arg(long, conflicts_with = "active_repo", help_heading = "Repositories")]
    pub no_active_repos: bool,
    /// Add a reference-only helper repository; repeat for multiple helpers.
    #[arg(long, value_name = "REPO", help_heading = "Repositories")]
    pub helper_repo: Vec<String>,
    /// Remove managed helpers not in the requested set.
    #[arg(long, help_heading = "Repositories")]
    pub prune_helpers: bool,
    /// Keep managed helpers not in the requested set.
    #[arg(long, help_heading = "Repositories")]
    pub no_prune_helpers: bool,
    /// Read creation profiles from this configuration file.
    #[arg(long, value_name = "PATH", help_heading = "Profiles")]
    pub config: Option<String>,
    /// Select a named creation profile.
    #[arg(long, value_name = "NAME", help_heading = "Profiles")]
    pub profile: Option<String>,
    /// Ignore creation profile defaults.
    #[arg(long, help_heading = "Profiles")]
    pub no_profile: bool,
    /// Use built-in defaults without reading personal profile configuration.
    #[arg(long, value_enum, conflicts_with_all = ["profile", "config"], help_heading = "Profiles")]
    pub preset: Option<crate::presets::Preset>,
    #[command(flatten)]
    pub options: WorkspaceOptions,
    /// Enable terminal and editor profile integration.
    #[arg(long, help_heading = "Integrations")]
    pub terminal_profile: bool,
    /// Disable terminal and editor profile integration.
    #[arg(long, help_heading = "Integrations")]
    pub no_terminal_profile: bool,
    /// Open the workspace after creation.
    #[arg(long, help_heading = "Integrations")]
    pub open: bool,
    /// Do not open the workspace after creation.
    #[arg(long, help_heading = "Integrations")]
    pub no_open: bool,
    /// Suppress progress output, but retain warnings, errors, and results.
    #[arg(long, help_heading = "Output")]
    pub quiet: bool,
}

#[derive(Debug, Args)]
#[command(
    next_display_order = None,
    after_help = "Use --help to show all options, including advanced settings.",
    after_long_help = ""
)]
pub struct UpdateArgs {
    pub name: String,
    #[arg(long, help_heading = "Workspace")]
    pub work_root: Option<String>,
    #[arg(long, help_heading = "Workspace")]
    pub code_root: Option<String>,
    #[arg(long, value_name = "REPO", help_heading = "Repositories")]
    pub add_active_repo: Vec<String>,
    #[arg(long, value_name = "REPO", help_heading = "Repositories")]
    pub remove_active_repo: Vec<String>,
    #[arg(long, value_name = "REPO", help_heading = "Repositories")]
    pub add_helper_repo: Vec<String>,
    #[arg(long, value_name = "REPO", help_heading = "Repositories")]
    pub remove_helper_repo: Vec<String>,
    #[arg(long, help_heading = "Workspace")]
    pub force: bool,
    /// Preview planned changes without modifying the workspace or repositories.
    #[arg(long, help_heading = "Workspace")]
    pub dry_run: bool,
    #[arg(long, help_heading = "Git")]
    pub delete_branch: bool,
    #[command(flatten)]
    pub options: WorkspaceOptions,
    /// Suppress progress output, but retain warnings, errors, and results.
    #[arg(long, help_heading = "Output")]
    pub quiet: bool,
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct OpenArgs {
    pub name: String,
    #[arg(long, help_heading = "Workspace")]
    pub work_root: Option<String>,
    #[arg(long, help_heading = "Workspace")]
    pub code_root: Option<String>,
    /// Bypass the recorded Neovim wrapper for this invocation only.
    #[arg(long, help_heading = "Integrations")]
    pub no_neovim: bool,
    /// Open in a new terminal window instead of the current terminal.
    #[arg(long, help_heading = "Integrations")]
    pub new_window: bool,
    /// Select a terminal backend and open a new window.
    #[arg(long, value_enum, help_heading = "Integrations")]
    pub terminal: Option<TerminalSelection>,
    #[arg(long, help_heading = "Output")]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum TerminalSelection {
    #[default]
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

impl From<TerminalSelection> for crate::integrations::TerminalBackend {
    fn from(value: TerminalSelection) -> Self {
        use crate::integrations::TerminalBackend;
        match value {
            TerminalSelection::Auto => TerminalBackend::Auto,
            TerminalSelection::WindowsTerminal => TerminalBackend::WindowsTerminal,
            TerminalSelection::TerminalApp => TerminalBackend::TerminalApp,
            TerminalSelection::XdgTerminalExec => TerminalBackend::XdgTerminalExec,
            TerminalSelection::XTerminalEmulator => TerminalBackend::XTerminalEmulator,
            TerminalSelection::GnomeTerminal => TerminalBackend::GnomeTerminal,
            TerminalSelection::Konsole => TerminalBackend::Konsole,
            TerminalSelection::Xfce4Terminal => TerminalBackend::Xfce4Terminal,
            TerminalSelection::Xterm => TerminalBackend::Xterm,
        }
    }
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct GetArgs {
    pub name: Option<String>,
    #[arg(long, help_heading = "Workspace")]
    pub work_root: Option<String>,
    #[arg(long, help_heading = "Workspace")]
    pub code_root: Option<String>,
    #[arg(long, help_heading = "Output")]
    pub detailed: bool,
    #[arg(long, help_heading = "Workspace")]
    pub orphaned: bool,
    #[arg(long, help_heading = "Output")]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct RemoveArgs {
    pub name: String,
    #[arg(long, help_heading = "Workspace")]
    pub work_root: Option<String>,
    #[arg(long, help_heading = "Workspace")]
    pub code_root: Option<String>,
    #[arg(long, value_name = "PATH", help_heading = "Git")]
    pub prune_worktrees_in: Option<String>,
    #[arg(long, help_heading = "Git")]
    pub delete_branch: bool,
    #[arg(long, help_heading = "Git")]
    pub no_delete_branch: bool,
    /// Preview removal without changing files, settings, Git, or remotes.
    #[arg(long, help_heading = "Workspace")]
    pub dry_run: bool,
    /// Delete a tracked remote workspace branch only when safely merged.
    #[arg(long, help_heading = "Git")]
    pub delete_remote_branch: bool,
    /// Discard uncommitted changes and user or unverified workspace content without prompting.
    #[arg(long, help_heading = "Workspace")]
    pub force: bool,
    #[arg(long, help_heading = "Output")]
    pub json: bool,
    /// Suppress progress output, but retain warnings, errors, and results.
    #[arg(long, help_heading = "Output")]
    pub quiet: bool,
}

#[derive(Debug, thiserror::Error)]
enum RemovalConfirmationError {
    #[error(
        "{0}\nRun interactively to confirm removal, or pass --force to discard these changes."
    )]
    Required(String),
    #[error("{0}\nRun interactively to confirm removal, or pass --force to discard this content.")]
    UserContent(String),
    #[error("workspace removal cancelled; no files or settings were changed")]
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
#[error("could not remove workspace {workspace}")]
struct RemovalFailure {
    workspace: PathBuf,
    #[source]
    source: crate::workspace::WorkspaceError,
}

#[derive(Debug, thiserror::Error)]
#[error("{message}\nOpen the workspace manually with: {manual}")]
struct OpenLaunchError {
    message: String,
    manual: String,
    unavailable: bool,
}

#[derive(Debug, serde::Serialize)]
struct OpenResult {
    name: String,
    path: String,
    terminal: String,
    neovim: bool,
    effective_command: Option<String>,
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct SessionLaunchArgs {
    #[arg(long)]
    pub marker_b64: String,
    #[arg(long)]
    pub identity: String,
    #[arg(long)]
    pub start_b64: String,
    #[arg(long)]
    pub resume_b64: String,
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct SkillsArgs {
    #[command(subcommand)]
    pub command: SkillsCommand,
}

#[derive(Debug, Subcommand)]
pub enum SkillsCommand {
    /// Install the bundled LOCI skill without downloading anything.
    Install(SkillInstallArgs),
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct SkillInstallArgs {
    #[arg(long, value_parser = ["copilot", "claude", "codex"], required_unless_present = "all", conflicts_with = "all", help_heading = "Agent")]
    pub agent: Option<String>,
    /// Install for Copilot, Claude Code, and Codex.
    #[arg(long, help_heading = "Agent")]
    pub all: bool,
    /// Replace an existing SKILL.md even if its content differs.
    #[arg(long, help_heading = "Configuration")]
    pub force: bool,
    #[arg(long, help_heading = "Output")]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    Init(ConfigFileOptions),
    Add(ConfigAddArgs),
    Show(ConfigFileOptions),
    List(ConfigFileOptions),
    Path(ConfigFileOptions),
    Validate(ConfigFileOptions),
    Set(ConfigSetArgs),
    Reset(ConfigFileOptions),
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct ConfigFileOptions {
    #[arg(long, value_name = "PATH", help_heading = "Configuration")]
    pub config: Option<String>,
    #[arg(long, help_heading = "Configuration")]
    pub force: bool,
    #[arg(long, help_heading = "Output")]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct ConfigSetArgs {
    pub key: String,
    pub value: String,
    #[command(flatten)]
    pub options: ConfigFileOptions,
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct ConfigAddArgs {
    /// Name of the new profile; prompted interactively when omitted.
    pub name: Option<String>,
    /// Make the new profile the document's default profile.
    #[arg(long, help_heading = "Configuration")]
    pub set_default: bool,
    #[command(flatten)]
    pub options: ConfigFileOptions,
}

#[derive(Debug, Args)]
#[command(next_display_order = None)]
pub struct WorkspaceOptions {
    /// Use links (junction) or copies for helper repositories.
    #[arg(long, value_parser = ["junction", "copy"], help_heading = "Repositories")]
    pub helper_mode: Option<String>,
    /// Set the workspace branch name.
    #[arg(long, help_heading = "Git")]
    pub branch: Option<String>,
    /// Select the Git base for new worktrees.
    #[arg(long, help_heading = "Git")]
    pub base_ref: Option<String>,
    /// Set the command used to launch the workspace agent.
    #[arg(long, help_heading = "Agent")]
    pub launch_command: Option<String>,
    /// Set the model for a supported agent.
    #[arg(long, help_heading = "Agent")]
    pub model: Option<String>,
    /// Select an agent for the workspace.
    #[arg(long, help_heading = "Agent")]
    pub agent: Option<String>,
    /// Enable agency mode for the agent.
    #[arg(long, help_heading = "Agent")]
    pub agency: bool,
    /// Disable agency mode for the agent.
    #[arg(long, help_heading = "Agent")]
    pub no_agency: bool,
    /// Enable the agent's permission-bypass mode.
    #[arg(long, help_heading = "Agent")]
    pub yolo: bool,
    /// Disable the agent's permission-bypass mode.
    #[arg(long, help_heading = "Agent")]
    pub no_yolo: bool,
    /// Set the shell used to launch the agent.
    #[arg(long, help_heading = "Agent")]
    pub shell: Option<String>,
    /// Enable persistent agent sessions.
    #[arg(long, help_heading = "Agent")]
    pub persist_agent_session: bool,
    /// Disable persistent agent sessions.
    #[arg(long, help_heading = "Agent")]
    pub no_persist_agent_session: bool,
    #[arg(long, help_heading = "Agent", hide_short_help = true)]
    pub agent_session_id: Option<String>,
    #[arg(long, help_heading = "Agent", hide_short_help = true)]
    pub agent_session_name: Option<String>,
    #[arg(long, help_heading = "Agent", hide_short_help = true)]
    pub resume_command_template: Option<String>,
    #[arg(long, help_heading = "Agent", hide_short_help = true)]
    pub start_command_template: Option<String>,
    /// Enable the Neovim workspace integration.
    #[arg(long, help_heading = "Integrations")]
    pub neovim: bool,
    /// Disable the Neovim workspace integration.
    #[arg(long, help_heading = "Integrations")]
    pub no_neovim: bool,
    #[arg(long, help_heading = "Integrations", hide_short_help = true)]
    pub neovim_layout_script: Option<String>,
    #[arg(long, help_heading = "Integrations", hide_short_help = true)]
    pub allow_app_title: bool,
    #[arg(long, help_heading = "Integrations", hide_short_help = true)]
    pub no_allow_app_title: bool,
    /// Set a workspace description.
    #[arg(long, help_heading = "Workspace")]
    pub description: Option<String>,
    /// Associate a work item with the workspace.
    #[arg(long, help_heading = "Workspace")]
    pub work_item: Option<String>,
    /// Generate workspace agent guidance.
    #[arg(long, help_heading = "Integrations")]
    pub agents_file: bool,
    /// Disable generated workspace agent guidance.
    #[arg(long, help_heading = "Integrations")]
    pub no_agents_file: bool,
    /// Fetch repository updates before creating worktrees.
    #[arg(long, help_heading = "Git")]
    pub fetch: bool,
    /// Skip fetching repository updates.
    #[arg(long, help_heading = "Git")]
    pub no_fetch: bool,
    #[arg(long, help_heading = "Integrations", hide_short_help = true)]
    pub icon: Option<String>,
    #[arg(long, help_heading = "Integrations", hide_short_help = true)]
    pub tab_color: Option<String>,
    /// Emit machine-readable JSON.
    #[arg(long, help_heading = "Output")]
    pub json: bool,
}

pub fn generate_completion(shell: Shell) -> String {
    let definition = Cli::command();
    let mut command = clap::Command::new("loci")
        .about("LOCI: Lifecycle Operations for Context Isolation")
        .version(env!("LOCI_VERSION"))
        .visible_alias("lc")
        .subcommands(
            definition
                .get_subcommands()
                .filter(|command| !command.is_hide_set())
                .cloned(),
        );
    let mut output = Vec::new();
    generate(shell, &mut command, "loci", &mut output);
    String::from_utf8(output).expect("completion generators emit UTF-8")
}

pub fn dispatch(cli: &Cli) -> Result<()> {
    match cli.command.as_ref() {
        None => {
            let mut command = Cli::command();
            command.print_help()?;
            println!();
            Ok(())
        }
        Some(Command::Completions { .. }) => {
            if let Some(Command::Completions { shell }) = cli.command.as_ref() {
                print!("{}", generate_completion(*shell));
            }
            Ok(())
        }
        Some(Command::Config(args)) => dispatch_config(args),
        Some(Command::Skills(args)) => match &args.command {
            SkillsCommand::Install(args) => dispatch_skill_install(args),
        },
        Some(Command::New(args)) => {
            let progress = crate::progress::Progress::stderr(!args.options.json && !args.quiet);
            let preflight = progress.phase("Preparing workspace creation");
            if args.no_profile && (args.config.is_some() || args.profile.is_some()) {
                bail!("--no-profile cannot be combined with --config or --profile");
            }

            if args.prune_helpers && args.no_prune_helpers {
                bail!("Pass either --prune-helpers or --no-prune-helpers, not both.");
            }

            if args.terminal_profile && args.no_terminal_profile {
                bail!("Pass either --terminal-profile or --no-terminal-profile, not both.");
            }
            if args.open && args.no_open {
                bail!("Pass either --open or --no-open, not both.");
            }
            let selection = crate::profile::resolve(&crate::profile::ResolveOptions {
                config_path: args.config.as_ref().map(Into::into),
                profile: args.profile.clone(),
                no_profile: args.no_profile || args.preset.is_some(),
            })?;
            validate_boolean_overrides(&args.options)?;
            let preset_profile = args.preset.map(crate::presets::Preset::profile);
            let mut profile = crate::profile::merge(
                preset_profile
                    .as_ref()
                    .or_else(|| selection.as_ref().and_then(|s| s.profile.as_ref())),
                &creation_overrides(args),
            );
            if args.no_active_repos {
                profile.active_repos = Some(Vec::new());
            }
            let active = profile.active_repos.as_deref().unwrap_or_default();
            let helpers = profile.helper_repos.as_deref().unwrap_or_default();
            validate_repository_roles(active, helpers)?;
            let (code_root, work_root) =
                roots(args.work_root.as_deref(), args.code_root.as_deref());
            validate_repository_paths(
                &repositories(active, &code_root),
                &repositories(helpers, &code_root),
            )?;
            let helper_mode = helper_mode(profile.helper_mode.as_deref(), None)?;
            let service =
                crate::workspace::WorkspaceService::new(code_root.clone(), work_root.clone())
                    .with_progress(progress.clone());
            let recovered = recovered_profile_values(&args.name)?;
            drop(preflight);
            let mut metadata = service.create(
                &args.name,
                crate::workspace::CreateOptions {
                    no_active_repos: args.no_active_repos,
                    allow_empty_active_repos: args.preset.is_some(),
                    purpose: args.preset.map(crate::presets::Preset::purpose),
                    active_repos: repositories(active, &code_root),
                    helper_repos: repositories(helpers, &code_root),
                    fetch: profile.fetch.unwrap_or(true),
                    agents_file: profile.agents_file.unwrap_or(true),
                    description: profile.description.clone(),
                    prune_helpers: profile.prune_helpers.unwrap_or(false),
                    branch: profile.branch.clone(),
                    base_ref: profile.base_ref.clone(),
                    helper_mode,
                    work_item: profile.work_item.clone(),
                    shell: profile.shell.clone().or(recovered.0),
                    launch_command: profile.launch_command.clone().or(recovered.1),
                    model: profile.model.clone(),
                    agent: profile.agent.clone(),
                    agency: profile.agency.unwrap_or(false),
                    yolo: profile.yolo.unwrap_or(false),
                    persist_agent_session: profile.persist_agent_session.unwrap_or(false),
                    agent_session_id: profile.agent_session_id.clone(),
                    agent_session_name: profile.agent_session_name.clone(),
                    resume_command_template: profile.resume_command_template.clone(),
                    start_command_template: profile.start_command_template.clone(),
                    neovim: profile.neovim.unwrap_or(false),
                    neovim_layout_script: profile.neovim_layout_script.clone(),
                    vscode_profile: profile.terminal_profile.unwrap_or(true),
                    icon: profile.icon.clone(),
                    tab_color: profile.tab_color.clone(),
                    allow_app_title: profile.allow_app_title,
                },
            )?;
            let warnings = {
                let _phase = progress.phase("Updating terminal and editor integrations");
                apply_profiles(&metadata)
            };
            if profile.open_workspace.unwrap_or(false) {
                let _phase = progress.phase(format!("Opening workspace {}", args.name));
                launch_workspace(
                    &metadata,
                    crate::integrations::TerminalBackend::Auto,
                    false,
                    true,
                )?;
                metadata = workspace_metadata(&args.name, &work_root)?;
            }
            render_lifecycle_with_warnings("new", &metadata, args.options.json, warnings);
            Ok(())
        }
        Some(Command::Open(args)) => {
            let (code_root, work_root) =
                roots(args.work_root.as_deref(), args.code_root.as_deref());
            let service = crate::workspace::WorkspaceService::new(code_root, work_root);
            let metadata = service.inspect_for_open(&args.name)?;
            let windowed = args.new_window || args.terminal.is_some() || args.json;
            let launched = if windowed {
                launch_workspace(
                    &metadata,
                    args.terminal.unwrap_or_default().into(),
                    args.no_neovim,
                    false,
                )?
            } else {
                launch_in_current_terminal(&metadata, args.no_neovim)?
            };
            if args.json {
                config_json("open", serde_json::to_value(&launched)?);
            } else {
                println!("Opened workspace: {}", launched.name);
                println!("  Path: {}", launched.path);
                println!("  Terminal: {}", launched.terminal);
                println!(
                    "  Neovim: {}",
                    if launched.neovim {
                        "enabled"
                    } else {
                        "disabled"
                    }
                );
                println!(
                    "  Launch command: {}",
                    launched
                        .effective_command
                        .as_deref()
                        .unwrap_or("(interactive shell)")
                );
            }
            Ok(())
        }
        Some(Command::Update(args)) => {
            let progress = crate::progress::Progress::stderr(!args.options.json && !args.quiet);
            let preflight = progress.phase("Preparing workspace update");
            validate_boolean_overrides(&args.options)?;
            let (code_root, work_root) =
                roots(args.work_root.as_deref(), args.code_root.as_deref());
            let service =
                crate::workspace::WorkspaceService::new(code_root.clone(), work_root.clone())
                    .with_progress(progress.clone());
            let existing = workspace_metadata(&args.name, &work_root)?;
            let recovered = recovered_profile_values(&args.name)?;
            let appearance = owned_terminal_profile(&args.name)?;
            let active = crate::profile::stable_merge_repositories(
                Some(&existing.active_repos),
                &args.add_active_repo,
            );
            let helpers = crate::profile::stable_merge_repositories(
                Some(&existing.helper_repos),
                &args.add_helper_repo,
            );
            let active = active
                .into_iter()
                .filter(|name| {
                    !args
                        .remove_active_repo
                        .iter()
                        .any(|removed| removed.eq_ignore_ascii_case(name))
                })
                .collect::<Vec<_>>();
            let helpers = helpers
                .into_iter()
                .filter(|name| {
                    !args
                        .remove_helper_repo
                        .iter()
                        .any(|removed| removed.eq_ignore_ascii_case(name))
                })
                .collect::<Vec<_>>();
            validate_repository_roles(&active, &helpers)?;
            validate_repository_paths(
                &repositories(&active, &code_root),
                &repositories(&helpers, &code_root),
            )?;
            let fetch = !args.options.no_fetch;
            let agents_file = !args.options.no_agents_file;
            drop(preflight);
            let metadata = service.update(
                &args.name,
                crate::workspace::UpdateOptions {
                    add_active_repos: repositories(&args.add_active_repo, &code_root),
                    remove_active_repos: args.remove_active_repo.clone(),
                    add_helper_repos: repositories(&args.add_helper_repo, &code_root),
                    remove_helper_repos: args.remove_helper_repo.clone(),
                    fetch,
                    agents_file,
                    branch: args.options.branch.clone(),
                    base_ref: args.options.base_ref.clone(),
                    helper_mode: args
                        .options
                        .helper_mode
                        .as_deref()
                        .map(|value| helper_mode(Some(value), None))
                        .transpose()?,
                    work_item: args.options.work_item.clone(),
                    description: args.options.description.clone(),
                    shell: args.options.shell.clone().or(recovered.0),
                    launch_command: args.options.launch_command.clone(),
                    model: args.options.model.clone(),
                    agent: args.options.agent.clone(),
                    agency: boolean_override(args.options.agency, args.options.no_agency, None),
                    yolo: boolean_override(args.options.yolo, args.options.no_yolo, None),
                    persist_agent_session: boolean_override(
                        args.options.persist_agent_session,
                        args.options.no_persist_agent_session,
                        None,
                    ),
                    agent_session_id: args.options.agent_session_id.clone(),
                    agent_session_name: args.options.agent_session_name.clone(),
                    resume_command_template: args.options.resume_command_template.clone(),
                    start_command_template: args.options.start_command_template.clone(),
                    neovim: boolean_override(args.options.neovim, args.options.no_neovim, None),
                    neovim_layout_script: args.options.neovim_layout_script.clone(),
                    force: args.force,
                    dry_run: args.dry_run,
                    delete_branch: args.delete_branch,
                    icon: args.options.icon.clone().or_else(|| {
                        appearance.as_ref().map(|profile| {
                            profile
                                .get("icon")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("")
                                .to_owned()
                        })
                    }),
                    tab_color: args.options.tab_color.clone().or_else(|| {
                        appearance.as_ref().map(|profile| {
                            profile
                                .get("tabColor")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("")
                                .to_owned()
                        })
                    }),
                    allow_app_title: boolean_override(
                        args.options.allow_app_title,
                        args.options.no_allow_app_title,
                        appearance.as_ref().map(|profile| {
                            !profile
                                .get("suppressApplicationTitle")
                                .and_then(serde_json::Value::as_bool)
                                .unwrap_or(false)
                        }),
                    ),
                },
            )?;
            if args.dry_run {
                render_update_preview(&metadata, args, fetch);
                return Ok(());
            }
            let warnings = {
                let _phase = progress.phase("Updating terminal and editor integrations");
                apply_profiles(&metadata)
            };
            render_lifecycle_with_warnings("update", &metadata, args.options.json, warnings);
            Ok(())
        }
        Some(Command::Get(args)) => {
            let (code_root, work_root) =
                roots(args.work_root.as_deref(), args.code_root.as_deref());
            if args.orphaned {
                return dispatch_orphaned(&code_root, &work_root, args.json);
            }
            let service = crate::workspace::WorkspaceService::new(default_code_root(), work_root);
            let (metadata, warnings) = service.get_with_warnings(args.name.as_deref())?;
            let named = args.name.is_some();
            if args.json {
                let metadata = if args.detailed {
                    metadata
                        .into_iter()
                        .map(detailed_metadata)
                        .collect::<Result<Vec<_>>>()?
                } else {
                    metadata
                        .into_iter()
                        .map(serde_json::to_value)
                        .collect::<Result<Vec<_>, _>>()?
                };
                let data = if named {
                    metadata
                        .into_iter()
                        .next()
                        .unwrap_or(serde_json::Value::Null)
                } else {
                    serde_json::Value::Array(metadata)
                };
                config_json_with_warnings("get", data, warnings);
            } else {
                render_get_human(&metadata, named, args.detailed)?;
                for warning in warnings {
                    crate::output::stderr(
                        &format!("warning: {warning}"),
                        crate::output::Style::Warning,
                    );
                }
            }
            Ok(())
        }
        Some(Command::Remove(args)) => {
            let progress = crate::progress::Progress::stderr(!args.json && !args.quiet);
            let preflight = progress.phase("Preparing workspace removal");
            if args.delete_branch && args.no_delete_branch {
                bail!("Pass either --delete-branch or --no-delete-branch, not both.");
            }
            if args.delete_remote_branch && args.no_delete_branch {
                bail!("--delete-remote-branch cannot be combined with --no-delete-branch.");
            }
            let delete_branch = !args.no_delete_branch;
            let (code_root, work_root) =
                roots(args.work_root.as_deref(), args.code_root.as_deref());
            let workspace_path = removal_workspace_path(&args.name, &work_root)?;
            let service = crate::workspace::WorkspaceService::new(code_root.clone(), work_root)
                .with_progress(progress.clone());
            let interactive = !args.json && io::stdin().is_terminal() && io::stdout().is_terminal();
            let inventory =
                service
                    .prepare_removal(&args.name)
                    .map_err(|source| RemovalFailure {
                        workspace: workspace_path.clone(),
                        source,
                    })?;
            let settings = prepare_removal_settings(&args.name, &workspace_path)?;
            let summary = inventory.summary();
            let settings_changes = settings.changes();
            let branch_plan =
                removal_branch_plan(&summary, delete_branch, args.delete_remote_branch);
            drop(preflight);
            if args.dry_run {
                render_removal_result(
                    args.json,
                    false,
                    "preview",
                    &summary,
                    &settings_changes,
                    &branch_plan,
                    &summary.warnings,
                );
                return Ok(());
            }
            let (force, mut warnings) = confirm_removal(
                &inventory.dirty_worktrees,
                &inventory.user_content,
                args.force,
                interactive,
                |message| {
                    prompt_bool(
                        &format!(
                            "{}\n\n{}",
                            removal_plan_text(&summary, &settings_changes, &branch_plan, false,),
                            message
                        ),
                        false,
                    )
                },
            )?;
            settings.revalidate()?;
            let profiles_removed = settings.has_changes();
            let outcome = service
                .remove_prepared_with_options(
                    inventory,
                    force,
                    delete_branch,
                    args.delete_remote_branch,
                    |_| {
                        settings
                            .apply()
                            .map_err(crate::workspace::WorkspaceError::SettingsCleanup)?;
                        Ok(Vec::new())
                    },
                )
                .map_err(|source| RemovalFailure {
                    workspace: workspace_path.clone(),
                    source,
                })?;
            warnings.extend(outcome.warnings.clone());
            if workspace_path.exists() {
                return Err(RemovalFailure {
                    workspace: workspace_path.clone(),
                    source: crate::workspace::WorkspaceError::PartialCleanup(
                        "workspace directory remains; rerun removal to inspect remaining contents"
                            .into(),
                    ),
                }
                .into());
            }
            if let Some(repository) = args.prune_worktrees_in.as_deref() {
                let _phase = progress.phase("Pruning stale Git worktree registrations");
                let repository = Path::new(repository);
                let repository = if repository.is_absolute() {
                    repository.to_owned()
                } else {
                    code_root.join(repository)
                };
                crate::gitops::prune_worktrees(&repository)?;
            }
            for pending in &outcome.pending_branch_deletions {
                match pending.unpushed_commits {
                    None => warnings.push(format!(
                        "kept branch '{}' in {}: configured base ref is unknown",
                        pending.branch,
                        pending.repository.display(),
                    )),
                    Some(count) => warnings.push(format!(
                        "kept branch '{}' in {}: {count} commit(s) are not merged",
                        pending.branch,
                        pending.repository.display(),
                    )),
                }
            }
            for branch in &outcome.branch_outcomes {
                for (location, action) in [("local", &branch.local), ("remote", &branch.remote)] {
                    if matches!(action.status, "preserved" | "failed") {
                        warnings.push(format!(
                            "kept {location} branch '{}' in {}: {}",
                            branch.branch,
                            branch.repository.display(),
                            action
                                .reason
                                .as_deref()
                                .unwrap_or("cleanup was not completed")
                        ));
                    }
                }
            }
            let removed = outcome.removed || profiles_removed;
            let status = if removed { "removed" } else { "not_found" };
            warnings.sort();
            warnings.dedup();
            render_removal_result(
                args.json,
                removed,
                status,
                &summary,
                &settings_changes,
                &outcome.branch_outcomes,
                &warnings,
            );
            Ok(())
        }
        Some(Command::SessionLaunch(args)) => {
            let decode = |value: &str| -> Result<String> {
                Ok(String::from_utf8(
                    base64::engine::general_purpose::STANDARD.decode(value)?,
                )?)
            };
            let marker = decode(&args.marker_b64)?;
            let start = decode(&args.start_b64)?;
            let resume = decode(&args.resume_b64)?;
            let code = crate::session::run_persistent_session(
                Path::new(&marker),
                &args.identity,
                &start,
                &resume,
            )?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
    }
}

fn underlying_launch_command(metadata: &crate::model::WorkspaceMetadata) -> Result<Option<String>> {
    let command = crate::session::compute_effective_launch_command(
        &crate::session::EffectiveLaunchCommandRequest {
            launch_command: metadata.launch_command.clone().unwrap_or_default(),
            model: metadata.model.clone(),
            persist_agent_session: metadata.persist_agent_session,
            agent_session_id: metadata.agent_session_id.clone().unwrap_or_default(),
            agent_session_name: metadata.agent_session_name.clone().unwrap_or_default(),
            workspace_name: metadata.name.clone(),
            workspace_path: metadata.path.clone(),
            resume_command_template: metadata.resume_command_template.clone().unwrap_or_default(),
            start_command_template: metadata.start_command_template.clone().unwrap_or_default(),
            agent: metadata.agent.clone().unwrap_or_default(),
            agency: metadata.agency,
            yolo: metadata.yolo,
        },
    )?;
    Ok((!command.is_empty()).then_some(command))
}

fn prepare_terminal_launcher(
    metadata: &crate::model::WorkspaceMetadata,
    launch_command: Option<&str>,
    shell: &str,
    file_name: &str,
    record_ownership: bool,
) -> Result<PathBuf> {
    let work_root = Path::new(&metadata.path)
        .parent()
        .ok_or_else(|| anyhow::anyhow!("workspace path has no parent"))?;
    let service = crate::workspace::WorkspaceService::new(default_code_root(), work_root);
    if record_ownership {
        service
            .prepare_terminal_launcher(&metadata.name, shell, file_name)
            .map_err(Into::into)
    } else {
        service
            .prepare_terminal_launcher_for_open(&metadata.name, launch_command, shell, file_name)
            .map_err(Into::into)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CurrentTerminalCommand {
    program: OsString,
    arguments: Vec<OsString>,
}

impl CurrentTerminalCommand {
    fn manual_command(&self) -> String {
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

fn shell_leaf(shell: &str) -> String {
    shell
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(shell)
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_owned()
}

fn build_current_terminal_command(
    platform: crate::integrations::LaunchPlatform,
    metadata: &crate::model::WorkspaceMetadata,
    effective_command: Option<&str>,
    environment_shell: Option<OsString>,
) -> Result<CurrentTerminalCommand> {
    use crate::integrations::LaunchPlatform;
    match platform {
        LaunchPlatform::Windows => {
            let shell = metadata.shell.as_deref().unwrap_or("pwsh");
            let arguments = match effective_command.filter(|command| !command.is_empty()) {
                None => Vec::new(),
                Some(command) => match shell_leaf(shell).as_str() {
                    "pwsh" | "powershell" => {
                        vec![OsString::from("-Command"), OsString::from(command)]
                    }
                    "cmd" => vec![
                        OsString::from("/d"),
                        OsString::from("/s"),
                        OsString::from("/c"),
                        OsString::from(command),
                    ],
                    "bash" | "dash" | "fish" | "ksh" | "sh" | "zsh" => {
                        vec![OsString::from("-c"), OsString::from(command)]
                    }
                    "wsl" => vec![
                        OsString::from("--"),
                        OsString::from("bash"),
                        OsString::from("-c"),
                        OsString::from(command),
                    ],
                    _ => bail!("unsupported workspace shell for current-terminal launch: {shell}"),
                },
            };
            Ok(CurrentTerminalCommand {
                program: OsString::from(shell),
                arguments,
            })
        }
        LaunchPlatform::Macos | LaunchPlatform::Linux => {
            if let Some(command) = effective_command.filter(|command| !command.is_empty()) {
                Ok(CurrentTerminalCommand {
                    program: OsString::from("/bin/sh"),
                    arguments: vec![OsString::from("-c"), OsString::from(command)],
                })
            } else {
                Ok(CurrentTerminalCommand {
                    program: environment_shell.unwrap_or_else(|| {
                        OsString::from(if platform == LaunchPlatform::Macos {
                            "/bin/zsh"
                        } else {
                            "/bin/bash"
                        })
                    }),
                    arguments: Vec::new(),
                })
            }
        }
        LaunchPlatform::Other => {
            bail!("opening workspaces is unsupported on this platform")
        }
    }
}

fn launch_in_current_terminal(
    metadata: &crate::model::WorkspaceMetadata,
    no_neovim: bool,
) -> Result<OpenResult> {
    let platform = crate::integrations::LaunchPlatform::current();
    let effective_command = if no_neovim {
        underlying_launch_command(metadata)?
    } else {
        metadata.effective_launch_command.clone()
    };
    let command = build_current_terminal_command(
        platform,
        metadata,
        effective_command.as_deref(),
        env::var_os("SHELL"),
    )?;
    let manual = if platform == crate::integrations::LaunchPlatform::Windows {
        format!(
            "Set-Location -LiteralPath '{}'; {}",
            metadata.path.replace('\'', "''"),
            command.manual_command()
        )
    } else {
        format!(
            "cd -- {} && {}",
            crate::integrations::bash_single_quote(&metadata.path),
            command.manual_command()
        )
    };
    let status = ProcessCommand::new(&command.program)
        .args(&command.arguments)
        .current_dir(&metadata.path)
        .status()
        .map_err(|error| OpenLaunchError {
            message: format!("failed to launch workspace command in the current terminal: {error}"),
            manual: manual.clone(),
            unavailable: false,
        })?;
    if !status.success() {
        return Err(OpenLaunchError {
            message: format!(
                "workspace command exited with status {}",
                status
                    .code()
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "terminated by signal".into())
            ),
            manual,
            unavailable: false,
        }
        .into());
    }
    Ok(OpenResult {
        name: metadata.name.clone(),
        path: metadata.path.clone(),
        terminal: "current".into(),
        neovim: metadata.neovim && !no_neovim,
        effective_command,
    })
}

fn launch_workspace(
    metadata: &crate::model::WorkspaceMetadata,
    terminal: crate::integrations::TerminalBackend,
    no_neovim: bool,
    record_launcher_ownership: bool,
) -> Result<OpenResult> {
    use crate::integrations::{LaunchPlatform, TerminalBackend};
    let platform = LaunchPlatform::current();
    let effective_command = if no_neovim {
        underlying_launch_command(metadata)?
    } else {
        metadata.effective_launch_command.clone()
    };
    let neovim = metadata.neovim && !no_neovim;
    let native_manual = match platform {
        LaunchPlatform::Windows => format!("wt -d \"{}\"", metadata.path),
        LaunchPlatform::Macos | LaunchPlatform::Linux => {
            format!("cd \"{}\"", metadata.path)
        }
        LaunchPlatform::Other => metadata.path.clone(),
    };
    let incompatible = !matches!(
        (platform, terminal),
        (_, TerminalBackend::Auto)
            | (LaunchPlatform::Windows, TerminalBackend::WindowsTerminal)
            | (LaunchPlatform::Macos, TerminalBackend::TerminalApp)
            | (
                LaunchPlatform::Linux,
                TerminalBackend::XdgTerminalExec
                    | TerminalBackend::XTerminalEmulator
                    | TerminalBackend::GnomeTerminal
                    | TerminalBackend::Konsole
                    | TerminalBackend::Xfce4Terminal
                    | TerminalBackend::Xterm,
            )
    );
    if incompatible {
        return Err(OpenLaunchError {
            message: format!(
                "terminal '{}' is incompatible with this platform",
                terminal.as_str()
            ),
            manual: native_manual,
            unavailable: true,
        }
        .into());
    }
    let script_path = match platform {
        LaunchPlatform::Macos => Some(prepare_terminal_launcher(
            metadata,
            effective_command.as_deref(),
            "/bin/zsh",
            if no_neovim {
                "launch-macos-terminal-no-neovim.sh"
            } else {
                "launch-macos-terminal.sh"
            },
            record_launcher_ownership,
        )?),
        LaunchPlatform::Linux => Some(prepare_terminal_launcher(
            metadata,
            effective_command.as_deref(),
            "/bin/bash",
            if no_neovim {
                "launch-linux-terminal-no-neovim.sh"
            } else {
                "launch-linux-terminal.sh"
            },
            record_launcher_ownership,
        )?),
        _ => None,
    };
    let search_path = env::var_os("PATH").unwrap_or_default();
    let windows_command_override = (platform == LaunchPlatform::Windows && no_neovim)
        .then(|| {
            crate::integrations::wrap_command_for_shell(
                metadata.shell.as_deref().unwrap_or("pwsh"),
                effective_command.as_deref().unwrap_or_default(),
            )
        })
        .transpose()?;
    let launch = crate::integrations::build_terminal_command(
        platform,
        terminal,
        metadata,
        script_path.as_deref(),
        windows_command_override.as_deref(),
        &search_path,
    )
    .map_err(|message| OpenLaunchError {
        message,
        manual: script_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or(native_manual),
        unavailable: true,
    })?;
    let manual = launch.manual_command();
    ProcessCommand::new(&launch.program)
        .args(&launch.arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| OpenLaunchError {
            message: format!(
                "failed to launch terminal '{}': {error}",
                launch.terminal.as_str()
            ),
            manual,
            unavailable: false,
        })?;
    Ok(OpenResult {
        name: metadata.name.clone(),
        path: metadata.path.clone(),
        terminal: launch.terminal.as_str().to_owned(),
        neovim,
        effective_command,
    })
}

fn dispatch_orphaned(code_root: &Path, work_root: &Path, json: bool) -> Result<()> {
    #[allow(unused_mut)]
    let mut profiles: Vec<String> = Vec::new();
    #[cfg(windows)]
    {
        let settings = env::var_os("LOCI_WINDOWS_TERMINAL_SETTINGS")
            .map(PathBuf::from)
            .or_else(|| {
                crate::integrations::windows_terminal::settings_candidates(None)
                    .into_iter()
                    .find(|candidate| candidate.is_file())
            });
        if let Some(settings) = settings {
            profiles =
                crate::integrations::windows_terminal::cleanup(&settings, &[], true, work_root)?
                    .removed;
        }
    }
    let worktrees = crate::gitops::stale_worktrees(code_root, work_root);
    let (vscode_profiles, mut warnings) = orphaned_vscode_profiles(work_root)?;
    let data = serde_json::json!({
        "profiles": profiles.clone(),
        "vscode_profiles": vscode_profiles.clone(),
        "stale_worktrees": worktrees.iter().map(|item| serde_json::json!({
            "repository": item.repository,
            "path": item.path,
        })).collect::<Vec<_>>(),
    });
    if json {
        config_json_with_warnings("get", data, warnings.clone());
    } else if profiles.is_empty() && vscode_profiles.is_empty() && worktrees.is_empty() {
        println!("No orphaned integrations found.");
    } else {
        if !profiles.is_empty() {
            println!("Orphaned Windows Terminal profiles:");
            for profile in profiles {
                println!("  {profile}");
            }
        }
        if !vscode_profiles.is_empty() {
            println!("Candidate stale or unverified VS Code profiles:");
            for profile in &vscode_profiles {
                println!(
                    "  {} in {} ({})",
                    profile["profile"].as_str().unwrap_or_default(),
                    profile["settings_path"].as_str().unwrap_or_default(),
                    profile["reason"].as_str().unwrap_or_default()
                );
            }
        }
        if !worktrees.is_empty() {
            println!("Stale Git worktrees:");
            for worktree in worktrees {
                println!("  {}: {}", worktree.repository, worktree.path.display());
            }
        }
    }
    if !json {
        warnings.sort();
        warnings.dedup();
        for warning in warnings {
            crate::output::stderr(
                &format!("warning: {warning}"),
                crate::output::Style::Warning,
            );
        }
    }
    Ok(())
}

fn orphaned_vscode_profiles(work_root: &Path) -> Result<(Vec<serde_json::Value>, Vec<String>)> {
    let mut candidates = Vec::new();
    let mut warnings = Vec::new();
    let entries = match fs::read_dir(work_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((candidates, warnings));
        }
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let workspace = entry.path();
        let settings_path = workspace.join(".vscode/settings.json");
        let bytes = match fs::read(&settings_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                warnings.push(format!(
                    "cannot inspect VS Code settings {}: {error}",
                    settings_path.display()
                ));
                continue;
            }
        };
        let document: serde_json::Value = match serde_json::from_slice(&bytes) {
            Ok(document) => document,
            Err(error) => {
                warnings.push(format!(
                    "cannot parse VS Code settings {}: {error}",
                    settings_path.display()
                ));
                continue;
            }
        };
        let workspace_name = entry.file_name().to_string_lossy().into_owned();
        let metadata = crate::store::read(&workspace);
        for (key, profiles) in document.as_object().into_iter().flatten() {
            if !key.starts_with("terminal.integrated.profiles.") {
                continue;
            }
            let Some(profiles) = profiles.as_object() else {
                continue;
            };
            for profile in profiles.keys().filter(|name| name.starts_with("LOCI: ")) {
                let expected_name = format!("LOCI: {workspace_name}");
                let reason = if profile != &expected_name {
                    Some("profile name does not match its containing workspace")
                } else {
                    match &metadata {
                        Ok(metadata) if !metadata.vscode_profile => {
                            Some("workspace metadata disables the VS Code profile")
                        }
                        Ok(_) => None,
                        Err(_) => Some("workspace metadata is missing or invalid"),
                    }
                };
                if let Some(reason) = reason {
                    candidates.push(serde_json::json!({
                        "workspace": &workspace,
                        "settings_path": &settings_path,
                        "profile": profile,
                        "reason": reason,
                    }));
                }
            }
        }
    }
    candidates.sort_by_key(|candidate| candidate["settings_path"].to_string());
    warnings.sort();
    warnings.dedup();
    Ok((candidates, warnings))
}

fn workspace_metadata(name: &str, work_root: &Path) -> Result<crate::model::WorkspaceMetadata> {
    let workspace = crate::paths::workspace_path(name, work_root)?;
    crate::store::read(&workspace).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            crate::workspace::WorkspaceError::NotFound(name.to_owned()).into()
        } else {
            error.into()
        }
    })
}

fn validate_boolean_overrides(options: &WorkspaceOptions) -> Result<()> {
    let conflicts = [
        (options.agency, options.no_agency, "--agency", "--no-agency"),
        (options.yolo, options.no_yolo, "--yolo", "--no-yolo"),
        (
            options.persist_agent_session,
            options.no_persist_agent_session,
            "--persist-agent-session",
            "--no-persist-agent-session",
        ),
        (options.neovim, options.no_neovim, "--neovim", "--no-neovim"),
        (
            options.allow_app_title,
            options.no_allow_app_title,
            "--allow-app-title",
            "--no-allow-app-title",
        ),
        (
            options.agents_file,
            options.no_agents_file,
            "--agents-file",
            "--no-agents-file",
        ),
        (options.fetch, options.no_fetch, "--fetch", "--no-fetch"),
    ];
    if let Some((_, _, positive, negative)) = conflicts.iter().find(|(p, n, _, _)| *p && *n) {
        bail!("Pass either {positive} or {negative}, not both.");
    }

    Ok(())
}

fn validate_repository_roles(active: &[String], helpers: &[String]) -> Result<()> {
    let active = active
        .iter()
        .map(|value| value.to_ascii_lowercase())
        .collect::<std::collections::HashSet<_>>();
    if let Some(repository) = helpers
        .iter()
        .find(|value| active.contains(&value.to_ascii_lowercase()))
    {
        bail!("repository {repository:?} cannot be both active and helper");
    }

    Ok(())
}

fn validate_repository_paths(active: &[PathBuf], helpers: &[PathBuf]) -> Result<()> {
    let identities = active
        .iter()
        .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect::<Vec<_>>();
    for helper in helpers {
        let helper_identity = fs::canonicalize(helper).unwrap_or_else(|_| helper.clone());
        if identities.iter().any(|active| {
            if cfg!(windows) {
                active
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&helper_identity.to_string_lossy())
            } else {
                active == &helper_identity
            }
        }) {
            bail!(
                "repository {:?} cannot be both active and helper",
                helper.display()
            );
        }
    }
    Ok(())
}

fn removal_workspace_path(name: &str, work_root: &Path) -> Result<PathBuf> {
    if !crate::paths::validate_component(name) {
        return Err(RemovalFailure {
            workspace: work_root.join(name),
            source: crate::workspace::WorkspaceError::InvalidName,
        }
        .into());
    }
    crate::paths::workspace_path(name, work_root).map_err(|source| {
        RemovalFailure {
            workspace: work_root.join(name),
            source: crate::workspace::WorkspaceError::InvalidInput(format!(
                "cannot resolve workspace path under {}: {source}",
                work_root.display()
            )),
        }
        .into()
    })
}

fn boolean_override(positive: bool, negative: bool, current: Option<bool>) -> Option<bool> {
    if positive {
        Some(true)
    } else if negative {
        Some(false)
    } else {
        current
    }
}

fn creation_overrides(args: &NewArgs) -> crate::profile::Profile {
    let options = &args.options;
    crate::profile::Profile {
        active_repos: Some(args.active_repo.clone()),
        helper_repos: Some(args.helper_repo.clone()),
        branch: options.branch.clone(),
        base_ref: options.base_ref.clone(),
        helper_mode: options.helper_mode.clone(),
        prune_helpers: boolean_override(args.prune_helpers, args.no_prune_helpers, None),
        shell: options.shell.clone(),
        launch_command: options.launch_command.clone(),
        model: options.model.clone(),
        agent: options.agent.clone(),
        agency: boolean_override(options.agency, options.no_agency, None),
        yolo: boolean_override(options.yolo, options.no_yolo, None),
        persist_agent_session: boolean_override(
            options.persist_agent_session,
            options.no_persist_agent_session,
            None,
        ),
        agent_session_id: options.agent_session_id.clone(),
        agent_session_name: options.agent_session_name.clone(),
        resume_command_template: options.resume_command_template.clone(),
        start_command_template: options.start_command_template.clone(),
        neovim: boolean_override(options.neovim, options.no_neovim, None),
        neovim_layout_script: options.neovim_layout_script.clone(),
        allow_app_title: boolean_override(
            options.allow_app_title,
            options.no_allow_app_title,
            None,
        ),
        description: options.description.clone(),
        work_item: options.work_item.clone(),
        terminal_profile: boolean_override(args.terminal_profile, args.no_terminal_profile, None),
        agents_file: boolean_override(options.agents_file, options.no_agents_file, None),
        fetch: boolean_override(options.fetch, options.no_fetch, None),
        open_workspace: boolean_override(args.open, args.no_open, None),
        icon: options.icon.clone(),
        tab_color: options.tab_color.clone(),
    }
}

pub fn render_error(cli: &Cli, error: &Error) -> i32 {
    let code = exit_code(error);
    if cli.json_requested() {
        println!(
            "{}",
            serde_json::json!({"schema_version": 2, "command": command_name(cli), "success": false, "data": serde_json::Value::Null, "warnings": [], "error": {"code": error_code(error), "message": format!("{error:#}"), "details": error_details(error)}})
        );
    } else {
        crate::output::stderr(&format!("{error:#}"), crate::output::Style::Error);
    }
    code
}

fn parse_diagnostic_context(args: &[std::ffi::OsString]) -> (bool, String) {
    let mut definition = Cli::command();
    definition.build();
    let mut command = &definition;
    let mut names = Vec::new();
    let mut json = false;
    let mut skip_value = false;
    for argument in args.iter().skip(1) {
        if skip_value {
            skip_value = false;
            if !argument
                .to_str()
                .is_some_and(|value| value.starts_with("--"))
            {
                continue;
            }
        }
        let Some(argument) = argument.to_str() else {
            continue;
        };
        if argument == "--" {
            break;
        }
        if let Some(option) = argument.strip_prefix("--") {
            let (name, inline_value) = option
                .split_once('=')
                .map_or((option, false), |(name, _)| (name, true));
            if name == "json"
                && !inline_value
                && !matches!(
                    names.first().copied(),
                    Some("completions" | "session-launch" | "help")
                )
            {
                json = true;
            }
            if let Some(option) = command
                .get_arguments()
                .find(|option| option.get_long() == Some(name))
            {
                skip_value = option.get_action().takes_values() && !inline_value;
            }
        } else if let Some(subcommand) = command.find_subcommand(argument) {
            names.push(subcommand.get_name());
            command = subcommand;
        }
    }
    let name = if names.is_empty() {
        "loci".to_owned()
    } else {
        names.join(".")
    };
    (json, name)
}

pub fn render_parse_error(args: &[std::ffi::OsString], error: &clap::Error) -> bool {
    let (json, command) = parse_diagnostic_context(args);
    if json {
        println!(
            "{}",
            serde_json::json!({
                "schema_version": 2, "command": command, "success": false,
                "data": null, "warnings": [],
                "error": {"code": "invalid_arguments", "message": error.to_string()}
            })
        );
    }
    json
}

impl Cli {
    fn json_requested(&self) -> bool {
        match self.command.as_ref() {
            Some(Command::New(a)) => a.options.json,
            Some(Command::Update(a)) => a.options.json,
            Some(Command::Open(a)) => a.json,
            Some(Command::Get(a)) => a.json,
            Some(Command::Remove(a)) => a.json,
            Some(Command::Config(a)) => match &a.command {
                ConfigCommand::Init(a)
                | ConfigCommand::Show(a)
                | ConfigCommand::List(a)
                | ConfigCommand::Path(a)
                | ConfigCommand::Validate(a)
                | ConfigCommand::Reset(a) => a.json,
                ConfigCommand::Set(a) => a.options.json,
                ConfigCommand::Add(a) => a.options.json,
            },
            Some(Command::Skills(a)) => match &a.command {
                SkillsCommand::Install(a) => a.json,
            },
            _ => false,
        }
    }
}

fn command_name(cli: &Cli) -> &'static str {
    match cli.command.as_ref() {
        Some(Command::New(_)) => "new",
        Some(Command::Update(_)) => "update",
        Some(Command::Open(_)) => "open",
        Some(Command::Get(_)) => "get",
        Some(Command::Remove(_)) => "remove",
        Some(Command::Config(a)) => match &a.command {
            ConfigCommand::Init(_) => "config.init",
            ConfigCommand::Add(_) => "config.add",
            ConfigCommand::Show(_) => "config.show",
            ConfigCommand::List(_) => "config.list",
            ConfigCommand::Path(_) => "config.path",
            ConfigCommand::Validate(_) => "config.validate",
            ConfigCommand::Set(_) => "config.set",
            ConfigCommand::Reset(_) => "config.reset",
        },
        Some(Command::Skills(a)) => match &a.command {
            SkillsCommand::Install(_) => "skills.install",
        },
        _ => "loci",
    }
}

fn error_code(error: &Error) -> &'static str {
    if let Some(error) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<OpenLaunchError>())
    {
        return if error.unavailable {
            "terminal_unavailable"
        } else {
            "launch_failed"
        };
    }
    if let Some(failure) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<RemovalFailure>())
    {
        match &failure.source {
            crate::workspace::WorkspaceError::Unmanaged(_)
            | crate::workspace::WorkspaceError::RemovalBlocked { .. } => {
                return "removal_blocked";
            }
            crate::workspace::WorkspaceError::RemovalChanged { .. } => {
                return "removal_changed";
            }
            _ => {}
        }
    }
    if let Some(error) = error
        .chain()
        .find_map(|e| e.downcast_ref::<crate::integrations::IntegrationError>())
    {
        use crate::integrations::IntegrationError;
        match error {
            IntegrationError::InvalidJson(_) => return "invalid_settings",
            IntegrationError::SettingsChanged(_) => return "removal_changed",
            IntegrationError::SettingsWrite { .. } => return "settings_error",
            IntegrationError::SettingsRollback { .. } => return "partial_cleanup",
            _ => {}
        }
    }
    if let Some(error) = error
        .chain()
        .find_map(|e| e.downcast_ref::<RemovalConfirmationError>())
    {
        return match error {
            RemovalConfirmationError::Required(_) => "dirty_worktree",
            RemovalConfirmationError::UserContent(_) => "user_content",
            RemovalConfirmationError::Cancelled => "cancelled",
        };
    }
    if let Some(error) = error
        .chain()
        .find_map(|e| e.downcast_ref::<crate::skills::SkillError>())
    {
        return match error {
            crate::skills::SkillError::InvalidHome(_)
            | crate::skills::SkillError::NoTargets
            | crate::skills::SkillError::UnknownAgent(_) => "invalid_arguments",
            crate::skills::SkillError::Conflict(_) => "skill_conflict",
            crate::skills::SkillError::UnsafePath(_) => "unsafe_skill_path",
            crate::skills::SkillError::Io { .. } => "skill_install_failed",
            crate::skills::SkillError::Rollback { .. } => "partial_cleanup",
        };
    }
    if error
        .chain()
        .any(|e| e.downcast_ref::<crate::profile::ProfileError>().is_some())
    {
        return "invalid_profile";
    }
    if let Some(e) = error
        .chain()
        .find_map(|e| e.downcast_ref::<crate::workspace::WorkspaceError>())
    {
        return match e {
            crate::workspace::WorkspaceError::NotFound(_) => "workspace_not_found",
            crate::workspace::WorkspaceError::InvalidName => "invalid_workspace_name",
            crate::workspace::WorkspaceError::InvalidInput(_) => "invalid_arguments",
            crate::workspace::WorkspaceError::RemovalBlocked { .. } => "removal_blocked",
            crate::workspace::WorkspaceError::RemovalChanged { .. } => "removal_changed",
            crate::workspace::WorkspaceError::Git(_) => "git_error",
            crate::workspace::WorkspaceError::Unmanaged(_) => "mutation_failed",
            crate::workspace::WorkspaceError::PartialCleanup(_) => "partial_cleanup",
            crate::workspace::WorkspaceError::SettingsCleanup(_) => "partial_cleanup",
            _ => "workspace_error",
        };
    }
    "invalid_arguments"
}

fn exit_code(error: &Error) -> i32 {
    if error
        .chain()
        .any(|cause| cause.downcast_ref::<OpenLaunchError>().is_some())
    {
        return 6;
    }
    if let Some(failure) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<RemovalFailure>())
    {
        if matches!(
            failure.source,
            crate::workspace::WorkspaceError::RemovalBlocked { .. }
                | crate::workspace::WorkspaceError::RemovalChanged { .. }
        ) {
            return 6;
        }
    }
    if let Some(error) = error
        .chain()
        .find_map(|e| e.downcast_ref::<crate::integrations::IntegrationError>())
    {
        use crate::integrations::IntegrationError;
        match error {
            IntegrationError::InvalidJson(_) => return 2,
            IntegrationError::SettingsChanged(_) | IntegrationError::SettingsWrite { .. } => {
                return 6
            }
            IntegrationError::SettingsRollback { .. } => return 7,
            _ => {}
        }
    }
    if let Some(error) = error
        .chain()
        .find_map(|e| e.downcast_ref::<RemovalConfirmationError>())
    {
        return match error {
            RemovalConfirmationError::Required(_) => 2,
            RemovalConfirmationError::UserContent(_) => 2,
            RemovalConfirmationError::Cancelled => 8,
        };
    }
    if let Some(error) = error
        .chain()
        .find_map(|e| e.downcast_ref::<crate::skills::SkillError>())
    {
        return match error {
            crate::skills::SkillError::InvalidHome(_)
            | crate::skills::SkillError::NoTargets
            | crate::skills::SkillError::UnknownAgent(_)
            | crate::skills::SkillError::Conflict(_) => 2,
            crate::skills::SkillError::UnsafePath(_) | crate::skills::SkillError::Io { .. } => 6,
            crate::skills::SkillError::Rollback { .. } => 7,
        };
    }
    if let Some(e) = error
        .chain()
        .find_map(|e| e.downcast_ref::<crate::workspace::WorkspaceError>())
    {
        return match e {
            crate::workspace::WorkspaceError::NotFound(_) => 3,
            crate::workspace::WorkspaceError::Git(_) => 5,
            crate::workspace::WorkspaceError::Unmanaged(_) => 6,
            crate::workspace::WorkspaceError::RemovalBlocked { .. }
            | crate::workspace::WorkspaceError::RemovalChanged { .. } => 6,
            crate::workspace::WorkspaceError::PartialCleanup(_) => 7,
            crate::workspace::WorkspaceError::SettingsCleanup(_) => 7,
            crate::workspace::WorkspaceError::InvalidName => 2,
            crate::workspace::WorkspaceError::InvalidInput(_) => 2,
            _ => 6,
        };
    }
    2
}

fn error_details(error: &Error) -> serde_json::Value {
    let mut details = serde_json::Map::new();
    for cause in error.chain() {
        if let Some(error) = cause.downcast_ref::<OpenLaunchError>() {
            details.insert("manual_command".into(), serde_json::json!(error.manual));
            details.insert(
                "terminal_unavailable".into(),
                serde_json::json!(error.unavailable),
            );
        }
        if let Some(error) = cause.downcast_ref::<crate::integrations::IntegrationError>() {
            use crate::integrations::IntegrationError;
            match error {
                IntegrationError::InvalidJson(path)
                | IntegrationError::SettingsChanged(path)
                | IntegrationError::SettingsWrite { path, .. } => {
                    details.insert("remaining_paths".into(), serde_json::json!([path]));
                }
                IntegrationError::SettingsRollback { failures, .. } => {
                    details.insert("rollback_failures".into(), serde_json::json!(failures));
                }
                _ => {}
            }
        }
        if let Some(failure) = cause.downcast_ref::<RemovalFailure>() {
            details.insert("workspace".into(), serde_json::json!(failure.workspace));
            if failure.workspace.exists() {
                details.insert(
                    "remaining_paths".into(),
                    serde_json::json!([failure.workspace]),
                );
            }
            match &failure.source {
                crate::workspace::WorkspaceError::RemovalBlocked {
                    path,
                    reason,
                    remediation,
                } => {
                    details.insert("path".into(), serde_json::json!(path));
                    details.insert("reason".into(), serde_json::json!(reason));
                    details.insert("remediation".into(), serde_json::json!(remediation));
                }
                crate::workspace::WorkspaceError::RemovalChanged { path, reason } => {
                    details.insert("path".into(), serde_json::json!(path));
                    details.insert("reason".into(), serde_json::json!(reason));
                    details.insert(
                        "remediation".into(),
                        serde_json::json!("rerun the remove command to build a fresh inventory"),
                    );
                }
                _ => {}
            }
        }
    }
    if details.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::Value::Object(details)
    }
}

fn default_code_root() -> PathBuf {
    home_directory()
        .map(|home| home.join("code"))
        .unwrap_or_else(|| PathBuf::from("code"))
}

fn home_directory() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
}

fn expand_path(value: Option<&str>, default: PathBuf) -> PathBuf {
    let Some(value) = value else {
        return default;
    };
    if value == "~" {
        return home_directory().unwrap_or_default();
    }
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        if let Some(home) = home_directory() {
            return home.join(rest);
        }
    }
    PathBuf::from(value)
}

fn roots(work_root: Option<&str>, code_root: Option<&str>) -> (PathBuf, PathBuf) {
    (
        expand_path(code_root, default_code_root()),
        expand_path(
            work_root,
            home_directory()
                .map(|home| home.join("work"))
                .unwrap_or_else(|| PathBuf::from("work")),
        ),
    )
}

fn repositories(values: &[String], code_root: &Path) -> Vec<PathBuf> {
    values
        .iter()
        .map(|value| {
            let path = expand_path(Some(value), PathBuf::new());
            if path.is_absolute() {
                path
            } else {
                code_root.join(path)
            }
        })
        .collect()
}

fn helper_mode(command: Option<&str>, profile: Option<&str>) -> Result<crate::model::HelperMode> {
    match command.or(profile) {
        None | Some("junction") => Ok(crate::model::HelperMode::Junction),
        Some("copy") => Ok(crate::model::HelperMode::Copy),
        Some(value) => bail!("invalid helper mode: {value}"),
    }
}

fn render_lifecycle_with_warnings(
    command: &str,
    metadata: &crate::model::WorkspaceMetadata,
    json: bool,
    mut warnings: Vec<String>,
) {
    warnings.extend(metadata.warnings.iter().cloned());
    if json {
        config_json_with_warnings(
            command,
            serde_json::to_value(metadata).expect("metadata is serializable"),
            warnings,
        );
    } else {
        let verb = match command {
            "new" => "Created",
            "update" => "Updated",
            _ => "Workspace",
        };
        crate::output::stdout(
            &format!("{verb} workspace: {}", metadata.name),
            crate::output::Style::Success,
        );
        println!("  Path: {}", metadata.path);
        println!("  Branch: {}", metadata.branch);
        println!("  Active repos: {}", display_names(&metadata.active_repos));
        println!(
            "  Helper repos: {} ({:?})",
            display_names(&metadata.helper_repos),
            metadata.helper_mode
        );
        if let Some(command) = metadata.effective_launch_command.as_deref() {
            println!("  Launch command: {command}");
        }
        println!(
            "  Options: terminal profile {}, Neovim {}, persistent session {}",
            enabled_state(metadata.vscode_profile),
            enabled_state(metadata.neovim),
            enabled_state(metadata.persist_agent_session)
        );
        for warning in warnings {
            crate::output::stderr(
                &format!("warning: {warning}"),
                crate::output::Style::Warning,
            );
        }
    }
}

fn display_names(names: &[String]) -> String {
    if names.is_empty() {
        "(none)".to_owned()
    } else {
        names.join(", ")
    }
}

fn enabled_state(value: bool) -> &'static str {
    if value {
        "enabled"
    } else {
        "disabled"
    }
}

fn table_value(value: impl AsRef<str>) -> String {
    let value = value
        .as_ref()
        .split(['\r', '\n'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let value = value.trim();
    if value.is_empty() {
        "-".to_owned()
    } else {
        value.to_owned()
    }
}

fn render_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    if headers.is_empty() {
        return String::new();
    }
    let rows = rows
        .iter()
        .map(|row| {
            (0..headers.len())
                .map(|index| table_value(row.get(index).map(String::as_str).unwrap_or("")))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let widths = headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            rows.iter()
                .map(|row| row[index].chars().count())
                .chain(std::iter::once(header.chars().count()))
                .max()
                .unwrap_or(0)
        })
        .collect::<Vec<_>>();
    let render_row = |values: Vec<String>| {
        values
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let padding = if index + 1 == widths.len() {
                    0
                } else {
                    widths[index].saturating_sub(value.chars().count())
                };
                format!("{value}{}", " ".repeat(padding))
            })
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let mut lines = vec![
        render_row(headers.iter().map(|value| (*value).to_owned()).collect()),
        widths
            .iter()
            .map(|width| "-".repeat(*width))
            .collect::<Vec<_>>()
            .join("-+-"),
    ];
    lines.extend(rows.into_iter().map(render_row));
    lines.join("\n")
}

fn workspace_inventory_table(metadata: &[crate::model::WorkspaceMetadata]) -> String {
    render_table(
        &[
            "Name", "Branch", "Active", "Helpers", "Agent", "Updated", "Path",
        ],
        &metadata
            .iter()
            .map(|workspace| {
                vec![
                    workspace.name.clone(),
                    workspace.branch.clone(),
                    workspace.active_repos.len().to_string(),
                    workspace.helper_repos.len().to_string(),
                    workspace.agent.clone().unwrap_or_default(),
                    workspace.updated_at.clone().unwrap_or_default(),
                    workspace.path.clone(),
                ]
            })
            .collect::<Vec<_>>(),
    )
}

fn workspace_summary_table(metadata: &crate::model::WorkspaceMetadata) -> String {
    let purpose = metadata
        .purpose
        .map(|purpose| match purpose {
            crate::model::WorkspacePurpose::Orchestrator => "orchestrator",
        })
        .unwrap_or("");
    render_table(
        &["Field", "Value"],
        &[
            vec!["Name".into(), metadata.name.clone()],
            vec!["Path".into(), metadata.path.clone()],
            vec!["Branch".into(), metadata.branch.clone()],
            vec!["Purpose".into(), purpose.into()],
            vec![
                "Work item".into(),
                metadata.work_item.clone().unwrap_or_default(),
            ],
            vec![
                "Updated".into(),
                metadata.updated_at.clone().unwrap_or_default(),
            ],
        ],
    )
}

fn workspace_repository_table(metadata: &crate::model::WorkspaceMetadata) -> String {
    let rows = metadata
        .active_repos
        .iter()
        .map(|name| {
            vec![
                "active".into(),
                name.clone(),
                metadata.branch.clone(),
                PathBuf::from(&metadata.path)
                    .join(name)
                    .display()
                    .to_string(),
            ]
        })
        .chain(metadata.helper_repos.iter().map(|name| {
            vec![
                "helper".into(),
                name.clone(),
                String::new(),
                PathBuf::from(&metadata.path)
                    .join("helpers")
                    .join(name)
                    .display()
                    .to_string(),
            ]
        }))
        .collect::<Vec<_>>();
    if rows.is_empty() {
        "No repositories recorded.".to_owned()
    } else {
        render_table(&["Role", "Name", "Branch", "Path"], &rows)
    }
}

fn workspace_agent_table(metadata: &crate::model::WorkspaceMetadata) -> String {
    render_table(
        &["Field", "Value"],
        &[
            vec!["Agent".into(), metadata.agent.clone().unwrap_or_default()],
            vec!["Model".into(), metadata.model.clone().unwrap_or_default()],
            vec!["Agency".into(), enabled_state(metadata.agency).into()],
            vec!["Yolo".into(), enabled_state(metadata.yolo).into()],
            vec!["Neovim".into(), enabled_state(metadata.neovim).into()],
            vec![
                "Persistent session".into(),
                enabled_state(metadata.persist_agent_session).into(),
            ],
            vec![
                "Session ID".into(),
                metadata.agent_session_id.clone().unwrap_or_default(),
            ],
            vec![
                "Session name".into(),
                metadata.agent_session_name.clone().unwrap_or_default(),
            ],
            vec!["Shell".into(), metadata.shell.clone().unwrap_or_default()],
            vec![
                "Launch command".into(),
                metadata.launch_command.clone().unwrap_or_default(),
            ],
            vec![
                "Effective command".into(),
                metadata
                    .effective_launch_command
                    .clone()
                    .unwrap_or_default(),
            ],
        ],
    )
}

fn detailed_repository_table(value: &serde_json::Value) -> String {
    let rows = value["repositories"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|repository| {
            vec![
                repository["role"].as_str().unwrap_or("").into(),
                repository["name"].as_str().unwrap_or("").into(),
                repository["branch"].as_str().unwrap_or("").into(),
                repository["dirty"]
                    .as_bool()
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                repository["unpushed_commits"]
                    .as_u64()
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                repository["path"].as_str().unwrap_or("").into(),
            ]
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        "No repositories recorded.".to_owned()
    } else {
        render_table(
            &["Role", "Name", "Branch", "Dirty", "Unpushed", "Path"],
            &rows,
        )
    }
}

fn workspace_integration_table(
    metadata: &crate::model::WorkspaceMetadata,
    detailed: Option<&serde_json::Value>,
) -> String {
    let helper_mode = match metadata.helper_mode {
        crate::model::HelperMode::Junction => "junction",
        crate::model::HelperMode::Copy => "copy",
    };
    let mut rows = vec![
        vec!["Helper mode".into(), helper_mode.into()],
        vec![
            "VS Code profile".into(),
            enabled_state(metadata.vscode_profile).into(),
        ],
        vec!["Icon".into(), metadata.icon.clone().unwrap_or_default()],
        vec![
            "Tab color".into(),
            metadata.tab_color.clone().unwrap_or_default(),
        ],
        vec![
            "Allow app title".into(),
            metadata
                .allow_app_title
                .map(|value| value.to_string())
                .unwrap_or_default(),
        ],
    ];
    if let Some(detailed) = detailed {
        rows.extend([
            vec![
                "AGENTS.md".into(),
                detailed["has_agents_file"]
                    .as_bool()
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ],
            vec![
                "Terminal profile".into(),
                detailed["has_terminal_profile"]
                    .as_bool()
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ],
            vec![
                "Profile command".into(),
                detailed["profile_command_line"]
                    .as_str()
                    .unwrap_or("")
                    .into(),
            ],
        ]);
    }
    render_table(&["Field", "Value"], &rows)
}

fn render_workspace_details(
    metadata: &crate::model::WorkspaceMetadata,
    detailed: bool,
) -> Result<String> {
    let detailed_value = detailed
        .then(|| detailed_metadata(metadata.clone()))
        .transpose()?;
    let repositories = if let Some(value) = detailed_value.as_ref() {
        detailed_repository_table(value)
    } else {
        workspace_repository_table(metadata)
    };
    Ok(format!(
        "Workspace\n{}\n\nRepositories\n{}\n\nAgent and launch\n{}\n\nIntegrations\n{}",
        workspace_summary_table(metadata),
        repositories,
        workspace_agent_table(metadata),
        workspace_integration_table(metadata, detailed_value.as_ref())
    ))
}

fn render_update_preview(
    metadata: &crate::model::WorkspaceMetadata,
    args: &UpdateArgs,
    fetch: bool,
) {
    let mut fields = serde_json::Map::new();
    macro_rules! field {
        ($name:literal, $value:expr) => {
            if let Some(value) = $value {
                fields.insert($name.into(), serde_json::json!(value));
            }
        };
    }
    field!("branch", args.options.branch.as_deref());
    field!("base_ref", args.options.base_ref.as_deref());
    field!("helper_mode", args.options.helper_mode.as_deref());
    field!("description", args.options.description.as_deref());
    field!("work_item", args.options.work_item.as_deref());
    field!("agent", args.options.agent.as_deref());
    field!("launch_command", args.options.launch_command.as_deref());
    field!("model", args.options.model.as_deref());
    field!("shell", args.options.shell.as_deref());
    field!("agent_session_id", args.options.agent_session_id.as_deref());
    field!(
        "agent_session_name",
        args.options.agent_session_name.as_deref()
    );
    field!(
        "resume_command_template",
        args.options.resume_command_template.as_deref()
    );
    field!(
        "start_command_template",
        args.options.start_command_template.as_deref()
    );
    field!(
        "neovim_layout_script",
        args.options.neovim_layout_script.as_deref()
    );
    field!("icon", args.options.icon.as_deref());
    field!("tab_color", args.options.tab_color.as_deref());
    field!(
        "agency",
        boolean_override(args.options.agency, args.options.no_agency, None)
    );
    field!(
        "yolo",
        boolean_override(args.options.yolo, args.options.no_yolo, None)
    );
    field!(
        "persist_agent_session",
        boolean_override(
            args.options.persist_agent_session,
            args.options.no_persist_agent_session,
            None
        )
    );
    field!(
        "neovim",
        boolean_override(args.options.neovim, args.options.no_neovim, None)
    );
    field!(
        "allow_app_title",
        boolean_override(
            args.options.allow_app_title,
            args.options.no_allow_app_title,
            None
        )
    );
    let data = serde_json::json!({
        "status": "preview",
        "workspace": metadata.path,
        "active_repositories": {
            "add": args.add_active_repo,
            "remove": args.remove_active_repo,
        },
        "helper_repositories": {
            "add": args.add_helper_repo,
            "remove": args.remove_helper_repo,
        },
        "fields": fields,
        "agents_file": !args.options.no_agents_file,
        "force": args.force,
        "delete_branch": args.delete_branch,
        "fetch_requested": fetch,
        "fetch_performed": false,
    });
    if args.options.json {
        config_json_with_warnings("update", data, metadata.warnings.clone());
        return;
    }

    println!("Update preview: {}", metadata.name);
    println!("  Path: {}", metadata.path);
    for (label, add, remove) in [
        (
            "Active repositories",
            &args.add_active_repo,
            &args.remove_active_repo,
        ),
        (
            "Helper repositories",
            &args.add_helper_repo,
            &args.remove_helper_repo,
        ),
    ] {
        if !add.is_empty() {
            println!("  Add {}: {}", label.to_ascii_lowercase(), add.join(", "));
        }
        if !remove.is_empty() {
            println!(
                "  Remove {}: {}",
                label.to_ascii_lowercase(),
                remove.join(", ")
            );
        }
    }
    for (field, value) in data["fields"].as_object().into_iter().flatten() {
        println!("  Set {field}: {value}");
    }
    println!(
        "  Git fetch: {}",
        if fetch {
            "requested, not performed"
        } else {
            "disabled"
        }
    );
    if args.delete_branch {
        println!("  Local branches: delete when safe");
    }
    println!("  Workspace, repository, and settings files were not changed.");
    for warning in &metadata.warnings {
        crate::output::stderr(
            &format!("warning: {warning}"),
            crate::output::Style::Warning,
        );
    }
}

fn render_get_human(
    metadata: &[crate::model::WorkspaceMetadata],
    named: bool,
    detailed: bool,
) -> Result<()> {
    if metadata.is_empty() {
        println!("No workspaces found.");
        return Ok(());
    }
    if named {
        println!("{}", render_workspace_details(&metadata[0], detailed)?);
        return Ok(());
    }
    println!("{}", workspace_inventory_table(metadata));
    if detailed {
        for workspace in metadata {
            println!("\n{}", render_workspace_details(workspace, true)?);
        }
    }
    Ok(())
}

fn detailed_metadata(metadata: crate::model::WorkspaceMetadata) -> Result<serde_json::Value> {
    let mut data = serde_json::to_value(&metadata)?;
    let mut repositories = Vec::new();
    for (name, role, path) in metadata
        .active_repos
        .iter()
        .map(|name| (name, "active", PathBuf::from(&metadata.path).join(name)))
        .chain(metadata.helper_repos.iter().map(|name| {
            (
                name,
                "helper",
                PathBuf::from(&metadata.path).join("helpers").join(name),
            )
        }))
    {
        let (dirty, unpushed) = if role == "active" {
            git_status_details(&path)
        } else {
            (false, None)
        };
        let branch = if role == "active" {
            crate::gitops::current_branch(&path)
        } else {
            None
        };
        repositories.push(serde_json::json!({"name": name, "role": role, "path": path, "branch": branch, "dirty": dirty, "unpushed_commits": unpushed}));
    }
    if let Some(object) = data.as_object_mut() {
        object.insert(
            "repositories".into(),
            serde_json::Value::Array(repositories),
        );
        object.insert(
            "has_agents_file".into(),
            serde_json::Value::Bool(Path::new(&metadata.path).join("AGENTS.md").is_file()),
        );
        let profile = terminal_profile_details(&metadata.name)?;
        object.insert("has_terminal_profile".into(), profile["present"].clone());
        object.insert(
            "profile_command_line".into(),
            profile["command_line"].clone(),
        );
        object.insert("tab_color".into(), profile["tab_color"].clone());
    }
    Ok(data)
}

#[cfg_attr(not(windows), allow(unused_variables))]
fn owned_terminal_profile(name: &str) -> Result<Option<serde_json::Value>> {
    #[cfg(windows)]
    {
        let path = env::var_os("LOCI_WINDOWS_TERMINAL_SETTINGS")
            .map(PathBuf::from)
            .or_else(|| {
                crate::integrations::windows_terminal::settings_candidates(None)
                    .into_iter()
                    .find(|candidate| candidate.is_file())
            });
        if let Some(path) = path {
            return crate::integrations::windows_terminal::owned_profile(
                &path,
                &format!("LOCI: {name}"),
            )
            .map_err(Into::into);
        }
    }
    Ok(None)
}

fn terminal_profile_details(name: &str) -> Result<serde_json::Value> {
    Ok(match owned_terminal_profile(name)? {
        Some(profile) => serde_json::json!({
            "present": true,
            "command_line": profile.get("commandline"),
            "tab_color": profile.get("tabColor"),
        }),
        None => serde_json::json!({"present": false, "command_line": null, "tab_color": null}),
    })
}

#[cfg_attr(not(windows), allow(unused_variables))]
fn recovered_profile_values(name: &str) -> Result<(Option<String>, Option<String>)> {
    #[cfg(windows)]
    {
        if let Some(profile) = owned_terminal_profile(name)? {
            if let Some(commandline) = profile
                .get("commandline")
                .and_then(serde_json::Value::as_str)
            {
                return Ok((
                    first_command_token(commandline),
                    recover_profile_launch_command(commandline),
                ));
            }
        }
    }
    Ok((None, None))
}

#[cfg(windows)]
fn first_command_token(command: &str) -> Option<String> {
    let trimmed = command.trim_start();
    if let Some(value) = trimmed.strip_prefix('"') {
        return value.split('"').next().map(str::to_owned);
    }
    trimmed.split_whitespace().next().map(str::to_owned)
}

#[cfg(windows)]
fn recover_profile_launch_command(commandline: &str) -> Option<String> {
    let encoded = commandline
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|parts| parts[0].eq_ignore_ascii_case("-encodedcommand"))?
        .get(1)
        .copied()?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair));
    let decoded = String::from_utf16(&units.collect::<Vec<_>>()).ok()?;
    (!decoded.is_empty()).then_some(decoded)
}

fn git_status_details(path: &Path) -> (bool, Option<u32>) {
    let dirty = ProcessCommand::new("git")
        .arg("-C")
        .arg(path)
        .args(["status", "--porcelain"])
        .output()
        .map(|output| !output.stdout.is_empty())
        .unwrap_or(false);
    let unpushed = ProcessCommand::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-list", "--count", "@{u}..HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|value| value.trim().parse().ok());
    (dirty, unpushed)
}

fn config_options(options: &ConfigFileOptions) -> crate::profile::ResolveOptions {
    crate::profile::ResolveOptions {
        config_path: options.config.clone().map(Into::into),
        ..Default::default()
    }
}

fn dispatch_skill_install(args: &SkillInstallArgs) -> Result<()> {
    let agents = if args.all {
        crate::skills::SkillAgent::ALL.to_vec()
    } else {
        vec![args
            .agent
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("select --agent or --all"))?
            .parse::<crate::skills::SkillAgent>()?]
    };
    let home = skill_home_directory()?;
    let results = crate::skills::install(&home, &agents, args.force)?;
    let warnings: Vec<String> = crate::skills::legacy_directories(&home, &agents)
        .iter()
        .map(|path| {
            format!(
                "found the skill under its previous name {} at {}; delete that directory so agents do not load the skill twice",
                crate::skills::LEGACY_SKILL_NAME,
                path.display()
            )
        })
        .collect();
    if args.json {
        config_json_with_warnings("skills.install", serde_json::to_value(&results)?, warnings);
    } else {
        for result in results {
            println!(
                "{}: {:?} {}",
                result.agent.as_str(),
                result.status,
                result.destination.display()
            );
        }
        for warning in warnings {
            crate::output::stderr(
                &format!("warning: {warning}"),
                crate::output::Style::Warning,
            );
        }
    }
    Ok(())
}

fn skill_home_directory() -> Result<PathBuf> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = match env::var_os(variable) {
        Some(value) if value.is_empty() => bail!("{variable} must name an absolute home directory"),
        Some(value) => PathBuf::from(value),
        None => home_directory().ok_or_else(|| {
            anyhow::anyhow!("cannot determine the home directory for skill installation")
        })?,
    };
    if !home.is_absolute() {
        bail!(
            "skill installation requires an absolute home directory: {}",
            home.display()
        );
    }
    Ok(home)
}

fn config_path(options: &ConfigFileOptions) -> Result<std::path::PathBuf> {
    crate::profile::config_path(&config_options(options))?
        .ok_or_else(|| anyhow::anyhow!("no profile configuration path"))
}

fn config_json(command: &str, data: serde_json::Value) {
    config_json_with_warnings(command, data, Vec::new());
}

fn config_json_with_warnings(command: &str, data: serde_json::Value, warnings: Vec<String>) {
    println!(
        "{}",
        serde_json::json!({"schema_version": 2, "command": command, "success": true, "data": data, "warnings": warnings})
    );
}

fn launch_profile(
    metadata: &crate::model::WorkspaceMetadata,
) -> crate::integrations::LaunchProfile {
    crate::integrations::LaunchProfile {
        name: format!("LOCI: {}", metadata.name),
        starting_directory: PathBuf::from(&metadata.path),
        shell_executable: metadata.shell.clone().unwrap_or_else(default_shell),
        launch_command: metadata
            .effective_launch_command
            .clone()
            .or_else(|| metadata.launch_command.clone())
            .unwrap_or_default(),
        tab_title: String::new(),
        icon: metadata.icon.as_deref().unwrap_or("\u{e99a}").to_owned(),
        tab_color: metadata
            .tab_color
            .as_deref()
            .map(str::to_owned)
            .unwrap_or_else(|| stable_tab_color(&metadata.name)),
        suppress_app_title: !metadata.allow_app_title.unwrap_or(false),
    }
}

fn apply_profiles(metadata: &crate::model::WorkspaceMetadata) -> Vec<String> {
    if !metadata.vscode_profile {
        return Vec::new();
    }
    let mut warnings = Vec::new();
    let workspace = Path::new(&metadata.path);
    let _workspace_lock = match crate::locking::acquire(workspace) {
        Ok(lock) => lock,
        Err(error) => return vec![error.to_string()],
    };
    let metadata = match crate::store::read(workspace) {
        Ok(metadata) => metadata,
        Err(error) => {
            return vec![format!(
                "could not reload workspace metadata before updating profiles: {error}"
            )];
        }
    };
    if !metadata.vscode_profile {
        return warnings;
    }
    let profile = launch_profile(&metadata);
    #[cfg(windows)]
    {
        let path = env::var_os("LOCI_WINDOWS_TERMINAL_SETTINGS")
            .map(PathBuf::from)
            .or_else(|| {
                crate::integrations::windows_terminal::settings_candidates(None)
                    .into_iter()
                    .find(|candidate| candidate.is_file())
            });
        match path {
            Some(path) => match crate::integrations::windows_terminal::apply(&path, &profile) {
                Ok(result) => warnings.extend(result.warnings),
                Err(error) => warnings.push(error.to_string()),
            },
            None => warnings
                .push("Windows Terminal settings.json not found; skipping profile.".to_owned()),
        }
    }
    warnings.extend(
        crate::integrations::VsCodeIntegration::default()
            .apply(&profile)
            .warnings,
    );
    warnings
}

fn prepare_removal_settings(
    name: &str,
    workspace: &Path,
) -> Result<crate::integrations::SettingsRemovalPlan> {
    #[cfg(windows)]
    let paths = match env::var_os("LOCI_WINDOWS_TERMINAL_SETTINGS") {
        Some(path) => vec![PathBuf::from(path)],
        None => crate::integrations::windows_terminal::settings_candidates(None),
    };
    #[cfg(not(windows))]
    let paths = Vec::new();
    crate::integrations::SettingsRemovalPlan::prepare_external(workspace, name, &paths)
        .map_err(Into::into)
}

fn removal_branch_plan(
    summary: &crate::workspace::RemovalSummary,
    delete_local: bool,
    delete_remote: bool,
) -> Vec<crate::gitops::BranchCleanupOutcome> {
    summary
        .repositories
        .iter()
        .filter(|repo| repo.kind == "linked_worktree")
        .filter_map(|repo| {
            let source = repo.source.as_deref()?;
            let branch = repo.branch.as_deref()?;
            Some(match &repo.preserve_reason {
                Some(reason) => crate::gitops::preserved_workspace_branch(
                    source,
                    branch,
                    repo.base_ref.as_deref(),
                    delete_local,
                    delete_remote,
                    reason,
                ),
                None => crate::gitops::preview_workspace_branch(
                    source,
                    branch,
                    repo.base_ref.as_deref(),
                    delete_local,
                    delete_remote,
                ),
            })
        })
        .collect()
}

fn removal_plan_text(
    summary: &crate::workspace::RemovalSummary,
    settings: &[crate::integrations::SettingsRemovalChange],
    branches: &[crate::gitops::BranchCleanupOutcome],
    preview: bool,
) -> String {
    let mut lines = vec![format!(
        "{} workspace: {}",
        if preview { "Would remove" } else { "Remove" },
        summary.workspace.display()
    )];
    let linked: Vec<_> = summary
        .repositories
        .iter()
        .filter(|repo| repo.kind == "linked_worktree")
        .collect();
    lines.push(format!(
        "Repositories: {} ({} linked worktree(s))",
        summary.repositories.len(),
        linked.len()
    ));
    if !summary.dirty_worktrees.is_empty() {
        lines.push("Dirty repositories whose contents will be discarded:".into());
        lines.extend(
            summary
                .dirty_worktrees
                .iter()
                .map(|path| format!("  {}", path.display())),
        );
    }
    if !summary.user_content.is_empty() {
        lines.push("User or unverified workspace content that will be discarded:".into());
        lines.extend(
            summary
                .user_content
                .iter()
                .take(20)
                .map(|path| format!("  {}", path.display())),
        );
        if summary.user_content.len() > 20 {
            lines.push(format!(
                "  ... and {} more",
                summary.user_content.len() - 20
            ));
        }
    }
    if !linked.is_empty() {
        lines.push("Linked worktrees to unregister:".into());
        lines.extend(
            linked
                .iter()
                .map(|repo| format!("  {}", repo.path.display())),
        );
    }
    if !settings.is_empty() {
        lines.push("External settings changes:".into());
        lines.extend(
            settings
                .iter()
                .map(|change| format!("  {}: {}", change.action, change.path.display())),
        );
    }
    if !branches.is_empty() {
        lines.push("Branch cleanup:".into());
        for branch in branches {
            lines.push(format!(
                "  {} [{}]: local={}, remote={}",
                branch.branch,
                branch.repository.display(),
                branch.local.status,
                branch.remote.status
            ));
            for reason in [
                branch.local.reason.as_deref(),
                branch.remote.reason.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                lines.push(format!("    {reason}"));
            }
        }
    }
    lines.push("The entire workspace directory will be permanently deleted.".into());
    if preview {
        lines.push("Dry run only; no changes were made.".into());
    }
    lines.join("\n")
}

fn render_removal_result(
    json: bool,
    removed: bool,
    status: &str,
    summary: &crate::workspace::RemovalSummary,
    settings: &[crate::integrations::SettingsRemovalChange],
    branches: &[crate::gitops::BranchCleanupOutcome],
    warnings: &[String],
) {
    let linked_worktrees: Vec<_> = summary
        .repositories
        .iter()
        .filter(|repo| repo.kind == "linked_worktree")
        .map(|repo| repo.path.clone())
        .collect();
    if json {
        config_json_with_warnings(
            "remove",
            serde_json::json!({
                "removed": removed,
                "status": status,
                "workspace": summary.workspace,
                "repositories": summary.repositories,
                "dirty_worktrees": summary.dirty_worktrees,
                "user_content": summary.user_content,
                "linked_worktrees": linked_worktrees,
                "settings": settings,
                "branches": branches,
            }),
            warnings.to_vec(),
        );
    } else {
        crate::output::stdout(
            match status {
                "removed" => "Removed",
                "preview" => "Removal preview",
                _ => "Not found",
            },
            if status == "removed" {
                crate::output::Style::Success
            } else {
                crate::output::Style::Phase
            },
        );
        if status == "preview" {
            println!("{}", removal_plan_text(summary, settings, branches, true));
        } else {
            println!("Workspace: {}", summary.workspace.display());
            if !linked_worktrees.is_empty() {
                println!("Unregistered linked worktrees:");
                for path in &linked_worktrees {
                    println!("  {}", path.display());
                }
            }
            if !settings.is_empty() {
                println!("Cleaned external settings:");
                for change in settings {
                    println!("  {}: {}", change.action, change.path.display());
                }
            }
            if !branches.is_empty() {
                println!("Branch cleanup:");
                for branch in branches {
                    println!(
                        "  {} [{}]: local={}, remote={}",
                        branch.branch,
                        branch.repository.display(),
                        branch.local.status,
                        branch.remote.status
                    );
                }
            }
        }
        for warning in warnings {
            crate::output::stderr(
                &format!("warning: {warning}"),
                crate::output::Style::Warning,
            );
        }
    }
}

fn confirm_removal(
    dirty: &[PathBuf],
    user_content: &[PathBuf],
    force: bool,
    interactive: bool,
    confirm: impl FnOnce(&str) -> Result<bool>,
) -> Result<(bool, Vec<String>)> {
    if dirty.is_empty() && user_content.is_empty() {
        return Ok((force, Vec::new()));
    }
    let mut warnings = Vec::new();
    if !dirty.is_empty() {
        warnings.push(format!(
            "Uncommitted changes, untracked or ignored files will be permanently discarded in:\n{}",
            dirty
                .iter()
                .map(|path| format!("  {}", path.display()))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    if !user_content.is_empty() {
        let paths = user_content
            .iter()
            .take(20)
            .map(|path| format!("  {}", path.display()))
            .collect::<Vec<_>>()
            .join("\n");
        let more = if user_content.len() > 20 {
            format!("\n  ... and {} more", user_content.len() - 20)
        } else {
            String::new()
        };
        warnings.push(format!(
            "User or unverified workspace content will be permanently discarded:\n{paths}{more}"
        ));
    }
    let warning = warnings.join("\n");
    if !force {
        if !interactive {
            return Err(if dirty.is_empty() {
                RemovalConfirmationError::UserContent(warning)
            } else {
                RemovalConfirmationError::Required(warning)
            }
            .into());
        }
        if !confirm(&format!(
            "WARNING: {warning}\nContinue with workspace removal?"
        ))? {
            return Err(RemovalConfirmationError::Cancelled.into());
        }
    }
    Ok((true, warnings))
}

fn default_shell() -> String {
    #[cfg(windows)]
    {
        "pwsh".to_owned()
    }
    #[cfg(not(windows))]
    {
        env::var("SHELL").unwrap_or_else(|_| "bash".to_owned())
    }
}

fn stable_tab_color(name: &str) -> String {
    const COLORS: [&str; 8] = [
        "#f44336", "#ff9800", "#ffc107", "#4caf50", "#00bcd4", "#2196f3", "#9c27b0", "#e91e63",
    ];
    let digest = crate::integrations::stable_guid(&format!("LociColor:{name}"));
    let index = digest.bytes().fold(0usize, |sum, byte| sum + byte as usize) % COLORS.len();
    COLORS[index].to_owned()
}

fn prompt_text(label: &str, default: &str) -> Result<String> {
    print!("{label} [{default}]: ");
    io::stdout().flush()?;
    let mut value = String::new();
    io::stdin().read_line(&mut value)?;
    let value = value.trim();
    Ok(if value.is_empty() {
        default.to_owned()
    } else {
        value.to_owned()
    })
}

fn prompt_optional(label: &str) -> Result<Option<String>> {
    let value = prompt_text(label, "")?;
    Ok((!value.is_empty()).then_some(value))
}

fn prompt_bool(label: &str, default: bool) -> Result<bool> {
    let suffix = if default { "Y/n" } else { "y/N" };
    print!("{label} [{suffix}]: ");
    io::stdout().flush()?;
    let mut value = String::new();
    io::stdin().read_line(&mut value)?;
    match value.trim().to_ascii_lowercase().as_str() {
        "" => Ok(default),
        "y" | "yes" => Ok(true),
        "n" | "no" => Ok(false),
        _ => bail!("please answer yes or no"),
    }
}

fn prompt_list(label: &str) -> Result<Option<Vec<String>>> {
    let value = prompt_text(label, "")?;
    let values = value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    Ok((!values.is_empty()).then_some(values))
}

fn prompt_profile_fields() -> Result<crate::profile::Profile> {
    Ok(crate::profile::Profile {
        active_repos: prompt_list("Active repositories (comma-separated)")?,
        helper_repos: prompt_list("Helper repositories (comma-separated)")?,
        branch: prompt_optional("Branch")?,
        shell: prompt_optional("Shell")?,
        agent: prompt_optional("Agent (copilot, claude, or codex)")?,
        yolo: Some(prompt_bool("Enable YOLO mode", false)?),
        persist_agent_session: Some(prompt_bool("Persist agent sessions", false)?),
        neovim: Some(prompt_bool("Use Neovim layout", false)?),
        ..Default::default()
    })
}

fn guided_profile_document() -> Result<crate::profile::ProfileDocument> {
    println!("Initialize a LOCI creation profile.");
    println!("Press Enter to accept defaults; leave optional values empty to skip them.");
    let name = prompt_text("Default profile name", "default")?;
    let profile = prompt_profile_fields()?;
    let mut document = crate::profile::empty_document();
    document.default_profile = Some(name.clone());
    document.profiles.clear();
    document.profiles.insert(name, profile);
    Ok(document)
}

fn dispatch_config(args: &ConfigArgs) -> Result<()> {
    match &args.command {
        ConfigCommand::Path(options) => {
            let path = config_path(options)?;
            if options.json {
                config_json("config.path", serde_json::json!({"path": path}));
            } else {
                println!("{}", path.display());
            }
        }
        ConfigCommand::Init(options) => {
            let path = config_path(options)?;
            if path.exists() && !options.force {
                bail!(
                    "configuration already exists: {} (use --force to replace it)",
                    path.display()
                );
            }
            let document =
                if options.json || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                    crate::profile::empty_document()
                } else {
                    guided_profile_document()?
                };
            crate::profile::write_atomic(&path, &document)?;
            if options.json {
                config_json(
                    "config.init",
                    serde_json::json!({"path": path, "document": document}),
                );
            } else {
                println!("{}", path.display());
            }
        }
        ConfigCommand::Add(args) => {
            let path = config_path(&args.options)?;
            let mut document = if path.exists() {
                crate::profile::load(&path)?
            } else {
                let mut document = crate::profile::empty_document();
                document.profiles.clear();
                document.default_profile = None;
                document
            };

            let interactive =
                !args.options.json && io::stdin().is_terminal() && io::stdout().is_terminal();
            let name = match &args.name {
                Some(name) => name.clone(),
                None if interactive => prompt_text("New profile name", "default")?,
                None => bail!("profile name is required (pass NAME or run interactively)"),
            };
            if name.is_empty() {
                bail!("profile name must not be empty");
            }
            if document.profiles.contains_key(&name) && !args.options.force {
                bail!(
                    "profile '{name}' already exists in {} (use --force to replace it)",
                    path.display()
                );
            }

            let profile = if interactive {
                println!("Add a LOCI creation profile.");
                println!(
                    "Press Enter to accept defaults; leave optional values empty to skip them."
                );
                prompt_profile_fields()?
            } else {
                crate::profile::Profile::default()
            };

            document.profiles.insert(name.clone(), profile);
            if args.set_default || document.default_profile.is_none() {
                document.default_profile = Some(name.clone());
            }

            crate::profile::write_atomic(&path, &document)?;
            if args.options.json {
                config_json(
                    "config.add",
                    serde_json::json!({"path": path, "name": name, "document": document}),
                );
            } else {
                println!("{}", path.display());
            }
        }
        ConfigCommand::Show(options)
        | ConfigCommand::Validate(options)
        | ConfigCommand::List(options) => {
            let path = config_path(options)?;
            let document = crate::profile::load(&path)?;
            match &args.command {
                ConfigCommand::Show(_) => {
                    if options.json {
                        config_json(
                            "config.show",
                            serde_json::json!({"path": path, "document": document}),
                        );
                    } else {
                        println!("{}", serde_json::to_string_pretty(&document)?);
                    }
                }
                ConfigCommand::Validate(_) => {
                    if options.json {
                        config_json(
                            "config.validate",
                            serde_json::json!({"valid": true, "path": path}),
                        );
                    } else {
                        println!("Valid: {}", path.display());
                    }
                }
                ConfigCommand::List(_) => {
                    if options.json {
                        config_json(
                            "config.list",
                            serde_json::json!({"path": path, "default_profile": document.default_profile, "profiles": document.profiles.keys().collect::<Vec<_>>() }),
                        );
                    } else {
                        for name in document.profiles.keys() {
                            if document.default_profile.as_deref() == Some(name) {
                                println!("{name}\t(default)");
                            } else {
                                println!("{name}");
                            }
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        ConfigCommand::Set(options) => {
            let path = config_path(&options.options)?;
            let mut document = crate::profile::load(&path)?;
            set_config_value(&mut document, &options.key, &options.value)?;
            crate::profile::write_atomic(&path, &document)?;
            if options.options.json {
                config_json(
                    "config.set",
                    serde_json::json!({"path": path, "document": document}),
                );
            } else {
                println!("{}", path.display());
            }
        }
        ConfigCommand::Reset(options) => {
            let path = config_path(options)?;
            if !options.force {
                bail!("config reset requires --force; it never removes workspaces");
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            if options.json {
                config_json(
                    "config.reset",
                    serde_json::json!({"path": path, "removed": true}),
                );
            } else {
                println!("{}", path.display());
            }
        }
    }
    Ok(())
}

fn set_config_value(
    document: &mut crate::profile::ProfileDocument,
    key: &str,
    raw: &str,
) -> Result<()> {
    let value =
        serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()));
    if key == "default_profile" {
        document.default_profile = Some(
            value
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("default_profile must be a non-empty string"))?
                .to_owned(),
        );
    } else {
        let parts: Vec<_> = key.split('.').collect();
        if parts.len() != 3 || parts[0] != "profiles" || parts[1].is_empty() {
            bail!("KEY must be default_profile or profiles.NAME.FIELD");
        }
        let profile = document
            .profiles
            .get_mut(parts[1])
            .ok_or_else(|| anyhow::anyhow!("profile {:?} was not found", parts[1]))?;
        let mut object = serde_json::to_value(&*profile)?;
        object
            .as_object_mut()
            .unwrap()
            .insert(parts[2].to_owned(), value);
        *profile = serde_json::from_value(object)
            .map_err(|error| anyhow::anyhow!("invalid value for {key}: {error}"))?;
    }
    crate::profile::validate(document)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_profile_defaults_to_robot_and_respects_custom_icon() {
        let mut metadata = crate::model::WorkspaceMetadata::default();
        assert_eq!(launch_profile(&metadata).icon, "\u{e99a}");

        metadata.icon = Some("custom.ico".into());
        assert_eq!(launch_profile(&metadata).icon, "custom.ico");
    }

    #[test]
    fn dirty_removal_requires_explicit_confirmation_and_defaults_to_cancellation() {
        let dirty = vec![
            PathBuf::from("work/demo/app"),
            PathBuf::from("work/demo/docs"),
        ];
        let error = confirm_removal(&dirty, &[], false, true, |message| {
            assert!(message.contains("permanently discarded"));
            for path in &dirty {
                assert!(message.contains(&path.display().to_string()));
            }
            Ok(false)
        })
        .unwrap_err();
        assert_eq!(exit_code(&error), 8);
        assert_eq!(error_code(&error), "cancelled");
        let (force, warnings) = confirm_removal(&dirty, &[], false, true, |_| Ok(true)).unwrap();
        assert!(force);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn noninteractive_dirty_removal_requires_force_and_clean_removal_never_prompts() {
        let dirty = vec![PathBuf::from("app")];
        let error =
            confirm_removal(&dirty, &[], false, false, |_| panic!("must not prompt")).unwrap_err();
        assert_eq!(exit_code(&error), 2);
        assert_eq!(error_code(&error), "dirty_worktree");
        assert!(error.to_string().contains("--force"));
        let (force, warnings) =
            confirm_removal(&dirty, &[], true, false, |_| panic!("must not prompt")).unwrap();
        assert!(force);
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            confirm_removal(&[], &[], false, true, |_| panic!("must not prompt")).unwrap(),
            (false, vec![])
        );
    }

    #[test]
    fn removal_confirms_dirty_and_user_content_together() {
        let dirty = vec![PathBuf::from("repo")];
        let content = vec![PathBuf::from("scripts/deploy")];
        let error = confirm_removal(&[], &content, false, false, |_| panic!("must not prompt"))
            .unwrap_err();
        assert_eq!(error_code(&error), "user_content");
        assert_eq!(exit_code(&error), 2);
        assert!(error.to_string().contains("scripts"));

        let (force, warnings) = confirm_removal(&dirty, &content, false, true, |message| {
            assert!(message.contains("repo"));
            assert!(message.contains("scripts"));
            Ok(true)
        })
        .unwrap();
        assert!(force);
        assert_eq!(warnings.len(), 2);
        let error = confirm_removal(&dirty, &content, false, false, |_| {
            panic!("must not prompt")
        })
        .unwrap_err();
        assert_eq!(error_code(&error), "dirty_worktree");
    }

    #[test]
    fn removal_workspace_path_errors_include_remove_context() {
        let error = removal_workspace_path("bad/name", Path::new("work")).unwrap_err();
        assert_eq!(exit_code(&error), 2);
        assert_eq!(error_code(&error), "invalid_workspace_name");
        assert!(format!("{error:#}").contains("could not remove workspace"));
    }

    #[cfg(unix)]
    #[test]
    fn removal_workspace_path_resolution_errors_include_work_root_context() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};

        let root = PathBuf::from(OsString::from_vec(b"bad\0root".to_vec()));
        let error = removal_workspace_path("demo", &root).unwrap_err();
        let message = format!("{error:#}");
        assert_eq!(exit_code(&error), 2);
        assert_eq!(error_code(&error), "invalid_arguments");
        assert!(message.contains("could not remove workspace"));
        assert!(message.contains("cannot resolve workspace path under"));
    }

    #[test]
    fn skill_errors_preserve_operational_and_partial_rollback_status() {
        use crate::skills::{RollbackFailure, SkillError};
        let path = PathBuf::from("SKILL.md");
        for (error, code, status) in [
            (SkillError::Conflict(path.clone()), "skill_conflict", 2),
            (SkillError::UnsafePath(path.clone()), "unsafe_skill_path", 6),
            (
                SkillError::Io {
                    operation: "write skill",
                    path: path.clone(),
                    source: io::Error::new(io::ErrorKind::PermissionDenied, "test"),
                },
                "skill_install_failed",
                6,
            ),
            (
                SkillError::Rollback {
                    cause: Box::new(SkillError::Conflict(path.clone())),
                    failures: vec![RollbackFailure {
                        destination: path,
                        message: "test".into(),
                    }],
                },
                "partial_cleanup",
                7,
            ),
        ] {
            let error = Error::new(error).context("skill installation");
            assert_eq!(error_code(&error), code);
            assert_eq!(exit_code(&error), status);
        }
    }
    use clap::Parser;

    #[test]
    fn completion_generation_is_independent_and_covers_nested_commands() {
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
            let output = generate_completion(shell);
            assert!(!output.is_empty());
            assert!(output.contains("config"));
            assert!(output.contains("open"));
            assert!(output.contains("reset"));
            assert!(!output.contains("session-launch"), "{shell:?}");
        }
    }

    #[test]
    fn open_parses_all_supported_terminal_values() {
        for value in [
            "auto",
            "windows-terminal",
            "terminal-app",
            "xdg-terminal-exec",
            "x-terminal-emulator",
            "gnome-terminal",
            "konsole",
            "xfce4-terminal",
            "xterm",
        ] {
            let cli = Cli::try_parse_from([
                "loci",
                "open",
                "demo",
                "--terminal",
                value,
                "--work-root",
                "work",
                "--code-root",
                "code",
                "--no-neovim",
                "--json",
            ])
            .unwrap();
            assert!(matches!(
                cli.command,
                Some(Command::Open(OpenArgs {
                    name,
                    no_neovim: true,
                    json: true,
                    ..
                })) if name == "demo"
            ));
        }
        assert!(Cli::try_parse_from(["loci", "open", "demo", "--terminal", "kitty"]).is_err());
        let cli = Cli::try_parse_from(["loci", "open", "demo", "--new-window"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Open(OpenArgs {
                new_window: true,
                terminal: None,
                ..
            }))
        ));
    }

    #[test]
    fn current_terminal_commands_follow_platform_shell_conventions() {
        let metadata = crate::model::WorkspaceMetadata {
            shell: Some("pwsh.exe".into()),
            ..Default::default()
        };
        let windows = build_current_terminal_command(
            crate::integrations::LaunchPlatform::Windows,
            &metadata,
            Some("copilot --resume test"),
            None,
        )
        .unwrap();
        assert_eq!(windows.program, "pwsh.exe");
        assert_eq!(
            windows.arguments,
            ["-Command", "copilot --resume test"].map(OsString::from)
        );

        let linux = build_current_terminal_command(
            crate::integrations::LaunchPlatform::Linux,
            &metadata,
            Some("copilot --resume test"),
            Some(OsString::from("/bin/fish")),
        )
        .unwrap();
        assert_eq!(linux.program, "/bin/sh");
        assert_eq!(
            linux.arguments,
            ["-c", "copilot --resume test"].map(OsString::from)
        );

        let interactive = build_current_terminal_command(
            crate::integrations::LaunchPlatform::Macos,
            &metadata,
            None,
            Some(OsString::from("/bin/fish")),
        )
        .unwrap();
        assert_eq!(interactive.program, "/bin/fish");
        assert!(interactive.arguments.is_empty());
    }

    fn help_sections(help: &str) -> Vec<(&str, Vec<&str>)> {
        let mut sections: Vec<(&str, Vec<&str>)> = Vec::new();
        for line in help.lines() {
            if !line.starts_with(char::is_whitespace) {
                if let Some(heading) = line.strip_suffix(':') {
                    sections.push((heading, Vec::new()));
                }
            } else if line.trim_start().starts_with('-') {
                if let Some((_, option)) = line.split_once("--") {
                    let (_, options) = sections.last_mut().expect("option has a heading");
                    options.push(option.split_whitespace().next().unwrap());
                }
            }
        }
        sections
    }

    #[test]
    fn help_sections_are_ordered_and_options_alphabetical_for_every_command() {
        fn check(mut command: clap::Command, path: &str) {
            command.build();
            let children = command.get_subcommands().cloned().collect::<Vec<_>>();
            for (short, help) in [
                (true, command.render_help().to_string()),
                (false, command.render_long_help().to_string()),
            ] {
                let sections = help_sections(&help);
                let order = [
                    "Options",
                    "Workspace",
                    "Repositories",
                    "Profiles",
                    "Git",
                    "Agent",
                    "Integrations",
                    "Configuration",
                    "Output",
                ];
                let section_order = sections
                    .iter()
                    .filter(|(_, options)| !options.is_empty())
                    .map(|(heading, _)| {
                        order
                            .iter()
                            .position(|known| known == heading)
                            .unwrap_or_else(|| panic!("unexpected heading {heading} for {path}"))
                    })
                    .collect::<Vec<_>>();
                assert!(
                    section_order.windows(2).all(|pair| pair[0] < pair[1]),
                    "sections are not ordered for {path}: {help}"
                );
                for (heading, options) in &sections {
                    assert!(
                        options.windows(2).all(|pair| pair[0] <= pair[1]),
                        "options are not alphabetical in {heading} for {path}: {options:?}"
                    );
                }
                let documented = sections
                    .iter()
                    .flat_map(|(_, options)| options)
                    .copied()
                    .collect::<Vec<_>>();
                for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
                    if let Some(long) = arg.get_long() {
                        assert_eq!(
                            documented.contains(&long),
                            !short || !arg.is_hide_short_help_set(),
                            "incorrect visibility for --{long} in {path}: {help}"
                        );
                    }
                }
            }
            for child in children {
                let child_path = format!("{path} {}", child.get_name());
                check(child, &child_path);
            }
        }
        check(Cli::command(), "loci");
    }

    #[test]
    fn help_groups_common_options_by_purpose() {
        for (path, expected) in [
            (
                vec!["new"],
                vec![
                    ("Workspace", "work-root"),
                    ("Repositories", "active-repo"),
                    ("Repositories", "helper-mode"),
                    ("Profiles", "profile"),
                    ("Git", "fetch"),
                    ("Agent", "model"),
                    ("Integrations", "open"),
                    ("Integrations", "neovim"),
                    ("Output", "quiet"),
                ],
            ),
            (
                vec!["update"],
                vec![
                    ("Workspace", "force"),
                    ("Repositories", "add-helper-repo"),
                    ("Git", "delete-branch"),
                    ("Agent", "persist-agent-session"),
                    ("Integrations", "agents-file"),
                    ("Output", "json"),
                ],
            ),
            (
                vec!["remove"],
                vec![
                    ("Workspace", "dry-run"),
                    ("Workspace", "force"),
                    ("Git", "no-delete-branch"),
                    ("Output", "quiet"),
                ],
            ),
            (
                vec!["open"],
                vec![
                    ("Workspace", "code-root"),
                    ("Integrations", "terminal"),
                    ("Output", "json"),
                ],
            ),
            (
                vec!["get"],
                vec![("Workspace", "orphaned"), ("Output", "detailed")],
            ),
            (
                vec!["config", "add"],
                vec![
                    ("Configuration", "config"),
                    ("Configuration", "set-default"),
                    ("Configuration", "force"),
                    ("Output", "json"),
                ],
            ),
            (
                vec!["skills", "install"],
                vec![
                    ("Agent", "agent"),
                    ("Agent", "all"),
                    ("Configuration", "force"),
                    ("Output", "json"),
                ],
            ),
        ] {
            let mut command = Cli::command();
            for name in &path {
                command = command.find_subcommand(name).unwrap().clone();
            }
            let help = command.render_help().to_string();
            let sections = help_sections(&help);
            for (heading, option) in expected {
                assert!(
                    sections
                        .iter()
                        .any(|(name, options)| *name == heading && options.contains(&option)),
                    "--{option} missing from {heading} in {path:?}: {help}"
                );
            }
        }
    }

    #[test]
    fn specialist_options_remain_in_full_help_parsing_and_completions() {
        let specialist = [
            ("agent-session-id", Some("fixture-id")),
            ("agent-session-name", Some("fixture-name")),
            ("start-command-template", Some("copilot")),
            ("resume-command-template", Some("copilot --resume")),
            ("neovim-layout-script", Some("layout.lua")),
            ("icon", Some("fixture.ico")),
            ("tab-color", Some("#123456")),
            ("allow-app-title", None),
            ("no-allow-app-title", None),
        ];
        for name in ["new", "update"] {
            let help = |flag| {
                let error = Cli::try_parse_from(["loci", name, flag]).unwrap_err();
                assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
                error.to_string()
            };
            let short = help("-h");
            let long = help("--help");
            assert!(short.contains("Use --help to show all options"));
            assert!(!long.contains("Use --help to show all options"));
            let short_sections = help_sections(&short);
            let long_sections = help_sections(&long);
            for (option, value) in specialist {
                assert!(
                    !short_sections
                        .iter()
                        .any(|(_, options)| options.contains(&option)),
                    "--{option} should be advanced: {short}"
                );
                assert!(
                    long_sections
                        .iter()
                        .any(|(_, options)| options.contains(&option)),
                    "--{option} missing from full help: {long}"
                );
                let flag = format!("--{option}");
                let mut args = vec![
                    "loci",
                    name,
                    "demo",
                    "--persist-agent-session",
                    "--neovim",
                    "--launch-command",
                    "copilot",
                    flag.as_str(),
                ];
                args.extend(value);
                assert!(
                    Cli::try_parse_from(args).is_ok(),
                    "--{option} must still parse"
                );
            }
        }
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
            let completion = generate_completion(shell);
            for (option, _) in specialist {
                assert!(
                    completion.contains(option),
                    "--{option} missing from {shell:?}"
                );
            }
        }
    }

    #[test]
    fn new_help_explains_common_options() {
        let help = Cli::try_parse_from(["loci", "new", "-h"])
            .unwrap_err()
            .to_string();
        for description in [
            "Parent directory for workspaces",
            "Root for resolving relative repository paths",
            "Add an active repository",
            "Add a reference-only helper repository",
            "Ignore creation profile defaults",
            "Select the Git base for new worktrees",
            "Skip fetching repository updates",
            "Enable persistent agent sessions",
            "Disable terminal and editor profile integration",
        ] {
            assert!(help.contains(description), "missing {description}: {help}");
        }
    }

    #[test]
    fn internal_session_command_is_parseable_but_hidden() {
        assert!(Cli::try_parse_from([
            "loci",
            "session-launch",
            "--marker-b64",
            "eA==",
            "--identity",
            "test",
            "--start-b64",
            "eA==",
            "--resume-b64",
            "eA==",
        ])
        .is_ok());
        assert!(!Cli::command()
            .render_long_help()
            .to_string()
            .contains("session-launch"));
    }

    #[test]
    fn json_parse_diagnostics_respect_option_values_and_end_of_options() {
        let context = |args: &[&str]| {
            parse_diagnostic_context(
                &args
                    .iter()
                    .map(std::ffi::OsString::from)
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            context(&["lc", "new", "demo", "--agent", "config", "--json"]),
            (true, "new".into())
        );
        assert!(!context(&["lc", "new", "demo", "--launch-command=--json"]).0);
        assert!(!context(&["lc", "new", "--", "--json"]).0);
        assert!(context(&["lc", "new", "demo", "--helper-mode", "--json"]).0);
        assert_eq!(
            context(&[
                "lc",
                "config",
                "set",
                "profiles.default.agent",
                "bad",
                "--json"
            ]),
            (true, "config.set".into())
        );
    }

    #[test]
    fn creation_boolean_overrides_keep_omission_distinct_from_false() {
        let parse = |extra: &[&str]| {
            let args = ["loci", "new", "demo"]
                .into_iter()
                .chain(extra.iter().copied());
            let cli = Cli::try_parse_from(args).unwrap();
            let Some(Command::New(args)) = cli.command else {
                panic!("expected new");
            };
            creation_overrides(&args)
        };
        let omitted = parse(&[]);
        assert!(omitted.yolo.is_none());
        assert!(omitted.fetch.is_none());
        assert!(omitted.terminal_profile.is_none());
        let explicit = parse(&[
            "--no-yolo",
            "--no-fetch",
            "--no-terminal-profile",
            "--no-open",
            "--model",
            "chosen-model",
            "--active-repo",
            "app",
        ]);
        let base = crate::profile::Profile {
            yolo: Some(true),
            fetch: Some(true),
            terminal_profile: Some(true),
            open_workspace: Some(true),
            model: Some("default-model".into()),
            active_repos: Some(vec!["APP".into(), "tools".into()]),
            ..Default::default()
        };
        let merged = crate::profile::merge(Some(&base), &explicit);
        assert_eq!(merged.yolo, Some(false));
        assert_eq!(merged.fetch, Some(false));
        assert_eq!(merged.terminal_profile, Some(false));
        assert_eq!(merged.open_workspace, Some(false));
        assert_eq!(merged.model.as_deref(), Some("chosen-model"));
        assert_eq!(merged.active_repos.unwrap(), vec!["APP", "tools"]);
    }

    #[test]
    fn incomplete_recovery_has_a_distinct_exit_code() {
        let error: Error =
            crate::workspace::WorkspaceError::PartialCleanup("backup retained for recovery".into())
                .into();
        assert_eq!(exit_code(&error), 7);
        assert_eq!(error_code(&error), "partial_cleanup");
    }

    #[test]
    fn cli_parses_command_and_option_surface() {
        let cli = Cli::try_parse_from(["loci", "config", "reset", "--force", "--json"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Config(ConfigArgs {
                command: ConfigCommand::Reset(ConfigFileOptions {
                    force: true,
                    json: true,
                    ..
                })
            }))
        ));

        assert!(Cli::try_parse_from([
            "loci",
            "config",
            "set",
            "profiles.default.agent",
            "copilot",
            "--force"
        ])
        .is_ok());

        let cli = Cli::try_parse_from(["loci", "config", "add", "docs", "--set-default", "--json"])
            .unwrap();
        let Some(Command::Config(ConfigArgs {
            command: ConfigCommand::Add(add),
        })) = cli.command
        else {
            panic!("expected config add command");
        };
        assert_eq!(add.name.as_deref(), Some("docs"));
        assert!(add.set_default);
        assert!(add.options.json);
    }

    #[test]
    fn update_rejects_conflicting_boolean_forms() {
        let cli =
            Cli::try_parse_from(["loci", "update", "demo", "--agency", "--no-agency"]).unwrap();
        let Some(Command::Update(args)) = cli.command else {
            panic!("expected update command");
        };
        assert!(validate_boolean_overrides(&args.options).is_err());
    }

    #[test]
    fn repository_roles_are_case_insensitive() {
        assert!(validate_repository_roles(&["Api".into()], &["api".into()]).is_err());
        assert!(validate_repository_roles(&["Api".into()], &["tools".into()]).is_ok());
    }

    #[test]
    fn detailed_metadata_adds_repository_details() {
        let metadata = crate::model::WorkspaceMetadata {
            name: "demo".into(),
            path: "work/demo".into(),
            branch: "demo".into(),
            active_repos: vec!["app".into()],
            helper_repos: vec!["docs".into()],
            ..Default::default()
        };
        let value = detailed_metadata(metadata).unwrap();
        assert_eq!(value["repositories"][0]["role"], "active");
        assert_eq!(value["repositories"][1]["role"], "helper");
    }

    #[test]
    fn table_renderer_aligns_columns_and_sanitizes_values() {
        let table = render_table(
            &["Name", "Value"],
            &[
                vec!["short".into(), "one\nline".into()],
                vec!["longer".into(), String::new()],
            ],
        );
        assert_eq!(
            table,
            "Name   | Value\n-------+---------\nshort  | one line\nlonger | -"
        );
    }

    #[test]
    fn inventory_table_uses_human_readable_workspace_columns() {
        let metadata = crate::model::WorkspaceMetadata {
            name: "demo".into(),
            path: "work/demo".into(),
            branch: "feature/demo".into(),
            active_repos: vec!["app".into(), "api".into()],
            helper_repos: vec!["docs".into()],
            agent: Some("copilot".into()),
            updated_at: Some("2026-09-14T00:00:00Z".into()),
            ..Default::default()
        };
        let table = workspace_inventory_table(&[metadata]);
        assert!(table.starts_with(
            "Name | Branch       | Active | Helpers | Agent   | Updated              | Path"
        ));
        assert!(table.contains(
            "demo | feature/demo | 2      | 1       | copilot | 2026-09-14T00:00:00Z | work/demo"
        ));
    }

    #[test]
    fn named_workspace_details_use_sections_instead_of_json() {
        let metadata = crate::model::WorkspaceMetadata {
            name: "demo".into(),
            path: "work/demo".into(),
            branch: "demo".into(),
            active_repos: vec!["app".into()],
            agent: Some("copilot".into()),
            ..Default::default()
        };
        let output = render_workspace_details(&metadata, false).unwrap();
        assert!(output.contains("Workspace\nField"));
        assert!(output.contains("Repositories\nRole"));
        assert!(output.contains("Agent and launch\nField"));
        assert!(output.contains("Integrations\nField"));
        assert!(!output.contains('{'));
    }
}
