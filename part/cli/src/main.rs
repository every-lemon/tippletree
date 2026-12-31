use std::io::Write;

fn main() {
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
