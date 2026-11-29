fn main() {
    if let Some(code) = agent::serve_elevated(agent::WAND_PUBLISHERS) {
        std::process::exit(code);
    }
}
