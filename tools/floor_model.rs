//! Newline-delimited layout requests and geometric models or short quotes.
use serde_json::json;
use std::io::{self, BufRead, Write};
fn main() -> io::Result<()> {
    let evaluate = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => fbg_core::floor_model,
        [mode] if mode == "--survey" => fbg_core::survey,
        [mode] if mode == "--quote" => fbg_core::floor_quote,
        [mode] if mode == "--probe" => fbg_core::floor_probe,
        [mode] if mode == "--compose" => fbg_core::compose,
        [mode] if mode == "--outlets" => fbg_core::outlets,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "floor-model [--quote|--probe|--compose|--outlets|--survey]",
            ))
        }
    };
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let r = evaluate(&line?).unwrap_or_else(|e| json!({"error":e}).to_string());
        writeln!(stdout, "{r}")?;
        stdout.flush()?;
    }
    Ok(())
}
