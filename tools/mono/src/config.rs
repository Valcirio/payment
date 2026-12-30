//! Leitura e validação do `mono.toml`.
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const FILE: &str = "mono.toml";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Variáveis passadas a todas as tarefas.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub projects: BTreeMap<String, Project>,
    /// Sequências nomeadas, como `ci = ["lint", "test"]`.
    #[serde(default)]
    pub pipelines: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// Diretório em que as tarefas rodam, relativo à raiz.
    pub path: PathBuf,
    /// Globs relativos à raiz que entram no hash do cache.
    #[serde(default)]
    pub inputs: Vec<String>,
    #[serde(default)]
    pub tasks: BTreeMap<String, Task>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub cmd: Vec<String>,
    /// `tarefa` (mesmo projeto) ou `projeto:tarefa`.
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Pula a tarefa se nada mudou desde o último sucesso.
    #[serde(default)]
    pub cache: bool,
    /// Substitui os `inputs` do projeto quando a tarefa depende de menos arquivos.
    #[serde(default)]
    pub inputs: Vec<String>,
    /// Arquivos que precisam existir para o cache valer.
    #[serde(default)]
    pub outputs: Vec<PathBuf>,
    /// Processo que não termina, como um servidor.
    #[serde(default)]
    pub persistent: bool,
    /// Diretórios que, ao mudar, reiniciam o processo.
    #[serde(default)]
    pub watch: Vec<PathBuf>,
    /// URL HTTP que responde 2xx quando o processo está pronto.
    pub ready: Option<String>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self> {
        let cfg: Self = toml::from_str(text)?;
        for (project, p) in &cfg.projects {
            for (name, t) in &p.tasks {
                let id = format!("{project}:{name}");
                if t.cmd.is_empty() {
                    bail!("{id}: `cmd` está vazio");
                }
                if t.persistent && t.cache {
                    bail!("{id}: tarefa persistente não pode ter cache");
                }
                if !t.persistent && (t.ready.is_some() || !t.watch.is_empty()) {
                    bail!("{id}: `ready` e `watch` exigem `persistent = true`");
                }
                if t.cache && p.inputs.is_empty() && t.inputs.is_empty() {
                    bail!("{id}: `cache` exige `inputs` na tarefa ou no projeto");
                }
                if t.ready.as_ref().is_some_and(|u| !u.starts_with("http://")) {
                    bail!("{id}: `ready` precisa começar com http://");
                }
            }
        }
        Ok(cfg)
    }

    /// Sobe os diretórios até achar o `mono.toml`.
    pub fn find(start: &Path) -> Result<(PathBuf, Self)> {
        let root = start
            .ancestors()
            .find(|d| d.join(FILE).is_file())
            .with_context(|| format!("{FILE} não encontrado"))?;
        let text = std::fs::read_to_string(root.join(FILE))?;
        let cfg = Self::parse(&text).with_context(|| format!("erro em {FILE}"))?;
        Ok((root.to_path_buf(), cfg))
    }

    pub fn task(&self, id: &str) -> Option<(&Project, &Task)> {
        let (project, name) = id.split_once(':')?;
        let p = self.projects.get(project)?;
        Some((p, p.tasks.get(name)?))
    }
}
