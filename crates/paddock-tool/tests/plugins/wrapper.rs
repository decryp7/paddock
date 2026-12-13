//! Fixture plugin of class `wrapper`: it streams a child's output and ends with the child's exit code, unchanged.

fn main() {
    let code: i32 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(0);
    println!("child output");
    if std::env::var("DEVKIT_JSON").as_deref() == Ok("1") {
        eprintln!("{{\"ok\":true,\"wrapper\":true}}");
    }
    std::process::exit(code);
}
