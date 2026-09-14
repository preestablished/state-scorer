//! `trajeval` — thin CLI over `scorer_service::trajeval::run`.
//! Exit codes: 0 = every property PASS, 1 = a property FAILED, 2 = input or
//! engine error (nothing was checked).

use clap::Parser;

use scorer_service::trajeval::{run, summary, Args};

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let code = match run(&args).await {
        Ok(outcome) => {
            print!("{}", summary(&outcome.evidence));
            if outcome.verdict.pass {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("trajeval: {e}");
            2
        }
    };
    std::process::exit(code);
}
