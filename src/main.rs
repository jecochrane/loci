use clap::Parser;
use loci::cli;

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    let command = match cli::Cli::try_parse_from(&args) {
        Ok(command) => command,
        Err(error) => {
            if !error.use_stderr() {
                error.exit();
            }
            if cli::render_parse_error(&args, &error) {
                std::process::exit(error.exit_code());
            }
            error.exit();
        }
    };
    if let Err(error) = cli::dispatch(&command) {
        let code = cli::render_error(&command, &error);
        std::process::exit(code);
    }
}

#[cfg(test)]
mod tests {
    use super::cli::{Cli, Command};
    use clap::Parser;

    #[test]
    fn cli_parses_version_and_help_flags() {
        assert_eq!(
            Cli::try_parse_from(["loci", "--version"])
                .unwrap_err()
                .kind(),
            clap::error::ErrorKind::DisplayVersion
        );
        assert_eq!(
            Cli::try_parse_from(["loci", "--help"]).unwrap_err().kind(),
            clap::error::ErrorKind::DisplayHelp
        );
    }

    #[test]
    fn lifecycle_commands_are_represented_without_claiming_implementation() {
        let parsed = Cli::try_parse_from(["loci", "new", "demo"]).unwrap();
        assert!(matches!(
            parsed.command,
            Some(Command::New(args)) if args.name == "demo"
        ));
    }
}
