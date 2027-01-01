//! Newline-delimited layout requests and geometric models or short quotes.
use serde_json::json;
use std::io::{self, BufRead, Write};

fn replay(line: &str) -> Result<String, String> {
    let req: serde_json::Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    fbg_core::replay_search(&req["job"].to_string(), &req["search"]).map(|v| v.to_string())
}

fn main() -> io::Result<()> {
    let evaluate = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => fbg_core::floor_model,
        [mode] if mode == "--capacities" => fbg_core::capacity_bands,
        [mode] if mode == "--space" => fbg_core::space,
        [mode] if mode == "--grid" => fbg_core::survey_grid,
        [mode] if mode == "--portfolio" => fbg_core::portfolio,
        [mode] if mode == "--replay" => replay,
        [mode] if mode == "--survey" => fbg_core::survey,
        [mode] if mode == "--recovery" => fbg_core::recovery_sweep,
        [mode] if mode == "--quote" => fbg_core::floor_quote,
        [mode] if mode == "--direct-cells" => fbg_core::direct_cells,
        [mode] if mode == "--banks" => fbg_core::floor_banks,
        [mode] if mode == "--permute" => fbg_core::floor_permutations,
        [mode] if mode == "--probe" => fbg_core::floor_probe,
        [mode] if mode == "--screen" => fbg_core::floor_screen,
        [mode] if mode == "--compose" => fbg_core::compose,
        [mode] if mode == "--outlets" => fbg_core::outlets,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "floor-model [--capacities|--quote|--banks|--permute|--probe|--screen|--compose|--outlets|--space|--grid|--survey|--portfolio|--replay|--recovery]",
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
