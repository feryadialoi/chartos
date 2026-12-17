//! `chartos update` and `chartos uninstall`. Updating runs the repo's own install.sh, so
//! there is one install procedure. A release build knows its version (`CHARTOS_VERSION`, set
//! by the release workflow); a build from source is found in cargo's install record
//! (`.crates.toml` in its install root) instead.

use anyhow::{Context, Result, bail};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const INSTALL_SH: &str = "https://raw.githubusercontent.com/feryadialoi/chartos/main/install.sh";
const LATEST_RELEASE: &str = "https://api.github.com/repos/feryadialoi/chartos/releases/latest";

/// The release this binary is, or `None` for a build from source.
pub const RELEASE: Option<&str> = option_env!("CHARTOS_VERSION");

/// `chartos --version`: the release, or the crate version for a build from source.
pub const VERSION: &str = match RELEASE {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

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

/// The tag of the latest GitHub release, such as `v0.1.3`.
fn latest_release() -> Result<String> {
    let resp = reqwest::blocking::Client::new()
        .get(LATEST_RELEASE)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "chartos")
        .send()
        .context("ask GitHub for the latest chartos release")?;
    if !resp.status().is_success() {
        bail!("GitHub answered {} for the latest chartos release", resp.status());
    }
    let body: serde_json::Value = resp.json().context("read the latest release")?;
    body["tag_name"].as_str().map(str::to_string).context("the latest release has no tag")
}

pub fn update(check: bool, force: bool) -> Result<()> {
    let root = install_root()?;
    let dir = root.join("bin");
    if root.components().any(|c| c.as_os_str() == "target") {
        bail!("{} is a build in a target folder; update the installed chartos instead", dir.display());
    }
    // A build from source is replaced only when it came from GitHub, or with --force.
    let installed = match (RELEASE, origin(&root)) {
        (Some(v), _) => format!("v{v}"),
        (None, Origin::Git(sha)) => format!("a build of {}", &sha[..sha.len().min(7)]),
        (None, Origin::Path(path)) if !force => {
            bail!("chartos was built from the checkout {path}; run ./install.sh there, or `chartos update --force` for the latest release")
        }
        (None, _) if !force => bail!("this chartos was built from source; `chartos update --force` installs the latest release over it"),
        (None, _) => "a build from source".to_string(),
    };
    let latest = latest_release()?;
    if installed == latest && !force {
        println!("chartos is up to date ({latest})");
        return Ok(());
    }
    if check {
        println!("update available: {installed} -> {latest} (run chartos update)");
        return Ok(());
    }
    println!("updating chartos: {installed} -> {latest}");

    let script = reqwest::blocking::Client::new()
        .get(INSTALL_SH)
        .header("User-Agent", "chartos")
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .context("download install.sh")?;
    let mut args = vec!["-s", "--"];
    // Skills are refreshed only where they are already installed.
    if !skill_dirs().is_empty() {
        args.push("--skill");
    }
    // Install over the running chartos, wherever it is.
    let mut sh = Command::new("sh")
        .args(&args)
        .env("CHARTOS_INSTALL_DIR", &dir)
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
    }
}
