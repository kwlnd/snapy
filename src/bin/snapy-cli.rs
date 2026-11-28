//! `snapy-cli.exe`: a console program (PowerShell waits for it, stdout and
//! stderr work), see `snapy::cli` and `snapy-cli --help`.

fn main() {
    std::process::exit(snapy::cli::main());
}
