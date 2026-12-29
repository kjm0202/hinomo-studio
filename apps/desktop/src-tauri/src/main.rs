#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // An AMD archive must never run an official installation's update helper.
    if std::env::args_os().skip(1).any(|arg| {
        matches!(
            arg.to_str(),
            Some("--hinomo-apply-update" | "--hinomo-health" | "--hinomo-rollback")
        )
    }) {
        std::process::exit(1);
    }
    if let Err(error) = hinomo_runtime::portable::check_manual_install() {
        return hinomo_desktop::run_recovery(error);
    }
    hinomo_desktop::run();
}
