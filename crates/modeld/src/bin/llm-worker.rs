//! `llm-worker --library LIB --model GGUF [--context N] [--threads N]`: runs the
//! language model for modeld, sandboxed (see `modeld::llm`).
//!
//! It opens LIB (libidealos-llm, over llama.cpp), loads the model into memory, and
//! answers prompts read as lines of JSON on its standard input, on its standard
//! output, until its input closes. Its sandbox lets it read only the models and
//! the library, as a user that owns nothing, with no network and a cap on its
//! memory.
//!
//! By hand: `echo '{"prompt":"…","max_tokens":64}' | llm-worker --library … --model …`.

use std::path::PathBuf;

const USAGE: &str = "usage: llm-worker --library LIB --model GGUF [--context N] [--threads N]";

fn main() {
    let (mut library, mut model): (Option<PathBuf>, Option<PathBuf>) = (None, None);
    let mut context = modeld::llm::CONTEXT;
    let mut threads = modeld::llm::THREADS;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--library", Some(p)) => library = Some(p.into()),
            ("--model", Some(p)) => model = Some(p.into()),
            ("--context", Some(n)) => context = n.parse().unwrap_or(context),
            ("--threads", Some(n)) => threads = n.parse().unwrap_or(threads),
            _ => {
                eprintln!("{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let (Some(library), Some(model)) = (library, model) else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    if let Err(e) = modeld::llm::serve_worker(
        &library,
        &model,
        context,
        threads,
        std::io::stdin(),
        std::io::stdout().lock(),
    ) {
        eprintln!("llm-worker: {e}");
        std::process::exit(1);
    }
}
