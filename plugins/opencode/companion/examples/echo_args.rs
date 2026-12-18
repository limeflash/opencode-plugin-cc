//! CI helper for scripts/companion.ps1: prints the arguments it received as a JSON array, with the
//! contents of the file after `--prompt-file` appended as `FILE:<text>`. Not shipped.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = args.clone();
    if let Some(i) = args.iter().position(|a| a == "--prompt-file") {
        if let Some(path) = args.get(i + 1) {
            let text =
                std::fs::read_to_string(path).unwrap_or_else(|e| format!("<unreadable: {e}>"));
            out.push(format!("FILE:{text}"));
        }
    }
    println!("{}", serde_json::to_string(&out).expect("json"));
}
