use canvas_replay::Session;
use std::io::{self, BufRead, Write};

fn main() -> io::Result<()> {
    let mut session = Session::default();
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().split(b'\n') {
        stdout.write_all(&session.dispatch(&line?))?;
        stdout.write_all(b"\n")?;
    }
    Ok(())
}
