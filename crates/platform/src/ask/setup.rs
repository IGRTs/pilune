//! Installs Cursor CLI and Command Code and signs in to them, from Settings.
//! The result of `status` contains an email address: it is only read to know whether someone is signed in, and never
//! saved or sent.
use crate::repos::{find_in_path, run_hidden_output};
use pilune_core::{
    ask::{Setup, cursor_signed_in, node_major},
    config::Provider,
    settings::CliSetupJob as Job,
    t,
};
use std::{
    env,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::System::Threading::{CREATE_NEW_CONSOLE, CREATE_NO_WINDOW};

const CHECK_TIMEOUT: Duration = Duration::from_secs(40);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
const NODE_TIMEOUT: Duration = Duration::from_secs(900);
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);
const NODE_NEEDED: u32 = 22;

/// Only one tool is installed or signed in at a time.
static BUSY: AtomicBool = AtomicBool::new(false);

struct Busy;
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

fn under(var: &str, rest: &str) -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os(var)?).join(rest))
}

/// A running Pilune does not see the new PATH, so it also looks where the installers put their files.
pub fn find_cli(provider: Provider) -> Option<PathBuf> {
    let (name, known) = match provider {
        Provider::Cursor => ("cursor-agent", under("LOCALAPPDATA", r"cursor-agent\cursor-agent.cmd")),
        Provider::CommandCode => ("commandcode", under("APPDATA", r"npm\commandcode.cmd")),
        _ => return None,
    };
    crate::quota::find(name).or_else(|| known.filter(|p| p.is_file()))
}

/// The PATH for the child process, with the places where Node.js and npm were just installed.
pub fn child_path() -> String {
    let mut dirs: Vec<PathBuf> = env::var_os("PATH").map(|p| env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend([under("ProgramFiles", "nodejs"), under("APPDATA", "npm")].into_iter().flatten());
    env::join_paths(dirs).unwrap_or_default().to_string_lossy().into_owned()
}

fn find_node_tool(name: &str, ext: &str) -> Option<PathBuf> {
    find_in_path(name, &[ext])
        .or_else(|| under("ProgramFiles", &format!(r"nodejs\{name}.{ext}")).filter(|p| p.is_file()))
}

fn node_ok() -> bool {
    find_node_tool("node", "exe")
        .and_then(|node| run_hidden_output(&node, &["--version"], None, &[], CHECK_TIMEOUT, None))
        .and_then(|out| node_major(String::from_utf8_lossy(&out.stdout).trim()))
        .is_some_and(|major| major >= NODE_NEEDED)
}

pub fn run(provider: Provider, job: Job) -> Setup {
    if job == Job::Check {
        return check(provider);
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return Setup::Failed(t!("Đang cài hoặc đăng nhập một công cụ khác.", "Another tool is being installed or signed in."));
    }
    let _busy = Busy;
    match job {
        Job::Check => check(provider),
        Job::Install => install(provider),
        Job::InstallNode => install_node(provider),
        Job::SignIn => sign_in(provider),
    }
}

fn check(provider: Provider) -> Setup {
    let Some(path) = find_cli(provider) else { return Setup::Missing };
    if provider == Provider::CommandCode && !node_ok() {
        return Setup::NeedsNode;
    }
    let search = child_path();
    let out = run_hidden_output(&path, &["status"], None, &[("PATH", &search)], CHECK_TIMEOUT, None);
    match (provider, out) {
        // cursor-agent always ends with code 0.
        (Provider::Cursor, Some(out)) if out.code == Some(0) => {
            if cursor_signed_in(&String::from_utf8_lossy(&out.stdout)) { Setup::Ready } else { Setup::SignedOut }
        }
        (Provider::CommandCode, Some(out)) if out.code == Some(0) => Setup::Ready,
        (Provider::CommandCode, Some(out)) if out.code == Some(1) => Setup::SignedOut,
        _ => Setup::Failed(t!("Không kiểm tra được công cụ này.", "Could not check this tool.")),
    }
}

fn install(provider: Provider) -> Setup {
    let search = child_path();
    if provider != Provider::CommandCode {
        return Setup::Failed(t!("Không thể xác minh bộ cài Cursor CLI. Hãy cài từ cursor.com rồi thử lại.", "Cannot verify Cursor CLI. Install it from cursor.com and retry."));
    }
    let done = {
        // Without Node.js it says so, and the user confirms that on its own.
        if !node_ok() {
            return Setup::NeedsNode;
        }
        find_node_tool("npm", "cmd").and_then(|npm| {
            let args = ["i", "-g", "--ignore-scripts", "--registry=https://registry.npmjs.org/", "--strict-ssl=true", "command-code@latest"];
            run_hidden_output(&npm, &args, None, &[("PATH", &search)], INSTALL_TIMEOUT, None)
        })
    };
    if done.is_none_or(|out| out.code != Some(0)) || find_cli(provider).is_none() {
        return Setup::Failed(t!("Cài không thành công. Hãy kiểm tra mạng rồi thử lại.", "Install failed. Check your connection and try again."));
    }
    check(provider)
}

fn install_node(provider: Provider) -> Setup {
    let winget = under("LOCALAPPDATA", r"Microsoft\WindowsApps\winget.exe");
    let args = ["install", "--id", "OpenJS.NodeJS.LTS", "-e", "--source", "winget"];
    // A window shows the progress, and Windows itself asks for administrator rights.
    winget.and_then(|w| wait(&w, &args, true, NODE_TIMEOUT));
    if node_ok() {
        check(provider)
    } else {
        Setup::Failed(t!("Chưa cài được Node.js. Hãy cài từ nodejs.org rồi thử lại.", "Node.js was not installed. Get it from nodejs.org, then try again."))
    }
}

fn sign_in(provider: Provider) -> Setup {
    let Some(path) = find_cli(provider) else { return Setup::Missing };
    // Command Code may ask something in the command window, Cursor only opens the browser.
    wait(&path, &["login"], provider == Provider::CommandCode, SIGN_IN_TIMEOUT);
    match check(provider) {
        Setup::SignedOut => Setup::Failed(t!("Đăng nhập chưa xong.", "Sign-in did not finish.")),
        state => state,
    }
}

/// No job here: the browser that the sign-in opens has to live on after the command ends.
fn wait(exe: &Path, args: &[&str], window: bool, limit: Duration) -> Option<i32> {
    let mut cmd = Command::new(exe);
    cmd.args(args).env("PATH", child_path());
    if window {
        cmd.creation_flags(CREATE_NEW_CONSOLE.0);
    } else {
        cmd.creation_flags(CREATE_NO_WINDOW.0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    }
    let mut child = cmd.spawn().ok()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().ok()? {
            return status.code();
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "Hỏi trạng thái đăng nhập của CLI đã cài, không cài gì"]
fn live_check() {
    for provider in [Provider::Cursor, Provider::CommandCode] {
        assert_eq!(run(provider, Job::Check), Setup::Ready, "{provider:?}");
    }
}
