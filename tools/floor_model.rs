//! One resolved layout request per line, one geometric model or error per line.
use serde_json::json;
use std::io::{self, BufRead, Write};
fn main() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let r = fbg_core::floor_model(&line?).unwrap_or_else(|e| json!({"error":e}).to_string());
        writeln!(stdout, "{r}")?;
        stdout.flush()?;
    }
    Ok(())
}
