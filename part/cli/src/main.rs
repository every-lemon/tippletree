use std::io::Write;

fn main() {
    let raw: Vec<String> = std::env::args().collect();
    if raw.len() > 1 {
        match raw[1].as_str() {
            tipple_updater::APPLY_FLAG => {
                std::process::exit(tipple_updater::apply_main(&raw[1..]));
            }
            tipple_updater::VERIFY_FLAG => {
                std::process::exit(tipple_updater::verify_main(&raw[1..]));
            }
            _ => {}
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        match tipple_updater::recover_on_startup(&exe) {
            Some(true) => eprintln!(
                "tipple: the installed binary failed its startup check; restored the previous binary, run the command again"
            ),
            Some(false) => eprintln!("tipple: interrupted update cleaned up"),
            None => {}
        }
    }
    tipple_cli::logging::install_panic_hook();
    let output = tipple_cli::run(std::env::args_os());
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    if !output.stdout.is_empty() {
        let _ = writeln!(stdout, "{}", output.stdout);
    }
    if !output.stderr.is_empty() {
        let _ = write!(stderr, "{}", output.stderr);
    }
    std::process::exit(output.code);
}
