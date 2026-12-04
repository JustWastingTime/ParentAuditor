//! Writes the built-in presets as JSON (for the docs) to the folder given.
fn main() {
    let dir = std::env::args().nth(1).expect("output folder");
    std::fs::create_dir_all(&dir).unwrap();
    for p in parentauditor::scoring::builtin_presets() {
        let name: String = p.name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
        std::fs::write(format!("{dir}/{}.json", name.trim()), serde_json::to_string_pretty(&p).unwrap()).unwrap();
        println!("{}  {}", p.name, parentauditor::scoring::to_share_code(&p).len());
    }
}
