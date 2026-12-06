mod golden;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--golden") {
        let ok = golden::run(std::path::Path::new(&args[i + 1]), args.get(i + 2).map(|s| s.as_str()));
        std::process::exit(if ok { 0 } else { 1 });
    }
    eprintln!("usage: desktop --golden DIR [case]");
}
