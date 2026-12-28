mod branch_snapshot;
mod contract;
mod frozen_brief;
mod ledger;
mod patch_inventory;
mod plan;
mod smoke;

use clap::{ArgGroup, Parser};
use serde_json::{Value, json};
use std::{env, path::PathBuf, process::ExitCode};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Checked<T> = std::result::Result<T, &'static str>;
const RELEASE: &str = env!("CARGO_PKG_VERSION");

/// Plan a smoke run or freeze a permitted patch or branch offline.
#[derive(Parser)]
#[command(version, group(ArgGroup::new("mode").required(true).args(["plan","history","ledger","freeze"])))]
struct Args {
    config: PathBuf,
    /// Smoke brief or input directory for --freeze
    brief: PathBuf,
    #[arg(long)]
    plan: bool,
    #[arg(long)]
    history: Option<PathBuf>,
    /// Record or inspect a trusted offline ledger request.
    #[arg(long, value_name = "FILE")]
    ledger: Option<PathBuf>,
    #[arg(long, value_name = "SPEC")]
    freeze: Option<PathBuf>,
    /// Recheck a frozen comparison. Only valid with --freeze.
    #[arg(long, value_name = "ID", conflicts_with_all = ["plan", "history", "ledger"])]
    resume: Option<String>,
}

// Never select the skill or role instructions from the caller's working directory.
fn skill_root() -> Result<PathBuf> {
    let executable = env::current_exe()?;
    let bin = executable.parent().ok_or("missing executable directory")?;
    let root = bin.parent().ok_or("missing skill directory")?;
    if bin.ends_with("bin") {
        return Ok(root.to_owned());
    }
    if root.ends_with("target") {
        return Ok(root.parent().ok_or("missing checkout")?.join("review-loop"));
    }
    Err("install the executable under review-loop/bin".into())
}

fn run(args: Args) -> Result<(Value, u8)> {
    if let Some(spec) = args.freeze {
        return Ok(frozen_brief::run(
            &args.config,
            &args.brief,
            &spec,
            args.resume.as_deref(),
        ));
    }
    if let Some(file) = args.ledger {
        return ledger::run(&args.config, &args.brief, &file).map(|result| (result, 0));
    }
    let brief = contract::read(&args.brief)?;
    let policy = contract::read(&args.config.join("policy.json"))?;
    let catalog = contract::read(&args.config.join("catalog.json"))?;
    let plan = plan::plan(&policy, &catalog, &brief)?;
    if let Some(history) = args.history {
        Ok((smoke::run(plan, &brief, &policy["sources"], &history)?, 1))
    } else {
        Ok((plan, 0))
    }
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok((gap, 2)) => {
            eprintln!("{gap}");
            ExitCode::from(2)
        }
        Ok((output, code)) => {
            println!("{output:#}");
            ExitCode::from(code)
        }
        Err(e) => {
            eprintln!("{}", json!({"schema":1,"error":e.to_string(),"attempts":0}));
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/git.rs"]
mod test_git;
