use std::io::{self, IsTerminal};

#[derive(Clone, Copy)]
pub(crate) enum Style {
    Phase,
    Activity,
    Success,
    Warning,
    Error,
}

pub(crate) fn color_choice(terminal: bool) -> anstream::ColorChoice {
    choose_color(
        terminal,
        std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()),
    )
}

fn choose_color(terminal: bool, no_color: bool) -> anstream::ColorChoice {
    if !terminal || no_color {
        anstream::ColorChoice::Never
    } else {
        anstream::ColorChoice::Auto
    }
}

pub(crate) fn styled(text: &str, style: Style) -> String {
    let code = match style {
        Style::Phase => "36",
        Style::Activity => "2",
        Style::Success => "32",
        Style::Warning => "33",
        Style::Error => "31",
    };
    format!("\x1b[{code}m{text}\x1b[0m")
}

pub(crate) fn stdout(text: &str, style: Style) {
    use std::io::Write;
    let mut stream =
        anstream::AutoStream::new(io::stdout(), color_choice(io::stdout().is_terminal()));
    writeln!(stream, "{}", styled(text, style)).expect("failed printing to stdout");
}

pub(crate) fn stderr(text: &str, style: Style) {
    use std::io::Write;
    let mut stream =
        anstream::AutoStream::new(io::stderr(), color_choice(io::stderr().is_terminal()));
    writeln!(stream, "{}", styled(text, style)).expect("failed printing to stderr");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_color_overrides_terminal_detection() {
        assert_eq!(choose_color(true, true), anstream::ColorChoice::Never);
        assert_eq!(choose_color(false, false), anstream::ColorChoice::Never);
        assert_eq!(choose_color(true, false), anstream::ColorChoice::Auto);
    }

    #[test]
    fn redirected_output_strips_all_styles_and_preserves_text() {
        use std::io::Write;
        assert_eq!(color_choice(false), anstream::ColorChoice::Never);
        let mut stream = anstream::AutoStream::new(Vec::new(), anstream::ColorChoice::Never);
        for style in [
            Style::Phase,
            Style::Activity,
            Style::Success,
            Style::Warning,
            Style::Error,
        ] {
            writeln!(stream, "{}", styled("message", style)).unwrap();
        }
        assert_eq!(
            String::from_utf8(stream.into_inner()).unwrap(),
            "message\n".repeat(5)
        );
    }
}
