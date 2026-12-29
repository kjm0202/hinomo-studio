fn background_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    let command = tokio::process::Command::new(program);
    #[cfg(windows)]
    {
        let mut command = command;
        command.creation_flags(hinomo_core::CREATE_NO_WINDOW);
        command
    }
    #[cfg(not(windows))]
    command
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn background_children_have_no_console_window() {
    let python = std::env::var_os("HINOMO_PYTHON").unwrap_or_else(|| "python".into());
    let args = [
        "-c",
        "import ctypes; assert not ctypes.windll.kernel32.GetConsoleWindow()",
    ];
    assert!(hinomo_core::background_command(&python)
        .args(args)
        .status()
        .unwrap()
        .success());
    assert!(background_command(python)
        .args(args)
        .status()
        .await
        .unwrap()
        .success());
}

pub mod catalog;
pub mod ffmpeg;
pub mod installer;
pub mod keyring;
pub mod persistence;
pub mod pipeline;
pub mod portable;
pub mod power;
pub mod privacy;
pub mod scheduler;
pub mod supervisor;
pub mod translate;
pub mod updates;
