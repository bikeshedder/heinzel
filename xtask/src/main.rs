//! Code generators for `heinzel-hass`.
//!
//! ```text
//! cargo xtask generate [--prerelease] <ha-core>   # rewrite all generated regions in crates/heinzel-hass/src/
//! cargo xtask check [--prerelease] <ha-core>      # fail if a region is out of date
//! ```
//!
//! `<ha-core>` is a local checkout of the latest `home-assistant/core` release
//! tag. Beta and dev checkouts are refused unless `--prerelease` is given,
//! which is meant for comparing only.

mod generate;
mod platforms;
mod python;
mod region;

use std::{
    error::Error,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<bool, Box<dyn Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let prerelease = args.iter().any(|arg| arg == "--prerelease");
    args.retain(|arg| arg != "--prerelease");
    let (write, ha_core) = match args.as_slice() {
        [command, ha_core] if command == "generate" => (true, Path::new(ha_core)),
        [command, ha_core] if command == "check" => (false, Path::new(ha_core)),
        _ => return Err("usage: cargo xtask (generate|check) [--prerelease] <ha-core>".into()),
    };
    if !ha_core.join("homeassistant/components/mqtt").is_dir() {
        return Err(format!(
            "{} is not a home-assistant/core checkout",
            ha_core.display()
        )
        .into());
    }
    let version = ha_version(&fs::read_to_string(ha_core.join("homeassistant/const.py"))?)?;
    println!("Home Assistant {version}");
    if !is_release(&version) && !prerelease {
        return Err(format!(
            "{version} is not a release; check out the latest release tag, \
             or pass --prerelease to compare against it"
        )
        .into());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no parent directory")?
        .to_owned();
    let mut up_to_date = true;
    for path in rust_files(&root.join("crates/heinzel-hass/src"))? {
        let src = fs::read_to_string(&path)?;
        if !src.contains("// @generated begin ") {
            continue;
        }
        let generated = region::replace(&src, |args| generate::region(ha_core, args))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let formatted = rustfmt(&generated)?;
        if formatted == src {
            continue;
        }
        let relative = path.strip_prefix(&root).unwrap_or(&path).display();
        if write {
            fs::write(&path, formatted)?;
            println!("updated {relative}");
        } else {
            println!("out of date: {relative}");
            up_to_date = false;
        }
    }
    Ok(up_to_date)
}

/// Reads `MAJOR_VERSION.MINOR_VERSION.PATCH_VERSION` from
/// `homeassistant/const.py`, e.g. `2026.11.3` or `2026.12.0b2`.
fn ha_version(const_py: &str) -> Result<String, Box<dyn Error>> {
    let value = |name: &str| -> Result<String, Box<dyn Error>> {
        let line = const_py
            .lines()
            .find(|line| line.starts_with(&format!("{name}: Final = ")))
            .ok_or_else(|| format!("{name} not found in const.py"))?;
        let value = line.split_once(" = ").map_or("", |(_, value)| value).trim();
        Ok(python::string_literal(value).unwrap_or_else(|| value.to_owned()))
    };
    Ok(format!(
        "{}.{}.{}",
        value("MAJOR_VERSION")?,
        value("MINOR_VERSION")?,
        value("PATCH_VERSION")?
    ))
}

/// Whether `version` is a release: digits and dots only (no `b0`, `.dev0`).
fn is_release(version: &str) -> bool {
    version
        .split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

fn rust_files(dir: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            files.extend(rust_files(&path)?);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn rustfmt(src: &str) -> Result<String, Box<dyn Error>> {
    let mut child = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(src.as_bytes())?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(format!(
            "rustfmt failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_version() {
        let const_py = "MAJOR_VERSION: Final = 2026\nMINOR_VERSION: Final = 12\n\
                        PATCH_VERSION: Final = \"0b2\"\n";
        assert_eq!(ha_version(const_py).unwrap(), "2026.12.0b2");
        assert!(ha_version("MAJOR_VERSION: Final = 2026\n").is_err());
    }

    #[test]
    fn release_versions() {
        assert!(is_release("2026.11.3"));
        assert!(!is_release("2026.12.0b2"));
        assert!(!is_release("2027.1.0.dev0"));
    }
}
