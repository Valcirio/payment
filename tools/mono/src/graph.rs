//! Monta o grafo de tarefas e devolve uma ordem válida.
use crate::config::Config;
use anyhow::{Result, bail};
use petgraph::{algo::toposort, graphmap::DiGraphMap};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct Plan {
    /// Dependências sempre aparecem antes de quem depende delas.
    pub order: Vec<String>,
    pub deps: BTreeMap<String, Vec<String>>,
}

/// `names` aceita `test` (todos os projetos) ou `server:test`.
pub fn plan(cfg: &Config, names: &[String], filter: &[String], skip: &[String]) -> Result<Plan> {
    for p in filter {
        if !cfg.projects.contains_key(p) {
            bail!("projeto desconhecido: {p}");
        }
    }
    if let Some(s) = skip.iter().find(|s| cfg.task(s).is_none()) {
        bail!("--skip aponta para tarefa desconhecida: {s}");
    }

    let mut stack = Vec::new();
    for name in names {
        let found: Vec<String> = if name.contains(':') {
            vec![name.clone()]
        } else {
            cfg.projects
                .iter()
                .filter(|(p, _)| filter.is_empty() || filter.contains(p))
                .filter(|(_, p)| p.tasks.contains_key(name))
                .map(|(p, _)| format!("{p}:{name}"))
                .collect()
        };
        if found.is_empty() {
            bail!("nenhum projeto selecionado tem a tarefa `{name}`");
        }
        stack.extend(found);
    }

    let mut seen = BTreeSet::new();
    let mut deps = BTreeMap::new();
    while let Some(id) = stack.pop() {
        if skip.contains(&id) || !seen.insert(id.clone()) {
            continue;
        }
        let Some((_, task)) = cfg.task(&id) else {
            bail!("tarefa desconhecida: {id}");
        };
        let project = id.split(':').next().unwrap_or_default();
        let list: Vec<String> = task
            .depends_on
            .iter()
            .map(|d| {
                if d.contains(':') {
                    d.clone()
                } else {
                    format!("{project}:{d}")
                }
            })
            .filter(|d| !skip.contains(d))
            .collect();
        stack.extend(list.iter().cloned());
        deps.insert(id, list);
    }

    let mut g = DiGraphMap::<&str, ()>::new();
    for (id, list) in &deps {
        g.add_node(id);
        for d in list {
            g.add_edge(d, id, ());
        }
    }
    let order = match toposort(&g, None) {
        Ok(o) => o.into_iter().map(String::from).collect(),
        Err(c) => bail!("ciclo de dependências em {}", c.node_id()),
    };
    Ok(Plan { order, deps })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(text: &str) -> Config {
        Config::parse(text).unwrap()
    }
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(ToString::to_string).collect()
    }

    const BASE: &str = r#"
        [projects.a]
        path = "a"
        tasks.gen = { cmd = ["x"] }
        tasks.build = { cmd = ["x"], depends_on = ["gen"] }
        [projects.b]
        path = "b"
        tasks.build = { cmd = ["x"], depends_on = ["a:build"] }
    "#;

    #[test]
    fn dependencias_vem_antes() {
        let p = plan(&cfg(BASE), &s(&["b:build"]), &[], &[]).unwrap();
        assert_eq!(p.order, s(&["a:gen", "a:build", "b:build"]));
    }

    #[test]
    fn filtro_e_skip() {
        let c = cfg(BASE);
        let p = plan(&c, &s(&["build"]), &s(&["a"]), &s(&["a:gen"])).unwrap();
        assert_eq!(p.order, s(&["a:build"]));
        assert!(plan(&c, &s(&["build"]), &s(&["zzz"]), &[]).is_err());
        assert!(plan(&c, &s(&["nada"]), &[], &[]).is_err());
    }

    #[test]
    fn detecta_ciclo() {
        let c = cfg(r#"
            [projects.a]
            path = "a"
            tasks.x = { cmd = ["x"], depends_on = ["y"] }
            tasks.y = { cmd = ["x"], depends_on = ["x"] }
        "#);
        let e = plan(&c, &s(&["x"]), &[], &[]).unwrap_err();
        assert!(e.to_string().contains("ciclo"));
    }

    #[test]
    fn rejeita_chave_errada() {
        assert!(Config::parse("[projects.a]\npath='a'\ntasks.x={cmd=['x'],depend_on=[]}").is_err());
    }
}
