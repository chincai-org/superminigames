//! Release-readiness checks: policy, CI wiring and workspace invariants
//! (T-WSP-*, T-VER-*, T-SEC-8; T8.7).
//!
//! These tests do not touch the network or the database. They run the policy
//! scripts CI runs and read the workflow files, so a broken script or a
//! dropped CI step fails `cargo test` before release.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_repo_file(relative: &str) -> String {
    let path = repo_root().join(relative);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn run_bash(script: &str) -> (bool, String, String) {
    let root = repo_root();
    let output = Command::new("bash")
        .arg(root.join(script))
        .current_dir(&root)
        .output()
        .unwrap_or_else(|error| panic!("run {script}: {error}"));
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn dependency_names(manifest: &str) -> Vec<String> {
    let mut in_dependencies = false;
    let mut names = Vec::new();
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_dependencies = matches!(
                line,
                "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]"
            ) || line.starts_with("[dependencies.")
                || line.starts_with("[target.");
            continue;
        }
        if !in_dependencies || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, _)) = line.split_once('=') {
            names.push(name.trim().to_owned());
        }
    }
    names
}

fn verus_manifests(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
    {
        let entry = entry.expect("directory entry");
        let path = entry.path();
        let name = entry.file_name();
        if name == "target" || name == ".git" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            verus_manifests(&path, found);
        } else if name == "Cargo.toml" {
            let text = fs::read_to_string(&path).expect("read manifest");
            if text.contains("[package.metadata.verus]") {
                found.push(path);
            }
        }
    }
}

/// TEST: T-WSP-1
/// REQ: WSP-3, WSP-6, PRO-4, STO-1, VER-11
#[test]
fn t_wsp_1_ci_dependency_check_and_wasm_build() {
    let (ok, stdout, stderr) = run_bash("scripts/check-deps.sh");
    assert!(
        ok,
        "scripts/check-deps.sh failed: stdout={stdout} stderr={stderr}"
    );
    assert!(stdout.contains("check-deps: OK"), "stdout={stdout}");

    let ci = read_repo_file(".github/workflows/ci.yml");
    assert!(
        ci.contains("bash scripts/check-deps.sh"),
        "CI must run the dependency check"
    );
    assert!(
        ci.contains("cargo build -p superminigames-core -p superminigames-protocol --target wasm32-unknown-unknown"),
        "CI must build core and protocol for wasm32"
    );
    assert!(!ci.contains("continue-on-error"), "CI checks must block");
}

/// TEST: T-WSP-2
/// REQ: WSP-9, WSP-1, WSP-5
#[test]
fn t_wsp_2_game_crates_are_independent_and_core_has_no_rules() {
    let games_dir = repo_root().join("crates/games");
    let mut game_crates = Vec::new();
    for entry in fs::read_dir(&games_dir).expect("read games directory") {
        let entry = entry.expect("game directory entry");
        if entry.path().is_dir() {
            game_crates.push(entry.file_name());
        }
    }
    assert_eq!(game_crates.len(), 5, "the five initial game crates");
    for game in &game_crates {
        let name = game.to_string_lossy();
        let manifest = read_repo_file(&format!("crates/games/{name}/Cargo.toml"));
        let deps = dependency_names(&manifest);
        for dep in &deps {
            assert!(
                !dep.starts_with("superminigames-games-"),
                "{name} must not depend on another game crate: {dep}"
            );
            assert!(
                !matches!(
                    dep.as_str(),
                    "superminigames-engine"
                        | "superminigames-server"
                        | "superminigames-protocol"
                        | "tokio"
                ),
                "{name} must not depend on {dep}"
            );
        }
    }

    // WSP-5/WSP-9: `core` holds types, the `Game` trait, thin scoring
    // adapters and RNG helpers only. Its module list is the structural proof.
    let core_lib = read_repo_file("crates/core/src/lib.rs");
    let declared: Vec<&str> = core_lib
        .lines()
        .filter_map(|line| line.trim().strip_prefix("pub mod "))
        .map(|rest| rest.trim_end_matches(';'))
        .collect();
    let mut sorted = declared.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        vec![
            "config",
            "error",
            "game",
            "ids",
            "outcome",
            "rng",
            "scoring",
            "test_support"
        ],
        "core declares only the Game-trait scaffolding modules (no rules, draw or clock module)"
    );
    for module in &declared {
        let file = repo_root().join(format!("crates/core/src/{module}.rs"));
        let dir = repo_root().join(format!("crates/core/src/{module}"));
        assert!(
            file.is_file() || dir.is_dir(),
            "core module {module} has a source file"
        );
    }
}

