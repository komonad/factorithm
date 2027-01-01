use std::io::Read;

fn main() -> Result<(), String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    println!("{}", fbg_core::route_belts(&input)?);
    Ok(())
}
