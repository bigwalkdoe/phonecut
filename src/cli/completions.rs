use clap::CommandFactory;
use clap_complete::Shell as CompleteShell;

use super::{Cli, Shell};

pub fn generate(shell: Shell) -> String {
    let mut cmd = Cli::command();
    let mut buf = Vec::new();
    let complete = match shell {
        Shell::Bash => CompleteShell::Bash,
        Shell::Zsh => CompleteShell::Zsh,
        Shell::Fish => CompleteShell::Fish,
        Shell::PowerShell => CompleteShell::PowerShell,
        Shell::Elvish => CompleteShell::Elvish,
    };
    clap_complete::generate(complete, &mut cmd, "phonecut", &mut buf);
    String::from_utf8(buf).expect("completion output is valid UTF-8")
}

#[cfg(test)]
mod tests {
    use super::generate;
    use crate::cli::Shell;

    #[test]
    fn generates_nonempty_completions_for_every_shell() {
        for shell in [
            Shell::Bash,
            Shell::Zsh,
            Shell::Fish,
            Shell::PowerShell,
            Shell::Elvish,
        ] {
            let out = generate(shell);
            assert!(!out.is_empty(), "{shell:?} produced empty completions");
            assert!(out.contains("phonecut"), "{shell:?} missing binary name");
            assert!(out.contains("tree"), "{shell:?} missing subcommands");
        }
    }
}
