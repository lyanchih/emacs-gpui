//! Launch the Emacs renderer with CBOR selected, preserving its stdin protocol.
use std::{env, io, os::unix::process::CommandExt, process::Command};

fn main() -> io::Result<()> {
    let renderer = env::current_exe()?.with_file_name("emacs-gpui");
    let mut args = env::args().skip(1);
    let mut command = Command::new(renderer);
    command.arg("--format=cbor");
    if let Some(first) = args.next() {
        if first.starts_with("--") {
            command.arg(first);
        } else {
            command.arg(format!("--path={first}"));
        }
    }
    Err(command.args(args).exec())
}
