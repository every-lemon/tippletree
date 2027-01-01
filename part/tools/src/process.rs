use tipple_sandbox::ResourceLimits;
use tokio::process::Command;

pub fn isolate_process_group(command: &mut Command) {
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(not(unix))]
    let _ = command;
}

pub fn apply_start_limits(command: &mut Command, limits: &ResourceLimits) {
    #[cfg(unix)]
    {
        if !limits.is_empty() {
            let limits = *limits;
            unsafe {
                command.pre_exec(move || {
                    tipple_sandbox::apply_limits(&limits);
                    Ok(())
                });
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (command, limits);
}
