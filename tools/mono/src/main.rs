//! mono: orquestrador de tarefas do monorepo.
mod cache;
mod config;
mod graph;
mod process;
mod runner;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use config::Config;
use owo_colors::OwoColorize;
use std::process::ExitCode;
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(name = "mono", about = "Executa as tarefas do monorepo")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Roda tarefas ou pipelines: `mono run test`, `mono run server:build`
    Run {
        #[arg(required = true)]
        names: Vec<String>,
        #[command(flatten)]
        opts: Opts,
    },
    /// Mostra a ordem de execução sem rodar nada
    Graph {
        #[arg(required = true)]
        names: Vec<String>,
        #[command(flatten)]
        opts: Opts,
    },
    /// Lista projetos, tarefas e pipelines
    List,
    /// Apaga o cache local
    Clean,
    /// Atalho: `mono dev` equivale a `mono run dev`
    #[command(external_subcommand)]
    Short(Vec<String>),
}

#[derive(Args)]
struct Opts {
    /// Limita a estes projetos (as dependências continuam incluídas)
    #[arg(short, long)]
    filter: Vec<String>,
    /// Pula uma tarefa, como `infra:up`
    #[arg(long)]
    skip: Vec<String>,
    /// Ignora o cache
    #[arg(long)]
    force: bool,
    /// Máximo de tarefas simultâneas
    #[arg(short, long)]
    jobs: Option<usize>,
}

#[tokio::main]
async fn main() -> ExitCode {
    match real_main().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{} {e:#}", "erro:".red().bold());
            ExitCode::FAILURE
        }
    }
}

async fn real_main() -> Result<()> {
    let mut cli = Cli::parse();
    if let Cmd::Short(args) = cli.cmd {
        cli = Cli::parse_from(["mono", "run"].map(String::from).into_iter().chain(args));
    }
    let (root, cfg) = Config::find(&std::env::current_dir()?)?;
    match cli.cmd {
        Cmd::Short(_) => bail!("comando inválido"),
        Cmd::Clean => {
            let dir = root.join(cache::DIR);
            if dir.exists() {
                std::fs::remove_dir_all(dir)?;
            }
            Ok(())
        }
        Cmd::List => {
            for (name, p) in &cfg.projects {
                let tasks: Vec<_> = p.tasks.keys().map(String::as_str).collect();
                println!("{:10} {}", name.bold(), tasks.join(", "));
            }
            for (name, list) in &cfg.pipelines {
                println!("{:10} pipeline: {}", name.bold(), list.join(", "));
            }
            Ok(())
        }
        Cmd::Graph { names, opts } => {
            let plan = graph::plan(&cfg, &expand(&cfg, names), &opts.filter, &opts.skip)?;
            for id in &plan.order {
                println!(
                    "{id}{}",
                    if plan.deps[id].is_empty() {
                        String::new()
                    } else {
                        format!("  <- {}", plan.deps[id].join(", "))
                    }
                );
            }
            Ok(())
        }
        Cmd::Run { names, opts } => {
            let plan = graph::plan(&cfg, &expand(&cfg, names), &opts.filter, &opts.skip)?;
            let cancel = CancellationToken::new();
            let interrupted = CancellationToken::new();
            stop_on_signal(cancel.clone(), interrupted.clone())?;
            let jobs = match opts.jobs {
                Some(j) => j,
                None => std::thread::available_parallelism()
                    .context("número de CPUs")?
                    .get(),
            };
            let persistent = plan
                .order
                .iter()
                .any(|id| cfg.task(id).is_some_and(|(_, t)| t.persistent));
            runner::run(
                &root,
                cfg,
                plan,
                runner::Options {
                    jobs,
                    force: opts.force,
                },
                cancel,
            )
            .await?;
            // Ctrl+C encerra o `dev` normalmente, mas não pode fazer um build parecer aprovado.
            if interrupted.is_cancelled() && !persistent {
                bail!("interrompido");
            }
            Ok(())
        }
    }
}

fn expand(cfg: &Config, names: Vec<String>) -> Vec<String> {
    names
        .into_iter()
        .flat_map(|n| cfg.pipelines.get(&n).cloned().unwrap_or_else(|| vec![n]))
        .collect()
}

fn stop_on_signal(cancel: CancellationToken, interrupted: CancellationToken) -> Result<()> {
    let mut int = signal(SignalKind::interrupt())?;
    let mut term = signal(SignalKind::terminate())?;
    let mut hup = signal(SignalKind::hangup())?;
    tokio::spawn(async move {
        tokio::select! { _ = int.recv() => {}, _ = term.recv() => {}, _ = hup.recv() => {} }
        interrupted.cancel();
        cancel.cancel();
    });
    Ok(())
}