/// TEST: T-VER-1
/// REQ: VER-17
#[test]
fn t_ver_1_ci_scans_logic_for_unapproved_verus_escape_hatches() {
    let (ok, stdout, stderr) = run_bash("scripts/check-verus-escapes.sh");
    assert!(
        ok,
        "scripts/check-verus-escapes.sh failed: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stdout.contains("check-verus-escapes: OK"),
        "stdout={stdout}"
    );

    let ci = read_repo_file(".github/workflows/ci.yml");
    assert!(ci.contains("bash scripts/check-verus-escapes.sh"));
    assert!(!ci.contains("continue-on-error"));
}

/// TEST: T-VER-2
/// REQ: VER-12, VER-17, VER-14
#[test]
fn t_ver_2_ci_verifies_logic_and_blocks_on_failure() {
    let ci = read_repo_file(".github/workflows/ci.yml");
    assert!(
        ci.contains("cargo verus verify -p superminigames-logic"),
        "CI must verify logic with Verus"
    );
    assert!(
        ci.contains("pull_request:") && ci.contains("push:"),
        "CI must run on every PR and push"
    );
    assert!(
        !ci.contains("continue-on-error") && !ci.contains("paths-ignore"),
        "the Verus step must block on failure and must not skip logic changes"
    );
    let logic_manifest = read_repo_file("crates/logic/Cargo.toml");
    assert!(logic_manifest.contains("[package.metadata.verus]"));
    assert!(logic_manifest.contains("verify = true"));
}

