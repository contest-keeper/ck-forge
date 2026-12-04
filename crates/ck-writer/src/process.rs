//! Starting helper programs without a console window flashing on screen.

use std::path::PathBuf;
use std::process::Command;

/// Windows `PowerShell` by its full path. By name alone Windows looks in the program's own folder
/// first, so a `powershell.exe` put beside a downloaded `ck-forge.exe` would run, also as
/// administrator.
#[must_use]
pub fn powershell_command() -> Command {
    let windows =
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    Command::new(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
}

/// Keeps a helper program from opening a console window. Forge is a window program, so without
/// this Windows shows a black console for every PowerShell, WSL or QEMU tool it starts. What the
/// program prints is still captured, so nothing else changes. Other systems need nothing.
pub fn without_console_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW, from the Windows process creation flags.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn powershell_is_started_by_its_full_path() {
        let command = powershell_command();
        let program = std::path::Path::new(command.get_program());
        assert!(program.is_absolute() && program.is_file(), "{program:?}");
    }
}
