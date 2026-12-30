//! Executa o plano em paralelo, respeitando as dependências.
use crate::{
    cache,
    config::{Config, Project, Task},
    graph::Plan,
    process::{self, Proc},
};
use anyhow::{Context, Result, anyhow, bail};
use notify::{EventKind, RecursiveMode, Watcher};
use owo_colors::{AnsiColors, OwoColorize};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration, time::Instant};
use tokio::{
    sync::{Semaphore, mpsc, watch},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct Options {
    pub jobs: usize,
    pub force: bool,
}

/// `Some(hash)` = terminou ou ficou pronta. Vazio quando não há cache.
type Status = Option<String>;

const COLORS: [AnsiColors; 6] = [
    AnsiColors::Cyan,
    AnsiColors::Magenta,
    AnsiColors::Yellow,
    AnsiColors::Green,
    AnsiColors::Blue,
    AnsiColors::BrightRed,
];

struct Ctx {
    root: std::path::PathBuf,
    cfg: Config,
    opts: Options,
    slots: Semaphore,
    cancel: CancellationToken,
}

struct Job {
    id: String,
    prefix: String,
    deps: Vec<watch::Receiver<Status>>,
    done: watch::Sender<Status>,
}

pub async fn run(
    root: &Path,
    cfg: Config,
    plan: Plan,
    opts: Options,
    cancel: CancellationToken,
) -> Result<()> {
    let start = Instant::now();
    let width = plan.order.iter().map(String::len).max().unwrap_or(0);
    let total = plan.order.len();
    let ctx = Arc::new(Ctx {
        root: root.to_path_buf(),
        cfg,
        slots: Semaphore::new(opts.jobs.max(1)),
        opts,
        cancel: cancel.clone(),
    });

    let mut status: BTreeMap<String, watch::Receiver<Status>> = BTreeMap::new();
    let mut set = JoinSet::new();
    for (i, id) in plan.order.into_iter().enumerate() {
        let (done, rx) = watch::channel(None);
        let deps = plan.deps[&id].iter().map(|d| status[d].clone()).collect();
        status.insert(id.clone(), rx);
        let label = format!("{id:width$} |");
        let prefix = label.color(COLORS[i % COLORS.len()]).to_string();
        let ctx = ctx.clone();
        set.spawn(async move {
            let job = Job {
                id,
                prefix,
                deps,
                done,
            };
            let r = exec(&ctx, &job).await;
            r.with_context(|| job.id.clone())
        });
    }

    // O primeiro erro cancela o resto; os demais são só consequência dele.
    let mut first = None;
    while let Some(r) = set.join_next().await {
        if let Err(e) = r.unwrap_or_else(|e| Err(anyhow!(e)))
            && first.is_none()
            && !cancel.is_cancelled()
        {
            first = Some(e);
            cancel.cancel();
        }
    }
    if let Some(e) = first {
        return Err(e);
    }
    eprintln!(
        "{} {total} tarefa(s) em {:.1?}",
        "ok".green().bold(),
        start.elapsed()
    );
    Ok(())
}

async fn exec(ctx: &Ctx, job: &Job) -> Result<()> {
    let mut deps = Vec::new();
    for rx in &job.deps {
        let mut rx = rx.clone();
        let hash = tokio::select! {
            r = rx.wait_for(Option::is_some) => match r {
                Ok(v) => v.clone().unwrap_or_default(),
                Err(_) => bail!("uma dependência falhou"),
            },
            () = ctx.cancel.cancelled() => return Ok(()),
        };
        deps.push(hash);
    }

    let (project, task) = ctx
        .cfg
        .task(&job.id)
        .context("tarefa sumiu da configuração")?;
    let mut env = ctx.cfg.env.clone();
    env.extend(task.env.clone());
    // Variáveis já definidas no terminal ou no CI vencem o mono.toml.
    let env: Vec<_> = env
        .into_iter()
        .map(|(k, v)| {
            let v = std::env::var(&k).unwrap_or(v);
            (k, v)
        })
        .collect();

    if task.persistent {
        supervise(ctx, job, project, task, &env).await
    } else {
        once(ctx, job, project, task, env, &deps).await
    }
}

async fn once(
    ctx: &Ctx,
    job: &Job,
    project: &Project,
    task: &Task,
    env: Vec<(String, String)>,
    deps: &[String],
) -> Result<()> {
    let _slot = ctx.slots.acquire().await?;
    if ctx.cancel.is_cancelled() {
        return Ok(());
    }
    let mut hash = String::new();
    if task.cache {
        hash = cache::hash(&ctx.root, project, task, &env, deps)?;
        if !ctx.opts.force && cache::is_fresh(&ctx.root, &job.id, task, &hash) {
            println!("{} {}", job.prefix, "sem mudanças, pulei".dimmed());
            job.done.send_replace(Some(hash));
            return Ok(());
        }
    }
    println!(
        "{} {}",
        job.prefix,
        format!("$ {}", task.cmd.join(" ")).dimmed()
    );
    let mut p = process::spawn(&job.prefix, &task.cmd, &ctx.root.join(&project.path), &env)?;
    let code = tokio::select! {
        c = p.child.wait() => c?,
        () = ctx.cancel.cancelled() => { p.stop().await; return Ok(()); }
    };
    if !code.success() {
        bail!("falhou ({code})");
    }
    if task.cache {
        cache::save(&ctx.root, &job.id, &hash)?;
    }
    job.done.send_replace(Some(hash));
    Ok(())
}

async fn supervise(
    ctx: &Ctx,
    job: &Job,
    project: &Project,
    task: &Task,
    env: &[(String, String)],
) -> Result<()> {
    let (tx, mut changes) = mpsc::unbounded_channel();
    let mut watcher = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        // Leituras também geram evento; sem este filtro haveria um laço infinito.
        if e.is_ok_and(|e| !matches!(e.kind, EventKind::Access(_))) {
            let _ = tx.send(());
        }
    })?;
    for w in &task.watch {
        watcher
            .watch(&ctx.root.join(w), RecursiveMode::Recursive)
            .with_context(|| format!("não consegui observar {}", w.display()))?;
    }

    let cwd = ctx.root.join(&project.path);
    loop {
        println!(
            "{} {}",
            job.prefix,
            format!("$ {}", task.cmd.join(" ")).dimmed()
        );
        let mut p = process::spawn(&job.prefix, &task.cmd, &cwd, env)?;
        let watching = !task.watch.is_empty();

        let end = tokio::select! {
            r = wait_exit(&mut p, job, task) => Some(r?),
            Some(()) = changes.recv(), if watching => None,
            () = ctx.cancel.cancelled() => { p.stop().await; return Ok(()); }
        };
        if let Some(code) = end {
            if !watching {
                p.stop().await;
                bail!("o processo encerrou ({code})");
            }
            println!("{} encerrou ({code}); aguardando mudanças", job.prefix);
            tokio::select! {
                _ = changes.recv() => {}
                () = ctx.cancel.cancelled() => { p.stop().await; return Ok(()); }
            }
        }
        // Junta salvamentos próximos em um único reinício.
        tokio::time::sleep(Duration::from_millis(150)).await;
        while changes.try_recv().is_ok() {}
        println!("{} {}", job.prefix, "arquivo mudou, reiniciando".yellow());
        p.stop().await;
    }
}

/// Avisa quando o processo fica pronto e só retorna quando ele termina.
async fn wait_exit(p: &mut Proc, job: &Job, task: &Task) -> Result<std::process::ExitStatus> {
    let ready = async {
        if let Some(url) = &task.ready {
            process::wait_ready(url).await?;
            println!("{} {}", job.prefix, format!("pronto em {url}").green());
        }
        job.done.send_replace(Some(String::new()));
        std::future::pending::<Result<()>>().await
    };
    tokio::select! {
        c = p.child.wait() => Ok(c?),
        r = ready => Err(r.err().unwrap_or_else(|| anyhow!("sonda encerrou"))),
    }
}
