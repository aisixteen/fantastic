//! THE LAST LAUNCHED COMMAND of a terminal: the process table read, and the command a
//! login shell runs in its terminal's foreground picked out of it. A launched command is
//! the shell's child that LEADS THE TERMINAL'S FOREGROUND process group: what was run,
//! not a prompt's helper (those stay in the shell's own group).

/// One process row: `pid ppid pgid tpgid args…`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    /// The process id.
    pub pid: u32,
    /// Its parent's id.
    pub ppid: u32,
    /// Its process group.
    pub pgid: u32,
    /// The foreground process group of its terminal (`-1`: none).
    pub tpgid: i64,
    /// Its command line.
    pub args: String,
}

/// `ps -A -o pid=,ppid=,pgid=,tpgid=,args=` parsed; a malformed row is skipped.
#[must_use]
pub fn parse_ps(out: &str) -> Vec<Proc> {
    out.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let ppid = it.next()?.parse().ok()?;
            let pgid = it.next()?.parse().ok()?;
            let tpgid = it.next()?.parse().ok()?;
            let args = it.collect::<Vec<_>>().join(" ");
            (!args.is_empty()).then_some(Proc {
                pid,
                ppid,
                pgid,
                tpgid,
                args,
            })
        })
        .collect()
}

/// The command shell `shell` runs in the foreground: its child that leads its own process
/// group, that group being the terminal's foreground one. `None`: the shell is at its prompt.
#[must_use]
pub fn foreground_child(procs: &[Proc], shell: u32) -> Option<&Proc> {
    procs
        .iter()
        .filter(|p| p.ppid == shell && p.pid == p.pgid && p.tpgid == i64::from(p.pgid))
        .max_by_key(|p| p.pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PS: &str = "    1     0     1     -1 /sbin/launchd\n  500   400   500    700 -zsh\n  610   500   500    700 starship prompt --status=0\n  700   500   700    700 npm run dev\n  701   700   700    700 node server.js\n  800   500   800    700 \n garbage row\n";

    #[test]
    fn ps_rows_parse_and_a_bad_row_is_skipped() {
        let p = parse_ps(PS);
        assert_eq!(p.len(), 5);
        assert_eq!(
            p[3],
            Proc {
                pid: 700,
                ppid: 500,
                pgid: 700,
                tpgid: 700,
                args: "npm run dev".into()
            }
        );
        assert_eq!(p[0].tpgid, -1);
    }

    #[test]
    fn the_foreground_child_is_the_launched_command_not_a_prompt_helper() {
        let p = parse_ps(PS);
        assert_eq!(
            foreground_child(&p, 500).map(|x| x.args.as_str()),
            Some("npm run dev")
        );
        // the command's own child is not the shell's
        assert_eq!(foreground_child(&p, 700), None);
    }

    #[test]
    fn at_the_prompt_there_is_none() {
        // only the prompt helper (in the shell's own group) runs
        let p = parse_ps(
            "  500   400   500    500 -zsh\n  610   500   500    500 git status --porcelain\n",
        );
        assert_eq!(foreground_child(&p, 500), None);
        // a background job (its own group, not the foreground one) is not it either
        let p = parse_ps("  500   400   500    500 -zsh\n  620   500   620    500 sleep 100\n");
        assert_eq!(foreground_child(&p, 500), None);
    }
}
