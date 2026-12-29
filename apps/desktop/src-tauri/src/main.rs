#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    let _lease = {
        use hinomo_runtime::portable;
        let mut args = std::env::args_os().skip(1);
        if args.next().as_deref() == Some("--hinomo-apply-update".as_ref()) {
            if cfg!(all(
                feature = "custom-protocol",
                not(debug_assertions),
                target_arch = "x86_64"
            )) {
                if let (Some(id), None) = (args.next(), args.next()) {
                    if id.to_str().is_some_and(|id| portable::helper(id).is_ok()) {
                        return;
                    }
                }
            }
            std::process::exit(1)
        }
        if cfg!(all(feature = "custom-protocol", not(debug_assertions))) {
            match portable::startup() {
                Ok(lease) => lease,
                Err(portable::Error::Busy) => return,
                Err(error) => return hinomo_desktop::run_recovery(error),
            }
        } else {
            None
        }
    };
    hinomo_desktop::run();
}
