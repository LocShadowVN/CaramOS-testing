#![forbid(unsafe_code)]

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::tempdir;
use thiserror::Error;

pub const PACKAGE: &str = "printer-driver-captdriver";
pub const MISSING_REF: &str = "-";

pub const WATCHED_REPOS: &[(&str, &str)] = &[
    ("mounaiban", "https://github.com/mounaiban/captdriver.git"),
    ("valdikss", "https://github.com/ValdikSS/captdriver.git"),
    ("agalakhov", "https://github.com/agalakhov/captdriver.git"),
    (
        "openprinting",
        "https://github.com/OpenPrinting/captdriver.git",
    ),
];

pub type RefState = BTreeMap<(String, String), String>;

#[derive(Debug, Error)]
pub enum UpstreamError {
    #[error("{0}")]
    Message(String),
    #[error("Lỗi IO: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Default)]
pub struct MakefilePins {
    pub url: String,
    pub branch: String,
    pub commit: String,
}

pub fn parse_makefile_pins(content: &str) -> MakefilePins {
    let mut pins = MakefilePins::default();
    for line in content.lines() {
        if let Some(v) = line.strip_prefix("UPSTREAM_URL := ") {
            pins.url = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("UPSTREAM_BRANCH := ") {
            pins.branch = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("UPSTREAM_COMMIT := ") {
            pins.commit = v.trim().to_string();
        }
    }
    pins
}

pub fn set_makefile_var(content: &str, name: &str, value: &str) -> Result<String, UpstreamError> {
    let prefix = format!("{} := ", name);
    let mut count = 0usize;
    let mut out = Vec::new();
    for line in content.lines() {
        if line.starts_with(&prefix) {
            out.push(format!("{}{}", prefix, value));
            count += 1;
        } else {
            out.push(line.to_string());
        }
    }
    if count != 1 {
        return Err(UpstreamError::Message(format!(
            "Makefile: cần đúng 1 dòng '{} := ...', tìm thấy {}",
            name, count
        )));
    }
    Ok(format!("{}\n", out.join("\n")))
}

pub fn parse_snapshot(content: &str) -> RefState {
    let mut state = BTreeMap::new();
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let mut parts = t.split_whitespace();
        if let (Some(name), Some(r), Some(commit)) = (parts.next(), parts.next(), parts.next()) {
            state.insert((name.to_string(), r.to_string()), commit.to_string());
        }
    }
    state
}

pub fn render_snapshot(state: &RefState) -> String {
    let mut lines = vec![
        "# Upstream captdriver as last reviewed: make check-upstream compares, make record-upstream rewrites.".to_string(),
        "# repository ref commit (- -: the repository does not exist)".to_string(),
    ];
    for ((name, r), commit) in state {
        lines.push(format!("{} {} {}", name, r, commit));
    }
    format!("{}\n", lines.join("\n"))
}

fn web_url(url: &str) -> &str {
    url.strip_suffix(".git").unwrap_or(url)
}

fn is_tracked_ref(r: &str) -> bool {
    if r.starts_with("refs/heads/") || r.starts_with("refs/tags/") {
        return true;
    }
    if let Some(rest) = r.strip_prefix("refs/pull/") {
        if let Some(num) = rest.strip_suffix("/head") {
            return !num.is_empty() && num.chars().all(|c| c.is_ascii_digit());
        }
    }
    false
}

fn ref_link(url: &str, r: &str, old: Option<&str>, new: Option<&str>) -> String {
    let base = web_url(url);
    if let Some(rest) = r.strip_prefix("refs/pull/") {
        if let Some(num) = rest.strip_suffix("/head") {
            if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                return format!("{}/pull/{}", base, num);
            }
        }
    }
    if let (Some(o), Some(n)) = (old, new) {
        return format!(
            "{}/compare/{}...{}",
            base,
            &o[..o.len().min(12)],
            &n[..n.len().min(12)]
        );
    }
    let short = r
        .strip_prefix("refs/heads/")
        .or_else(|| r.strip_prefix("refs/tags/"))
        .unwrap_or(r);
    format!("{}/tree/{}", base, short)
}

pub fn diff_states(
    before: &RefState,
    now: &RefState,
    watched: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut keys: BTreeSet<&(String, String)> = BTreeSet::new();
    keys.extend(before.keys());
    keys.extend(now.keys());

    let mut lines = Vec::new();
    for key in keys {
        let old = before.get(key).map(String::as_str);
        let new = now.get(key).map(String::as_str);
        if old == new {
            continue;
        }
        let (name, r) = key;
        let url = watched.get(name).map(String::as_str).unwrap_or("");
        let missing_key = (name.clone(), MISSING_REF.to_string());
        if r == MISSING_REF {
            let verb = if new.is_none() {
                "exists now"
            } else {
                "is gone"
            };
            lines.push(format!(
                "{}: the repository {}: {}",
                name,
                verb,
                web_url(url)
            ));
        } else if before.contains_key(&missing_key) || now.contains_key(&missing_key) {
            continue;
        } else if let (None, Some(n)) = (old, new) {
            lines.push(format!(
                "{}: new {} at {}: {}",
                name,
                r,
                &n[..n.len().min(7)],
                ref_link(url, r, None, Some(n))
            ));
        } else if let (Some(o), None) = (old, new) {
            lines.push(format!(
                "{}: {} is gone (was {})",
                name,
                r,
                &o[..o.len().min(7)]
            ));
        } else if let (Some(o), Some(n)) = (old, new) {
            lines.push(format!(
                "{}: {} moved {} -> {}: {}",
                name,
                r,
                &o[..o.len().min(7)],
                &n[..n.len().min(7)],
                ref_link(url, r, Some(o), Some(n))
            ));
        }
    }
    lines
}

pub fn next_upstream_version(current_upstream: &str, date: &str, short_sha: &str) -> String {
    if let Some((base, _)) = current_upstream.split_once("~git") {
        format!("{}~git{}.{}", base, date, short_sha)
    } else {
        format!("{}+git{}.{}", current_upstream, date, short_sha)
    }
}

pub fn watched_with(url: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut found = false;
    for (name, u) in WATCHED_REPOS {
        if *u == url {
            found = true;
        }
        map.insert((*name).to_string(), (*u).to_string());
    }
    if !found && !url.is_empty() {
        map.insert("pinned".to_string(), url.to_string());
    }
    map
}

fn run_git(args: &[&str], cwd: Option<&Path>) -> Result<String, UpstreamError> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("TZ", "UTC");
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd.output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(UpstreamError::Message(format!(
            "git {}: {}",
            args.first().copied().unwrap_or(""),
            if err.is_empty() {
                format!("exit {:?}", out.status.code())
            } else {
                err
            }
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn ls_remote_refs(url: &str) -> Result<Option<BTreeMap<String, String>>, UpstreamError> {
    let out = Command::new("git")
        .args(["ls-remote", url])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("could not read Username") || err.contains("Repository not found") {
            return Ok(None);
        }
        let last = err.lines().last().unwrap_or("git ls-remote failed").trim();
        return Err(UpstreamError::Message(format!("{}: {}", url, last)));
    }
    let mut refs = BTreeMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some((commit, r)) = line.split_once('\t') {
            if is_tracked_ref(r) {
                refs.insert(r.to_string(), commit.to_string());
            }
        }
    }
    Ok(Some(refs))
}

pub fn fetch_current_state(watched: &BTreeMap<String, String>) -> Result<RefState, UpstreamError> {
    let mut state = BTreeMap::new();
    for (name, url) in watched {
        match ls_remote_refs(url)? {
            None => {
                state.insert(
                    (name.clone(), MISSING_REF.to_string()),
                    MISSING_REF.to_string(),
                );
            }
            Some(refs) => {
                for (r, commit) in refs {
                    state.insert((name.clone(), r), commit);
                }
            }
        }
    }
    Ok(state)
}

pub fn run_check(
    pkg_root: &Path,
    url: &str,
    branch: &str,
    commit: &str,
) -> Result<i32, UpstreamError> {
    let watched = watched_with(url);
    let now = fetch_current_state(&watched)?;
    let pinned_name = watched
        .iter()
        .find(|(_, u)| u.as_str() == url)
        .map(|(n, _)| n.clone())
        .unwrap_or_else(|| "pinned".to_string());
    let head = now
        .get(&(pinned_name, format!("refs/heads/{}", branch)))
        .map(String::as_str);
    println!(
        "Pinned: {} {} @ {}",
        web_url(url),
        branch,
        &commit[..commit.len().min(7)]
    );
    match head {
        None => println!("  ! the branch {} is gone upstream", branch),
        Some(h) if h == commit => println!("  {} is still at the pinned commit", branch),
        Some(h) => println!(
            "  ! {} moved to {}: {}/compare/{}...{}",
            branch,
            &h[..h.len().min(7)],
            web_url(url),
            &commit[..commit.len().min(12)],
            &h[..h.len().min(12)]
        ),
    }
    let snap_path = pkg_root.join("upstream-refs.txt");
    let before = fs::read_to_string(&snap_path)
        .map(|s| parse_snapshot(&s))
        .unwrap_or_default();
    if before.is_empty() {
        println!("No reviewed state yet (upstream-refs.txt): run make record-upstream");
        return Ok(1);
    }
    let found = diff_states(&before, &now, &watched);
    if !found.is_empty() {
        println!("Changed since the last review (upstream-refs.txt):");
        for line in &found {
            println!("  {}", line);
        }
    } else {
        println!("Nothing else changed since the last review");
    }
    Ok(if !found.is_empty() || head != Some(commit) {
        1
    } else {
        0
    })
}

pub fn run_record(pkg_root: &Path, url: &str) -> Result<i32, UpstreamError> {
    let watched = watched_with(url);
    let state = fetch_current_state(&watched)?;
    fs::write(pkg_root.join("upstream-refs.txt"), render_snapshot(&state))?;
    println!("Saved the upstream state as reviewed: upstream-refs.txt");
    Ok(0)
}

pub fn run_bump(
    pkg_root: &Path,
    url: &str,
    branch: &str,
    commit_opt: Option<&str>,
    version_opt: Option<&str>,
) -> Result<i32, UpstreamError> {
    let commit = match commit_opt {
        Some(c) if !c.is_empty() => c.to_string(),
        _ => {
            let refs = ls_remote_refs(url)?.unwrap_or_default();
            refs.get(&format!("refs/heads/{}", branch))
                .cloned()
                .ok_or_else(|| {
                    UpstreamError::Message(format!("{} has no branch {}", web_url(url), branch))
                })?
        }
    };
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(UpstreamError::Message(
            "COMMIT must be a full 40-character lowercase hex commit id".to_string(),
        ));
    }
    let makefile_path = pkg_root.join("Makefile");
    let mut makefile = fs::read_to_string(&makefile_path)?;
    let pins = parse_makefile_pins(&makefile);
    if pins.commit == commit && version_opt.is_none() {
        println!("Already pinned to {}: nothing to do", &commit[..7]);
        return Ok(0);
    }

    let cl_out = Command::new("dpkg-parsechangelog")
        .args(["-S", "Version"])
        .current_dir(pkg_root)
        .output()?;
    if !cl_out.status.success() {
        return Err(UpstreamError::Message(
            "dpkg-parsechangelog failed".to_string(),
        ));
    }
    let old_full = String::from_utf8_lossy(&cl_out.stdout).trim().to_string();
    let old_upstream = old_full
        .rsplit_once('-')
        .map(|(lhs, _)| lhs)
        .unwrap_or(&old_full);

    let tmp = tempdir()?;
    let work = tmp.path();
    run_git(&["init", "-q"], Some(work))?;
    run_git(&["fetch", "-q", "--depth", "1", url, &commit], Some(work))?;
    let fetched = run_git(&["rev-parse", "FETCH_HEAD"], Some(work))?
        .trim()
        .to_string();
    if fetched != commit {
        return Err(UpstreamError::Message(format!(
            "{} gave another commit for {}",
            web_url(url),
            commit
        )));
    }
    let date = run_git(
        &[
            "log",
            "-1",
            "--format=%cd",
            "--date=format-local:%Y%m%d",
            "FETCH_HEAD",
        ],
        Some(work),
    )?
    .trim()
    .to_string();
    let version = version_opt
        .map(ToString::to_string)
        .unwrap_or_else(|| next_upstream_version(old_upstream, &date, &commit[..7]));

    let cmp = Command::new("dpkg")
        .args(["--compare-versions", &version, "gt", old_upstream])
        .status()?;
    if !cmp.success() {
        return Err(UpstreamError::Message(format!(
            "{} is not newer than {}; pass --version",
            version, old_upstream
        )));
    }

    let build_dir = pkg_root.join("build");
    fs::create_dir_all(&build_dir)?;
    let orig = build_dir.join(format!("{}_{}.orig.tar.gz", PACKAGE, version));
    let tar_bytes = Command::new("git")
        .args([
            "archive",
            "--format=tar",
            &format!("--prefix={}-{}/", PACKAGE, version),
            "FETCH_HEAD",
        ])
        .current_dir(work)
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .output()?;
    if !tar_bytes.status.success() {
        return Err(UpstreamError::Message("git archive failed".to_string()));
    }
    let mut gz = Command::new("gzip")
        .args(["-n", "-9"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = gz.stdin.take() {
        use std::io::Write;
        stdin.write_all(&tar_bytes.stdout)?;
    }
    let gz_out = gz.wait_with_output()?;
    if !gz_out.status.success() {
        return Err(UpstreamError::Message("gzip failed".to_string()));
    }
    let sha256 = hex::encode(Sha256::digest(&gz_out.stdout));
    fs::write(&orig, &gz_out.stdout)?;

    makefile = set_makefile_var(&makefile, "UPSTREAM_URL", url)?;
    makefile = set_makefile_var(&makefile, "UPSTREAM_BRANCH", branch)?;
    makefile = set_makefile_var(&makefile, "UPSTREAM_COMMIT", &commit)?;
    makefile = set_makefile_var(&makefile, "ORIG_SHA256", &sha256)?;
    fs::write(&makefile_path, makefile)?;

    let owner_repo = web_url(url)
        .strip_prefix("https://github.com/")
        .unwrap_or(web_url(url));
    let dch_status = Command::new("dch")
        .args([
            "--newversion",
            &format!("{}-0caramos1", version),
            "--distribution",
            "trixie",
            "--force-distribution",
            &format!(
                "New upstream snapshot: {}, branch {} at {} ({}).",
                owner_repo,
                branch,
                &commit[..7],
                date
            ),
        ])
        .current_dir(pkg_root)
        .env("DEBFULLNAME", "Vietnam Linux Family")
        .env("DEBEMAIL", "developer@vietnamlinuxfamily.net")
        .status()?;
    if !dch_status.success() {
        return Err(UpstreamError::Message("dch failed".to_string()));
    }
    println!(
        "Pinned {} {} @ {} as {} (sha256 {}...)",
        owner_repo,
        branch,
        &commit[..7],
        version,
        &sha256[..16]
    );
    Ok(0)
}
