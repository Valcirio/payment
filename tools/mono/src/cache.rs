//! Cache local: guarda só o hash do último sucesso, não os artefatos.
use crate::config::{Project, Task};
use anyhow::Result;
use globset::{Glob, GlobSetBuilder};
use ignore::WalkBuilder;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const DIR: &str = ".mono/cache";

/// Hash do comando, variáveis, dependências e conteúdo dos `inputs`.
pub fn hash(
    root: &Path,
    p: &Project,
    t: &Task,
    env: &[(String, String)],
    deps: &[String],
) -> Result<String> {
    let mut set = GlobSetBuilder::new();
    let inputs = if t.inputs.is_empty() {
        &p.inputs
    } else {
        &t.inputs
    };
    for g in inputs {
        set.add(Glob::new(g)?);
    }
    let set = set.build()?;

    let mut files: Vec<PathBuf> = Vec::new();
    // Respeita .gitignore, então target/ e node_modules/ ficam de fora.
    for entry in WalkBuilder::new(root).hidden(false).build() {
        let entry = entry?;
        let rel = entry.path().strip_prefix(root)?;
        if entry.file_type().is_some_and(|f| f.is_file())
            && !rel.starts_with(".git")
            && set.is_match(rel)
            // O que a própria tarefa gera não pode invalidar o cache dela.
            && !t.outputs.iter().any(|o| rel.starts_with(o))
        {
            files.push(rel.to_path_buf());
        }
    }
    files.sort();

    let mut h = blake3::Hasher::new();
    // O tamanho antes de cada campo evita colisão entre campos vizinhos.
    let mut field = |b: &[u8]| {
        h.update(&(b.len() as u64).to_le_bytes());
        h.update(b);
    };
    field(&serde_json::to_vec(&(&t.cmd, env, deps))?);
    for f in files {
        field(f.as_os_str().as_encoded_bytes());
        field(&fs::read(root.join(&f))?);
    }
    Ok(h.finalize().to_hex().to_string())
}

fn stamp(root: &Path, id: &str) -> PathBuf {
    root.join(DIR).join(id.replace(':', "-"))
}

pub fn is_fresh(root: &Path, id: &str, t: &Task, hash: &str) -> bool {
    fs::read_to_string(stamp(root, id)).is_ok_and(|old| old == hash)
        && t.outputs.iter().all(|o| root.join(o).exists())
}

pub fn save(root: &Path, id: &str, hash: &str) -> Result<()> {
    fs::create_dir_all(root.join(DIR))?;
    Ok(fs::write(stamp(root, id), hash)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn muda_so_quando_um_input_muda() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("a")).unwrap();
        fs::write(root.join("a/x.rs"), "1").unwrap();
        let c = Config::parse(
            "[projects.a]\npath='a'\ninputs=['a/**/*.rs','a/out']\ntasks.t={cmd=['x'],cache=true,outputs=['a/out']}",
        )
        .unwrap();
        let (p, t) = c.task("a:t").unwrap();
        let h = || hash(root, p, t, &[], &[]).unwrap();

        let first = h();
        fs::write(root.join("a/leia.md"), "fora dos inputs").unwrap();
        assert_eq!(first, h());

        save(root, "a:t", &first).unwrap();
        assert!(!is_fresh(root, "a:t", t, &first), "output ausente invalida");
        fs::write(root.join("a/out"), "").unwrap();
        assert!(is_fresh(root, "a:t", t, &first));
        assert_eq!(first, h(), "output não entra no hash");

        fs::write(root.join("a/x.rs"), "2").unwrap();
        assert_ne!(first, h());
    }
}
