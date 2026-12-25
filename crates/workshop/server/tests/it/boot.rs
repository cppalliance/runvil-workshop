//! Boot composition: a subsystem whose `register` call is missing fails
//! state construction at boot, naming the absent contribution, instead
//! of panicking later at first use.

use workshop_server::AppState;
use workshop_server::fixtures::{Omit, state_omitting};

use crate::common::test_config;

#[test]
fn a_missing_required_contribution_fails_boot_naming_it() {
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    let config = test_config(state_dir.path());
    let error = state_omitting(&config, Omit::Menu)
        .expect_err("boot fails when the menu subsystem never registers");
    // The composition error renders only its own frame; the absent
    // contribution is named by its `source()`.
    let cause = std::error::Error::source(&error)
        .expect("the composition failure reports the registry's cause");
    assert!(
        cause.to_string().contains("MenuHandles"),
        "the failure's cause names the missing contribution: {error}: {cause}"
    );
}

#[test]
fn a_complete_composition_boots() {
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    let config = test_config(state_dir.path());
    AppState::new(&config).expect("every subsystem registered: boot succeeds");
}
