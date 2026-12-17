//! `chartos update` and `chartos uninstall`. Updating runs the repo's own install.sh,
//! so there is one install procedure; both read cargo's install record (`.crates.toml`
//! in the install root) to learn how chartos was installed.

use anyhow::{Context, Result, bail};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const INSTALL_SH: &str = "https://raw.githubusercontent.com/feryadialoi/chartos/main/install.sh";
const LATEST_SHA: &str = "https://api.github.com/repos/feryadialoi/chartos/commits/main";

/// How the running chartos was installed, from cargo's record.
#[derive(Debug, PartialEq)]
enum Origin {
    /// `cargo install --git`, at this commit.
    Git(String),
    /// `cargo install --path`, from this checkout.
    Path(String),
    /// Not in cargo's record: a build in `target/` or a copied binary.
    Unknown,
}

/// The cargo install root of the running binary (`<root>/bin/chartos`).
fn install_root() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("find the running chartos")?;
    let exe = exe.canonicalize().unwrap_or(exe);
    Ok(exe.parent().and_then(Path::parent).context("chartos is not in a bin folder")?.to_path_buf())
}

fn origin(root: &Path) -> Origin {
    std::fs::read_to_string(root.join(".crates.toml")).map_or(Origin::Unknown, |t| parse_origin(&t))
}

/// Reads `"chartos 0.1.0 (git+https://...?branch=main#<sha>)" = ["chartos"]`.
fn parse_origin(crates_toml: &str) -> Origin {
    let Some(line) = crates_toml.lines().find(|l| l.starts_with("\"chartos ")) else { return Origin::Unknown };
    let Some(src) = line.split_once('(').and_then(|(_, rest)| rest.split_once(')')).map(|(s, _)| s) else {
        return Origin::Unknown;
    };
    if let Some(git) = src.strip_prefix("git+") {
        return Origin::Git(git.rsplit_once('#').map_or("", |(_, sha)| sha).to_string());
    }
    match src.strip_prefix("path+file://") {
        Some(path) => Origin::Path(path.to_string()),
        None => Origin::Unknown,
    }
}

/// The skill folders that hold the chartos skill.
fn skill_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return vec![] };
    [".claude/skills/chartos", ".agents/skills/chartos"]
        .iter()
        .map(|d| home.join(d))
        .filter(|d| d.join("SKILL.md").is_file())
        .collect()
}

fn latest_sha() -> Result<String> {
    let resp = reqwest::blocking::Client::new()
        .get(LATEST_SHA)
        .header("Accept", "application/vnd.github.sha")
        .header("User-Agent", "chartos")
        .send()
        .context("ask GitHub for the latest chartos commit")?;
    if !resp.status().is_success() {
        bail!("GitHub answered {} for the latest chartos commit", resp.status());
    }
    Ok(resp.text()?.trim().to_string())
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

pub fn update(check: bool, force: bool) -> Result<()> {
    let root = install_root()?;
    let installed = match origin(&root) {
        Origin::Git(sha) => sha,
        Origin::Path(path) if !force => {
            bail!("chartos was built from the checkout {path}; run ./install.sh there, or `chartos update --force` to install from GitHub")
        }
        Origin::Unknown if !force => {
            bail!("{} is not a cargo install of chartos; install with install.sh, or pass --force", root.display())
        }
        _ => String::new(),
    };
    let latest = latest_sha()?;
    if installed == latest && !force {
        println!("chartos is up to date ({})", short(&latest));
        return Ok(());
    }
    let from = if installed.is_empty() { "this build".to_string() } else { short(&installed).to_string() };
    if check {
        println!("update available: {from} -> {} (run chartos update)", short(&latest));
        return Ok(());
    }
    println!("updating chartos: {from} -> {}", short(&latest));

    let script = reqwest::blocking::Client::new()
        .get(INSTALL_SH)
        .header("User-Agent", "chartos")
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .context("download install.sh")?;
    let mut args = vec!["-s", "--"];
    // Skills are refreshed only where they are already installed.
    let skills = skill_dirs();
    if !skills.is_empty() {
        args.push("--skill");
    }
    // Install into the same root the running chartos came from.
    let mut sh = Command::new("sh")
        .args(&args)
        .env("CARGO_INSTALL_ROOT", &root)
        .stdin(Stdio::piped())
        .spawn()
        .context("run sh")?;
    sh.stdin.take().context("sh stdin")?.write_all(script.as_bytes())?;
    let status = sh.wait()?;
    if !status.success() {
        bail!("install.sh failed ({status}); chartos is unchanged");
    }
    Ok(())
}

pub fn uninstall(yes: bool) -> Result<()> {
    let root = install_root()?;
    let exe = root.join("bin").join("chartos");
    if root.components().any(|c| c.as_os_str() == "target") {
        bail!("{} is a build in a target folder; uninstall the installed chartos instead", exe.display());
    }
    let cargo_install = origin(&root) != Origin::Unknown;
    let skills = skill_dirs();

    println!("This removes:");
    println!("  {}", exe.display());
    for d in &skills {
        println!("  {}", d.display());
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("not a terminal to confirm in; pass --yes");
        }
        print!("Remove? [y/N] ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            println!("Nothing removed.");
            return Ok(());
        }
    }

    for d in &skills {
        std::fs::remove_dir_all(d).with_context(|| format!("remove {}", d.display()))?;
        println!("removed {}", d.display());
    }
    // cargo also drops chartos from its install record; without cargo, delete the file.
    let by_cargo = cargo_install
        && Command::new("cargo")
            .args(["uninstall", "chartos", "--root"])
            .arg(&root)
            .status()
            .is_ok_and(|s| s.success());
    if !by_cargo {
        std::fs::remove_file(&exe).with_context(|| format!("remove {}", exe.display()))?;
        println!("removed {}", exe.display());
    }
    println!("chartos is uninstalled. Kitty images it left in the terminal go when the terminal is closed.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cargo_install_record() {
        let git = r#"[v1]
"other 1.0.0 (registry+https://github.com/rust-lang/crates.io-index)" = ["other"]
"chartos 0.1.0 (git+https://github.com/feryadialoi/chartos?branch=main#30a92f749aa7bec7dfcec888d27ddcb93a78f644)" = ["chartos"]
"#;
        assert_eq!(parse_origin(git), Origin::Git("30a92f749aa7bec7dfcec888d27ddcb93a78f644".into()));
        let path = r#""chartos 0.1.0 (path+file:///Users/x/chartos)" = ["chartos"]"#;
        assert_eq!(parse_origin(path), Origin::Path("/Users/x/chartos".into()));
        assert_eq!(parse_origin("[v1]\n"), Origin::Unknown);
        assert_eq!(short("30a92f749aa7"), "30a92f7");
    }
}