/// TEST: T-VER-3
/// REQ: VER-20, VER-21
#[test]
fn t_ver_3_every_ver_21_fuzz_target_exists_and_runs_nightly() {
    let spec = read_repo_file("spec/SPEC.md");
    let Some(start) = spec.find("- VER-21:") else {
        panic!("SPEC.md has no VER-21 section");
    };
    let rest = &spec[start..];
    let Some(end) = rest.find("- VER-22:") else {
        panic!("SPEC.md has no VER-22 line after VER-21");
    };
    let section = &rest[..end];

    let mut rows: Vec<(String, String)> = Vec::new();
    for line in section.lines() {
        let line = line.trim();
        if !line.starts_with("| `") {
            continue;
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let target = cells
            .get(1)
            .and_then(|cell| cell.strip_prefix('`'))
            .and_then(|cell| cell.strip_suffix('`'))
            .unwrap_or_else(|| panic!("VER-21 row has no target: {line}"));
        let crate_cell = cells.get(2).copied().unwrap_or_default();
        let game_crate = target == "game_action_<game>";
        let crate_dir = if game_crate {
            String::new()
        } else {
            crate_cell.replace('`', "")
        };
        rows.push((target.to_owned(), crate_dir));
    }
    assert!(!rows.is_empty(), "VER-21 table rows parsed");

    let nightly = read_repo_file(".github/workflows/nightly.yml");
    assert!(
        nightly.contains("-max_total_time=600"),
        "nightly fuzz budget"
    );

    let mut checked = Vec::new();
    for (target, crate_dir) in rows {
        if target == "game_action_<game>" {
            let games_dir = repo_root().join("crates/games");
            for entry in fs::read_dir(&games_dir).expect("read games directory") {
                let entry = entry.expect("game entry");
                if !entry.path().is_dir() {
                    continue;
                }
                let game = entry.file_name().to_string_lossy().into_owned();
                check_fuzz_target(
                    &format!("crates/games/{game}"),
                    &format!("game_action_{game}"),
                    &nightly,
                    &mut checked,
                );
            }
        } else {
            let crate_path = match crate_dir.as_str() {
                "core" => "crates/core",
                "protocol" => "crates/protocol",
                "engine" => "crates/engine",
                "server" => "crates/server",
                other => panic!("unknown VER-21 crate {other} for {target}"),
            };
            check_fuzz_target(crate_path, &target, &nightly, &mut checked);
        }
    }
    assert_eq!(checked.len(), 11, "VER-21 has 11 concrete targets");
}

fn check_fuzz_target(crate_path: &str, target: &str, nightly: &str, checked: &mut Vec<String>) {
    let manifest = read_repo_file(&format!("{crate_path}/fuzz/Cargo.toml"));
    assert!(
        manifest.contains(&format!("name = \"{target}\"")),
        "{crate_path}/fuzz/Cargo.toml must define binary {target}"
    );
    let source = repo_root().join(format!("{crate_path}/fuzz/fuzz_targets/{target}.rs"));
    assert!(
        source.is_file(),
        "missing fuzz target source {}",
        source.display()
    );
    assert!(
        nightly.contains(&format!("target: {target}")),
        "nightly.yml must run {target}"
    );
    checked.push(target.to_owned());
}

/// TEST: T-VER-4
/// REQ: VER-18
#[test]
fn t_ver_4_every_logic_clause_carries_a_requirement_id() {
    let (ok, stdout, stderr) = run_bash("scripts/check-clause-ids.sh");
    assert!(
        ok,
        "scripts/check-clause-ids.sh failed: stdout={stdout} stderr={stderr}"
    );
    assert!(stdout.contains("check-clause-ids: OK"), "stdout={stdout}");
    let ci = read_repo_file(".github/workflows/ci.yml");
    assert!(ci.contains("bash scripts/check-clause-ids.sh"));
}

/// TEST: T-VER-5
/// REQ: VER-1, VER-2, VER-22
#[test]
fn t_ver_5_game_rule_change_runs_only_hooks_and_that_games_fuzz_target() {
    let root = repo_root();
    let scope = root.join("scripts/scope.py");
    let games_dir = root.join("crates/games");
    for entry in fs::read_dir(&games_dir).expect("read games directory") {
        let entry = entry.expect("game entry");
        if !entry.path().is_dir() {
            continue;
        }
        let game = entry.file_name().to_string_lossy().into_owned();
        let path = format!("crates/games/{game}/src/rules.rs");
        let output = Command::new("python3")
            .arg(&scope)
            .arg(&path)
            .current_dir(&root)
            .output()
            .expect("run scripts/scope.py");
        assert!(
            output.status.success(),
            "scope.py failed for {path}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            lines,
            vec!["hooks", format!("fuzz:game_action_{game}").as_str()],
            "a game-rules edit runs hooks and that game's fuzz target only: {path}"
        );
    }

    let output = Command::new("python3")
        .arg(&scope)
        .arg("crates/logic/src/points.rs")
        .current_dir(&root)
        .output()
        .expect("run scripts/scope.py for logic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.lines().any(|line| line == "verus"),
        "logic change runs Verus"
    );
    assert!(
        !stdout.lines().any(|line| line == "bench"),
        "no benchmarks for routine edits"
    );
}

/// TEST: T-VER-6
/// REQ: VER-10
#[test]
fn t_ver_6_only_logic_declares_verus_metadata() {
    let mut found = Vec::new();
    verus_manifests(&repo_root().join("crates"), &mut found);
    verus_manifests(&repo_root().join("tools"), &mut found);
    verus_manifests(&repo_root().join("apps"), &mut found);
    assert_eq!(
        found.len(),
        1,
        "only one crate may opt in to Verus: {found:?}"
    );
    let logic = found[0]
        .strip_prefix(repo_root())
        .expect("manifest under repo root")
        .to_string_lossy()
        .into_owned();
    assert_eq!(logic, "crates/logic/Cargo.toml");
    assert!(
        fs::read_to_string(&found[0])
            .expect("read logic manifest")
            .contains("verify = true")
    );
}

/// TEST: T-SEC-8
/// REQ: SEC-13
#[test]
fn t_sec_8_ci_runs_cargo_deny_and_cargo_audit() {
    let ci = read_repo_file(".github/workflows/ci.yml");
    assert!(
        ci.contains("EmbarkStudios/cargo-deny-action"),
        "cargo-deny in CI"
    );
    assert!(
        ci.contains("tool: cargo-audit"),
        "cargo-audit installed in CI"
    );
    assert!(ci.contains("run: cargo audit"), "cargo-audit runs in CI");
    assert!(
        !ci.contains("continue-on-error"),
        "supply-chain checks must block"
    );
    assert!(repo_root().join("deny.toml").is_file());
    assert!(repo_root().join("Cargo.lock").is_file());
}
