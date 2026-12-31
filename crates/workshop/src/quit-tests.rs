use super::quit_accelerator;

const ACCELERATOR_CASES: &[(&str, bool, Option<&str>)] = &[
    ("macOS keeps CmdOrCtrl+Q", true, Some("CmdOrCtrl+Q")),
    ("Windows and Linux have no accelerator", false, None),
];

#[test]
fn quit_accelerator_matches_platform() {
    for &(label, macos, expected) in ACCELERATOR_CASES {
        assert_eq!(quit_accelerator(macos), expected, "{label}");
    }
}
