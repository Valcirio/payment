//! Processos filhos: logs com prefixo, encerramento em grupo e prontidão.
use anyhow::{Context, Result, bail};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    time::{sleep, timeout},
};

pub struct Proc {
    pub child: Child,
    pgid: Pid,
}

pub fn spawn(prefix: &str, cmd: &[String], cwd: &Path, env: &[(String, String)]) -> Result<Proc> {
    let mut child = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(cwd)
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Grupo próprio: encerrar o grupo alcança os netos (pnpm → vite).
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("não consegui executar `{}` em {}", cmd[0], cwd.display()))?;
    let pid = child.id().context("processo sem pid")?;
    forward(prefix, child.stdout.take());
    forward(prefix, child.stderr.take());
    Ok(Proc {
        child,
        pgid: Pid::from_raw(pid.cast_signed()),
    })
}

fn forward(prefix: &str, stream: Option<impl AsyncRead + Unpin + Send + 'static>) {
    let Some(stream) = stream else { return };
    let prefix = prefix.to_owned();
    tokio::spawn(async move {
        let mut r = BufReader::new(stream);
        let mut buf = Vec::new();
        while r.read_until(b'\n', &mut buf).await.is_ok_and(|n| n > 0) {
            println!("{prefix} {}", String::from_utf8_lossy(&buf).trim_end());
            buf.clear();
        }
    });
}

impl Proc {
    /// SIGTERM no grupo e, após 5 segundos, SIGKILL no que sobrar.
    pub async fn stop(mut self) {
        let _ = killpg(self.pgid, Signal::SIGTERM);
        for _ in 0..100 {
            let _ = self.child.try_wait();
            // Sinal nulo: só pergunta se o grupo ainda existe.
            if killpg(self.pgid, None).is_err() {
                return;
            }
            sleep(Duration::from_millis(50)).await;
        }
        let _ = killpg(self.pgid, Signal::SIGKILL);
        let _ = self.child.wait().await;
    }
}

/// Espera a URL responder 2xx por até dez minutos (a 1ª compilação demora).
pub async fn wait_ready(url: &str) -> Result<()> {
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let addr = if host.contains(':') {
        host.to_owned()
    } else {
        format!("{host}:80")
    };
    let probe = async {
        loop {
            if timeout(Duration::from_secs(2), get(&addr, host, path))
                .await
                .is_ok_and(|r| r.is_ok())
            {
                return;
            }
            sleep(Duration::from_millis(200)).await;
        }
    };
    timeout(Duration::from_secs(600), probe)
        .await
        .with_context(|| format!("{url} não ficou pronta em 10 minutos"))
}

async fn get(addr: &str, host: &str, path: &str) -> Result<()> {
    let mut s = TcpStream::connect(addr).await?;
    s.write_all(
        format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await?;
    let mut head = [0u8; 12]; // "HTTP/1.1 200"
    s.read_exact(&mut head).await?;
    if head[9] != b'2' {
        bail!("ainda não está pronta");
    }
    Ok(())
}
