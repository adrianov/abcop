//! Inspection logic shared by MCP tools.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::abc::Limits;
use crate::checks::Checks;
use crate::modulesize;
use crate::output::FileResult;
use crate::pipeline;
use crate::walker;

use super::offense;
use super::targets;

pub(crate) struct State {
    pub(crate) limits: Limits,
}

impl Default for State {
    fn default() -> Self {
        Self {
            limits: Limits {
                method: 17.0,
                module: modulesize::MAX_ABC,
                increased: true,
            },
        }
    }
}

pub(crate) fn inspect(
    state: &State,
    targets: Vec<String>,
    source: Option<String>,
) -> Result<String, String> {
    match source {
        Some(code) => Ok(inspect_inline(
            state,
            targets.first().map(String::as_str),
            &code,
        )),
        None => inspect_paths(state, targets),
    }
}

fn inspect_inline(state: &State, path: Option<&str>, code: &str) -> String {
    if path.is_some_and(|p| crate::user_exclude::Excludes::load(&[]).skips(std::path::Path::new(p)))
    {
        return "[]".into();
    }
    offense::offenses_json(
        &pipeline::analyze_src(
            Path::new(path.unwrap_or("example.rb")),
            code.as_bytes(),
            Checks::default(),
            state.limits,
        ),
        state.limits,
    )
}

fn inspect_paths(state: &State, targets: Vec<String>) -> Result<String, String> {
    let files = target_files(&targets)?;
    Ok(pack_offenses(
        &files,
        &files
            .iter()
            .map(|file| {
                (
                    file.display().to_string(),
                    pipeline::analyze_one(file, Checks::default(), state.limits, None, None),
                )
            })
            .collect::<Vec<_>>(),
        state.limits,
    ))
}

fn pack_offenses(targets: &[PathBuf], all: &[(String, FileResult)], limits: Limits) -> String {
    let offense_count: usize = all.iter().map(|(_, r)| finding_count(r)).sum();
    let files: Vec<Value> = all
        .iter()
        .filter(|(_, r)| !r.is_clean())
        .map(|(path, r)| {
            json!({
                "path": path,
                "offenses": offense::to_offenses(r, limits)
            })
        })
        .collect();
    json!({
        "files": files,
        "summary": {
            "target_file_count": targets.len(),
            "offense_count": offense_count
        }
    })
    .to_string()
}

fn finding_count(r: &FileResult) -> usize {
    r.abc.len() + r.used_once.len() + r.never_used.len() + usize::from(r.module_abc.is_some())
}

fn target_files(targets: &[String]) -> Result<Vec<PathBuf>, String> {
    targets::validate_roots(targets)?;
    Ok(walker::collect_files(targets, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_dead_rb() -> (PathBuf, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("abcop_mcp_paths_unit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.rb");
        let b = dir.join("b.rb");
        std::fs::write(&a, "def a\n  x = 1\nend\n").unwrap();
        std::fs::write(&b, "def b\n  y = 1\nend\n").unwrap();
        (dir, a, b)
    }

    #[test]
    fn paths_array_inspects_files() {
        let (dir, a, b) = two_dead_rb();
        let json = inspect(
            &State::default(),
            vec![a.display().to_string(), b.display().to_string()],
            None,
        )
        .unwrap();
        assert!(json.contains("\"target_file_count\":2"), "{json}");
        assert!(json.contains("NeverUsed"), "{json}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Dense enough that module ABC exceeds the production ceiling.
    fn dense_spec_src() -> String {
        let mut src = String::from("RSpec.describe \"Upload\" do\n");
        for name in ["a", "b", "c", "d", "e", "f"] {
            src.push_str(&format!("  it \"{name}\" do\n"));
            for _ in 0..12 {
                src.push_str(
                    "    expect(foo).to eq(1)\n    expect(bar).to eq(2)\n    expect(baz).to eq(3)\n",
                );
            }
            src.push_str("  end\n");
        }
        src.push_str("end\n");
        src
    }

    fn assert_no_module_abc(json: &str) {
        assert!(
            !json.contains("ModuleAbcSize"),
            "MCP must drop ModuleAbcSize on specs: {json}"
        );
    }

    fn write_dense_spec() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("abcop_mcp_spec_path_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("spec/services/upload_animations_spec.rb");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, dense_spec_src()).unwrap();
        (dir, file)
    }

    #[test]
    fn path_inspect_drops_module_abc_on_specs() {
        let (dir, file) = write_dense_spec();
        assert_no_module_abc(
            &inspect(&State::default(), vec![file.display().to_string()], None).unwrap(),
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inline_inspect_drops_module_abc_on_specs() {
        assert_no_module_abc(
            &inspect(
                &State::default(),
                vec!["spec/services/upload_animations_spec.rb".into()],
                Some(dense_spec_src()),
            )
            .unwrap(),
        );
    }
}
