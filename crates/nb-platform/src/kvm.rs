//! Other programs that share a mouse and keyboard. Two of them at once fight over the
//! edges of the screen: each has a hook, and one swallows what the other waits for.

/// Process names in lower case, without `.exe`. Only the parts that touch the input: the
/// windows and the services (`barrierd`) also run while the sharing is off.
const KNOWN: [(&str, &str); 12] = [
    ("barriers", "Barrier"),
    ("barrierc", "Barrier"),
    ("synergys", "Synergy"),
    ("synergyc", "Synergy"),
    ("synergy-core", "Synergy"),
    ("synergy-server", "Synergy"),
    ("synergy-client", "Synergy"),
    ("input-leaps", "Input Leap"),
    ("input-leapc", "Input Leap"),
    ("deskflow-core", "Deskflow"),
    ("deskflow-server", "Deskflow"),
    ("deskflow-client", "Deskflow"),
];

/// Which of them are among these process names? Each is named once, in alphabetical order.
pub fn other_kvm<S: AsRef<str>>(processes: impl IntoIterator<Item = S>) -> Vec<&'static str> {
    let mut found: Vec<&str> = processes
        .into_iter()
        .filter_map(|p| {
            let name = p.as_ref().to_ascii_lowercase();
            let name = name.strip_suffix(".exe").unwrap_or(&name);
            KNOWN.iter().find(|(n, _)| *n == name).map(|(_, app)| *app)
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_programs_are_named_once() {
        let running = [
            "explorer.exe",
            "Deskflow-Core",
            "barriers.exe",
            "BARRIERC.EXE",
        ];
        assert_eq!(other_kvm(running), ["Barrier", "Deskflow"]);
    }

    #[test]
    fn windows_services_and_similar_names_do_not_count() {
        let running = ["barrier.exe", "barrierd.exe", "synergyd", "mybarriers", ""];
        assert!(other_kvm(running).is_empty());
    }
}
