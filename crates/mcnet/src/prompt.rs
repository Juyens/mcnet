//! Questions in the terminal before destructive changes.

use std::io::{BufRead, IsTerminal, Write};

use mcnet_core::ops::{Answer, Confirm, Prompt};

use crate::cli::GlobalOptions;

/// Asks on stderr and reads the answer from stdin. It never waits when
/// nobody can answer: without a terminal, or with `--json`.
pub struct TerminalConfirm {
    can_ask: bool,
}

impl TerminalConfirm {
    pub fn new(global: &GlobalOptions) -> Self {
        Self {
            can_ask: !global.json && std::io::stdin().is_terminal(),
        }
    }
}

impl Confirm for TerminalConfirm {
    fn confirm(&self, prompt: &Prompt) -> Answer {
        if !self.can_ask {
            return Answer::CannotAsk;
        }
        let mut stderr = std::io::stderr().lock();
        let mut line = String::new();
        let asked =
            ask(&mut stderr, prompt).and_then(|()| std::io::stdin().lock().read_line(&mut line));
        match asked {
            Ok(_) if is_yes(&line) => Answer::Yes,
            Ok(_) => Answer::No,
            Err(_) => Answer::CannotAsk,
        }
    }
}

fn ask(out: &mut dyn Write, prompt: &Prompt) -> std::io::Result<()> {
    for detail in &prompt.details {
        writeln!(out, "  {detail}")?;
    }
    write!(out, "{}? [y/N] ", prompt.message)?;
    out.flush()
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_details_and_the_question() {
        let mut out = Vec::new();
        let prompt = Prompt {
            message: "delete server hub and all its files".to_owned(),
            details: vec!["servers/hub/ (2 files, 10 B)".to_owned()],
        };
        ask(&mut out, &prompt).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "  servers/hub/ (2 files, 10 B)\ndelete server hub and all its files? [y/N] "
        );
    }

    #[test]
    fn only_yes_confirms() {
        for answer in ["y\n", "Y\r\n", "yes\n", " YES "] {
            assert!(is_yes(answer), "{answer:?}");
        }
        for answer in ["", "\n", "n\n", "no", "yep"] {
            assert!(!is_yes(answer), "{answer:?}");
        }
    }
}
