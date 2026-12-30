//! `rulebook`: one set of rules for how we design, build, integrate and review.
mod app;
mod caller;
mod link;
mod mcp;
mod millryte;
mod owner;
mod render;
mod serve;
mod store;

use caller::Caller;
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use std::process::ExitCode;
use store::{rule_id, Proposal, Store, Text};

pub type Error = Box<dyn std::error::Error>;
pub type Res<T> = Result<T, Error>;
pub const GUIDE: &str = include_str!("guide.md");

#[derive(Parser)]
#[command(version, about = "One set of rules for how we design, build, integrate and review")]
struct Cli {
    /// Print one JSON document instead of text
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct Wording {
    /// What to do, in one plain sentence
    #[arg(long, default_value = "")]
    statement: String,
    /// What goes wrong without it
    #[arg(long, default_value = "")]
    prevents: String,
    /// design, build, integrate, review: comma separated
    #[arg(long, value_delimiter = ',')]
    stages: Vec<String>,
    /// `everywhere`, or one project such as bakery or owner/repo
    #[arg(long, default_value = "")]
    scope: String,
}

impl Wording {
    fn text(self) -> Text {
        Text { statement: self.statement, prevents: self.prevents, stages: self.stages, scope: self.scope }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// How the rulebook works. Read this first
    Guide,
    /// The active rules for a project and a stage. Read them before you start
    #[command(name = "for")]
    For {
        /// A project or repository: bakery, lighthouse, owner/repo
        project: String,
        /// design, build, integrate or review
        stage: String,
        /// Also show proposals, which are not in force
        #[arg(long)]
        proposed: bool,
    },
    /// Every rule, with its state
    List {
        /// proposed, active or retired
        #[arg(long)]
        state: Option<String>,
        /// Only this project's rules, and the ones for everywhere
        #[arg(long)]
        project: Option<String>,
    },
    /// One rule in full: evidence, arguments, use and history
    Show { rule: String },
    /// Propose a rule. The user decides whether it becomes active
    Propose {
        #[command(flatten)]
        wording: Wording,
        /// Why it is worth a rule
        #[arg(long, default_value = "")]
        why: String,
        /// Where it went wrong: `place` or `place | what it shows`. Repeat it for each
        #[arg(long)]
        evidence: Vec<String>,
        /// A Floor post this came from. It becomes evidence, and the thread is told
        #[arg(long, value_name = "ID")]
        from_post: Option<i64>,
    },
    /// Improve the wording of a proposal. An active rule is changed only by the user
    Reword {
        rule: String,
        #[command(flatten)]
        wording: Wording,
    },
    /// Add evidence to a rule: `place` or `place | what it shows`
    Evidence { rule: String, text: String },
    /// Argue against a rule, or about its wording
    Argue { rule: String, text: String },
    /// Record that a rule changed what you did
    Applied {
        rule: String,
        /// The pull request, ticket or session
        #[arg(long)]
        on: String,
        /// What it changed
        #[arg(long)]
        note: String,
    },
    /// Record that a rule got in the way
    Hindered {
        rule: String,
        #[arg(long)]
        on: String,
        /// What it cost
        #[arg(long)]
        note: String,
    },
    /// Give a project another name, such as a repository for a design project
    Name { name: String, project: String },
    /// The page where the user reads and decides, on 127.0.0.1
    Serve {
        #[arg(long, default_value_t = 4778)]
        port: u16,
        /// Also answer to this one name, forwarded over https by a proxy on this machine
        /// Anyone who can reach the proxy can read every rule: have it listen on 127.0.0.1 only.
        #[arg(long, value_name = "NAME", value_parser = serve::hostname)]
        hostname: Option<String>,
        /// Run by the Millryte app, which says the rest on standard input
        #[arg(long, conflicts_with_all = ["port", "hostname"])]
        from_app: bool,
    },
    /// Run as an MCP server on standard input and output
    Mcp,
}

fn main() -> ExitCode {
    millryte::keep_the_lock_here();
    let cli = Cli::parse();
    let as_json = cli.json;
    if let Cmd::Serve { from_app: true, .. } = cli.cmd {
        // The app reads the exit code, and shows the last line of standard error.
        return match app::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err((code, e)) => {
                eprintln!("rulebook: {e}");
                ExitCode::from(code)
            }
        };
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if as_json {
                println!("{}", json!({ "error": e.to_string() }));
            } else {
                eprintln!("rulebook: {e}");
            }
            // Not for this Mac or this caller. Everything else ends as it always did.
            ExitCode::from(if e.is::<millryte::Stop>() { 78 } else { 1 })
        }
    }
}

fn run(cli: Cli) -> Res<()> {
    let who = Caller::of_this_command();
    if let Cmd::Mcp = cli.cmd {
        return mcp::run(who);
    }
    let who = who?;
    if let Cmd::Guide = cli.cmd {
        // It needs no store. But the first call on the Mac with the records is noted, whichever it is.
        if let Ok(ours) = millryte::has_the_records() {
            let who = who.or_here(ours)?;
            if who.0.as_ref().is_some_and(|f| f.here) {
                Store::open(who)?;
            }
        }
        print!("{GUIDE}");
        return Ok(());
    }
    let who = who.or_here(millryte::has_the_records()?)?;
    if let (Cmd::Serve { .. }, Some(f)) = (&cli.cmd, who.0.as_ref().filter(|f| !f.here)) {
        return Err(format!("the page is not opened for another Mac: {} has it at its own address", f.mac.name).into());
    }
    let mut s = Store::open(who)?;
    let out = match cli.cmd {
        Cmd::For { project, stage, proposed } => s.read(&project, &stage, proposed)?,
        Cmd::List { state, project } => s.list(state.as_deref(), project.as_deref())?,
        Cmd::Show { rule } => json!({ "rule": s.rule(rule_id(&rule)?)? }),
        Cmd::Propose { wording, why, evidence, from_post } => {
            s.propose(&Proposal { text: wording.text(), why, evidence, from_post })?
        }
        Cmd::Reword { rule, wording } => s.reword(rule_id(&rule)?, &wording.text())?,
        Cmd::Evidence { rule, text } => s.add_evidence(rule_id(&rule)?, &text)?,
        Cmd::Argue { rule, text } => s.argue(rule_id(&rule)?, &text)?,
        Cmd::Applied { rule, on, note } => s.used(rule_id(&rule)?, true, &on, &note)?,
        Cmd::Hindered { rule, on, note } => s.used(rule_id(&rule)?, false, &on, &note)?,
        Cmd::Name { name, project } => s.name(&name, &project)?,
        Cmd::Serve { port, hostname, .. } => return serve::run(s, port, hostname),
        Cmd::Mcp | Cmd::Guide => unreachable!("handled above"),
    };
    show(cli.json, out)
}

fn show(as_json: bool, v: Value) -> Res<()> {
    println!("{}", if as_json { v.to_string() } else { render::text(&v, render::By::Command) });
    Ok(())
}
