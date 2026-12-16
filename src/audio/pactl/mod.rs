//! The only code that runs `pactl`. Commands are spawned directly (never
//! through a shell), and every name argument is checked by `is_safe_name`
//! first: pactl parses options anywhere on its command line, so a
//! free-text name like `--server=x` would otherwise be taken as an option.
// macOS uses CoreAudio (`coreaudio/`); the pactl code still builds and
// is tested there, but nothing calls it.
#![cfg_attr(target_os = "macos", allow(dead_code))]

pub mod parse;

use super::backend::{AudioBackend, BackendError, Mute, Node};
use super::model::{Capabilities, DeviceKind, Snapshot};
use crate::changes::bump;
use async_trait::async_trait;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

const PACTL: &str = "pactl";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// `pactl` on PipeWire/PulseAudio: per-app streams, volume up to 150.
pub const CAPABILITIES: Capabilities = Capabilities::FULL;

pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && !name.contains('\0')
}

fn check(name: &str) -> Result<(), BackendError> {
    if is_safe_name(name) {
        Ok(())
    } else {
        Err(BackendError::UnsafeName(name.to_string()))
    }
}

fn check_node(node: &Node) -> Result<(), BackendError> {
    match node {
        Node::Sink(n) | Node::Source(n) => check(n),
        Node::SinkInput(_) => Ok(()),
    }
}

fn node_parts<'a>(
    node: &Node,
    sink: &'a str,
    source: &'a str,
    input: &'a str,
) -> (&'a str, String) {
    match node {
        Node::Sink(n) => (sink, n.clone()),
        Node::Source(n) => (source, n.clone()),
        Node::SinkInput(i) => (input, i.to_string()),
    }
}

pub fn volume_args(node: &Node, percent: u16) -> Vec<String> {
    let (cmd, target) = node_parts(
        node,
        "set-sink-volume",
        "set-source-volume",
        "set-sink-input-volume",
    );
    vec![cmd.to_string(), target, format!("{percent}%")]
}

pub fn mute_args(node: &Node, mute: Mute) -> Vec<String> {
    let (cmd, target) = node_parts(
        node,
        "set-sink-mute",
        "set-source-mute",
        "set-sink-input-mute",
    );
    let value = match mute {
        Mute::On => "1",
        Mute::Off => "0",
        Mute::Toggle => "toggle",
    };
    vec![cmd.to_string(), target, value.to_string()]
}

pub fn default_args(kind: DeviceKind, name: &str) -> Vec<String> {
    let cmd = match kind {
        DeviceKind::Output => "set-default-sink",
        DeviceKind::Input => "set-default-source",
    };
    vec![cmd.to_string(), name.to_string()]
}

pub fn move_args(stream: u32, sink: &str) -> Vec<String> {
    vec![
        "move-sink-input".to_string(),
        stream.to_string(),
        sink.to_string(),
    ]
}

fn spawn_error(e: std::io::Error) -> BackendError {
    if e.kind() == std::io::ErrorKind::NotFound {
        BackendError::NotInstalled(PACTL)
    } else {
        BackendError::Io(e)
    }
}

/// What a finished `pactl` printed, or its trimmed stderr when it failed.
fn stdout_of(args: &[String], output: &std::process::Output) -> Result<String, BackendError> {
    if !output.status.success() {
        return Err(BackendError::Failed {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Every `pactl` invocation starts here. Its messages (notably the
/// `pactl subscribe` event lines) are gettext-translated, so force the C
/// locale to keep them parseable.
fn pactl_command() -> Command {
    pactl_command_for(in_flatpak())
}

/// Under a Flatpak OpenDeck the plugin shares its sandbox, which has no
/// `pactl`: run the host's through `flatpak-spawn --host` (as
/// focus-launcher does). The host process gets the C locale through
/// `--env` (the sandbox's environment isn't passed on) and `--watch-bus`
/// ends it if `flatpak-spawn` dies, e.g. killed by `die_with_parent` or a
/// timeout, which it can't forward. No shell either way: argv only.
fn pactl_command_for(sandboxed: bool) -> Command {
    let mut cmd = if sandboxed {
        let mut cmd = Command::new(FLATPAK_SPAWN);
        cmd.args([
            "--host",
            "--watch-bus",
            "--env=LC_ALL=C",
            "--env=LANGUAGE=C",
            PACTL,
        ]);
        cmd
    } else {
        Command::new(PACTL)
    };
    cmd.env("LC_ALL", "C").env("LANGUAGE", "C");
    cmd
}

const FLATPAK_SPAWN: &str = "flatpak-spawn";

/// Whether the plugin runs inside a Flatpak sandbox (OpenDeck installed as
/// a Flatpak): checked once, the way Flatpak apps detect it.
fn in_flatpak() -> bool {
    static SANDBOXED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SANDBOXED.get_or_init(|| {
        let sandboxed = sandbox_markers(
            std::path::Path::new("/.flatpak-info").exists(),
            std::env::var_os("FLATPAK_ID").is_some(),
        );
        if sandboxed {
            log::info!("running inside a Flatpak: pactl goes through flatpak-spawn --host");
        }
        sandboxed
    })
}

/// Either marker is enough: `/.flatpak-info` exists in every Flatpak
/// sandbox, and `FLATPAK_ID` is set for the app and inherited by its
/// children (the plugin).
fn sandbox_markers(info_file: bool, flatpak_id: bool) -> bool {
    info_file || flatpak_id
}

/// Makes the child die with the plugin. `kill_on_drop` only fires on an
/// orderly shutdown; OpenDeck stops plugins with a signal, which used to
/// leave `pactl subscribe` running for days (performance review). The
/// kernel sends the child SIGTERM when the thread that spawned it exits -
/// here a long-lived runtime worker, so in practice when the plugin does.
/// Linux-only (`PR_SET_PDEATHSIG`); macOS uses CoreAudio, not `pactl`.
#[cfg(target_os = "linux")]
fn die_with_parent(cmd: &mut Command) {
    // SAFETY: the hook runs in the forked child before exec and only makes
    // async-signal-safe calls.
    unsafe {
        cmd.pre_exec(parent_death_hook());
    }
}

#[cfg(not(target_os = "linux"))]
fn die_with_parent(_cmd: &mut Command) {}

/// The `pre_exec` hook behind `die_with_parent`: prctl, getppid and _exit
/// only, all async-signal-safe.
#[cfg(target_os = "linux")]
fn parent_death_hook() -> impl FnMut() -> std::io::Result<()> + Send + Sync + 'static {
    let parent = std::process::id();
    move || {
        // SAFETY: plain syscalls with no pointers.
        unsafe {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The plugin may have died between fork and prctl.
            if libc::getppid() as u32 != parent {
                libc::_exit(0);
            }
        }
        Ok(())
    }
}

/// How a `pactl` invocation is run: the seam that lets tests feed
/// `PactlBackend` output without reaching the system's audio.
#[async_trait]
trait RunPactl: Send + Sync {
    async fn run(&self, args: &[String]) -> Result<String, BackendError>;
}

/// Runs the real `pactl` (or the host's, under a Flatpak).
struct SystemPactl;

#[async_trait]
impl RunPactl for SystemPactl {
    async fn run(&self, args: &[String]) -> Result<String, BackendError> {
        let output = tokio::time::timeout(
            COMMAND_TIMEOUT,
            pactl_command().args(args).kill_on_drop(true).output(),
        )
        .await
        .map_err(|_| BackendError::Timeout(PACTL))?
        .map_err(spawn_error)?;
        stdout_of(args, &output)
    }
}

pub struct PactlBackend {
    runner: Box<dyn RunPactl>,
}

impl PactlBackend {
    pub fn new() -> Self {
        Self {
            runner: Box::new(SystemPactl),
        }
    }

    async fn run(&self, args: &[String]) -> Result<String, BackendError> {
        self.runner.run(args).await
    }

    async fn json(&self, what: &[&str]) -> Result<String, BackendError> {
        let mut args = vec!["-f".to_string(), "json".to_string()];
        args.extend(what.iter().map(|s| s.to_string()));
        self.run(&args).await
    }
}

impl Default for PactlBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl AudioBackend for PactlBackend {
    async fn snapshot(&self) -> Result<Snapshot, BackendError> {
        let (info, sinks, sources, inputs, outputs) = tokio::join!(
            self.json(&["info"]),
            self.json(&["list", "sinks"]),
            self.json(&["list", "sources"]),
            self.json(&["list", "sink-inputs"]),
            self.json(&["list", "source-outputs"]),
        );
        // Streams only matter to App controls; failing to list them must
        // not blank every device control too.
        let inputs = or_empty(inputs, "app streams");
        // Likewise recorders only add the "app is recording" hint.
        let outputs = or_empty(outputs, "recorders");
        Ok(parse::build_snapshot(
            &info?, &sinks?, &sources?, &inputs, &outputs,
        )?)
    }

    async fn set_volume(&self, node: &Node, percent: u16) -> Result<(), BackendError> {
        check_node(node)?;
        self.run(&volume_args(node, percent)).await.map(|_| ())
    }

    async fn set_mute(&self, node: &Node, mute: Mute) -> Result<(), BackendError> {
        check_node(node)?;
        self.run(&mute_args(node, mute)).await.map(|_| ())
    }

    async fn set_default(&self, kind: DeviceKind, name: &str) -> Result<(), BackendError> {
        check(name)?;
        self.run(&default_args(kind, name)).await.map(|_| ())
    }

    async fn move_stream(&self, stream: u32, sink: &str) -> Result<(), BackendError> {
        check(sink)?;
        self.run(&move_args(stream, sink)).await.map(|_| ())
    }

    fn subscribe(&self, tx: watch::Sender<u64>) {
        spawn_subscriber(tx);
    }
}

/// A list only some controls need degrades to empty instead of failing the
/// whole snapshot.
fn or_empty(list: Result<String, BackendError>, what: &str) -> String {
    list.unwrap_or_else(|e| {
        log::warn!("listing {what} failed: {e}");
        "[]".to_string()
    })
}

/// `pactl subscribe` prints e.g. `Event 'change' on sink #60`. Devices, app
/// streams, recorders (apps opening the mic) and the server (default-device
/// changes) matter; clients are noise.
pub fn is_relevant_event(line: &str) -> bool {
    let Some((_, rest)) = line.split_once(" on ") else {
        return false;
    };
    let facility = rest.split(" #").next().unwrap_or_default().trim();
    matches!(
        facility,
        "sink" | "source" | "sink-input" | "source-output" | "server"
    )
}

/// A missing `pactl` will not appear by retrying (spec §7).
pub fn should_retry(e: &BackendError) -> bool {
    !matches!(e, BackendError::NotInstalled(_))
}

pub fn next_backoff(current: Duration) -> Duration {
    (current * 2).min(MAX_BACKOFF)
}

/// Runs one `pactl subscribe` until it exits. Returns whether it printed
/// anything (a healthy run resets the restart backoff).
async fn run_subscribe(tx: &watch::Sender<u64>) -> Result<bool, BackendError> {
    let mut cmd = subscribe_command();
    let mut child = cmd.spawn().map_err(spawn_error)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| BackendError::Io(std::io::Error::other("pactl subscribe: no stdout")))?;
    let saw_output = bump_on_events(BufReader::new(stdout), tx)
        .await
        .map_err(BackendError::Io)?;
    let _ = child.wait().await;
    Ok(saw_output)
}

/// Reads `pactl subscribe` lines until they end, bumping `tx` on each
/// relevant one. Whether there was any line at all.
async fn bump_on_events(
    output: impl AsyncBufRead + Unpin,
    tx: &watch::Sender<u64>,
) -> std::io::Result<bool> {
    let mut lines = output.lines();
    let mut saw_output = false;
    while let Some(line) = lines.next_line().await? {
        saw_output = true;
        if is_relevant_event(&line) {
            bump(tx);
        }
    }
    Ok(saw_output)
}

fn subscribe_command() -> Command {
    let mut cmd = pactl_command();
    cmd.arg("subscribe")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    die_with_parent(&mut cmd);
    cmd
}

/// Keeps one `pactl subscribe` alive, bumping `tx` on every relevant
/// change and once after each (re)start so listeners resync. Gives up
/// (after one bump, so the error is shown) when `pactl` is not installed.
fn spawn_subscriber(tx: watch::Sender<u64>) {
    tokio::spawn(async move {
        let mut backoff = Duration::from_secs(1);
        loop {
            match run_subscribe(&tx).await {
                Ok(true) => backoff = Duration::from_secs(1),
                Ok(false) => log::warn!("pactl subscribe exited without output"),
                Err(e) if !should_retry(&e) => {
                    log::warn!("pactl subscribe failed, not retrying: {e}");
                    bump(&tx);
                    return;
                }
                Err(e) => log::warn!("pactl subscribe failed: {e}"),
            }
            bump(&tx);
            tokio::time::sleep(backoff).await;
            backoff = next_backoff(backoff);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn subscribe_output_bumps_once_per_relevant_event() {
        let (tx, rx) = watch::channel(0u64);
        let output: &[u8] = b"Event 'change' on sink #60\n\
            Event 'new' on client #7\n\
            Event 'remove' on source-output #3\n";
        assert!(bump_on_events(output, &tx).await.unwrap());
        assert_eq!(*rx.borrow(), 2);
    }

    #[tokio::test]
    async fn no_subscribe_output_is_reported_and_bumps_nothing() {
        let (tx, rx) = watch::channel(0u64);
        let output: &[u8] = b"";
        assert!(!bump_on_events(output, &tx).await.unwrap());
        assert_eq!(*rx.borrow(), 0);
    }

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    /// A failing `list source-outputs` (or `sink-inputs`) must not blank
    /// the device controls: the snapshot is built with an empty list.
    #[test]
    fn a_failed_optional_list_reads_as_empty() {
        let failed = Err(BackendError::Failed {
            args: "list source-outputs".into(),
            stderr: "boom".into(),
        });
        assert_eq!(or_empty(failed, "recorders"), "[]");
        assert_eq!(or_empty(Ok("[1]".into()), "recorders"), "[1]");
    }

    #[test]
    fn volume_args_per_node() {
        assert_eq!(
            volume_args(&Node::Sink("s".into()), 55),
            v(&["set-sink-volume", "s", "55%"])
        );
        assert_eq!(
            volume_args(&Node::Source("m".into()), 0),
            v(&["set-source-volume", "m", "0%"])
        );
        assert_eq!(
            volume_args(&Node::SinkInput(7), 120),
            v(&["set-sink-input-volume", "7", "120%"])
        );
    }

    #[test]
    fn mute_args_per_mode() {
        assert_eq!(
            mute_args(&Node::Sink("s".into()), Mute::Toggle),
            v(&["set-sink-mute", "s", "toggle"])
        );
        assert_eq!(
            mute_args(&Node::Source("m".into()), Mute::On),
            v(&["set-source-mute", "m", "1"])
        );
        assert_eq!(
            mute_args(&Node::SinkInput(3), Mute::Off),
            v(&["set-sink-input-mute", "3", "0"])
        );
    }

    #[test]
    fn default_and_move_args() {
        assert_eq!(
            default_args(DeviceKind::Output, "s"),
            v(&["set-default-sink", "s"])
        );
        assert_eq!(
            default_args(DeviceKind::Input, "m"),
            v(&["set-default-source", "m"])
        );
        assert_eq!(move_args(9, "s"), v(&["move-sink-input", "9", "s"]));
    }

    #[test]
    fn names_starting_with_dash_are_refused() {
        assert!(!is_safe_name("-h"));
        assert!(!is_safe_name("--server=evil"));
        assert!(!is_safe_name(""));
        assert!(!is_safe_name("a\0b"));
        assert!(is_safe_name("alsa_output.usb-Razer-00.analog-stereo"));
    }

    /// Records the arguments of every `pactl` call and prints nothing.
    #[derive(Clone, Default)]
    struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>);

    #[async_trait]
    impl RunPactl for Recorder {
        async fn run(&self, args: &[String]) -> Result<String, BackendError> {
            self.0.lock().unwrap().push(args.to_vec());
            Ok(String::new())
        }
    }

    fn recording_backend() -> (PactlBackend, Recorder) {
        let recorder = Recorder::default();
        let backend = PactlBackend {
            runner: Box::new(recorder.clone()),
        };
        (backend, recorder)
    }

    #[tokio::test]
    async fn unsafe_names_never_reach_pactl() {
        let (backend, recorder) = recording_backend();
        let err = backend
            .set_default(DeviceKind::Output, "-h")
            .await
            .unwrap_err();
        assert!(matches!(err, BackendError::UnsafeName(_)), "{err:?}");
        let err = backend
            .set_volume(&Node::Sink("--x".into()), 5)
            .await
            .unwrap_err();
        assert!(matches!(err, BackendError::UnsafeName(_)), "{err:?}");
        let err = backend
            .set_mute(&Node::Source("-m".into()), Mute::On)
            .await
            .unwrap_err();
        assert!(matches!(err, BackendError::UnsafeName(_)), "{err:?}");
        let err = backend.move_stream(1, "-s").await.unwrap_err();
        assert!(matches!(err, BackendError::UnsafeName(_)), "{err:?}");
        assert!(recorder.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn safe_names_reach_pactl() {
        let (backend, recorder) = recording_backend();
        backend.set_default(DeviceKind::Output, "s").await.unwrap();
        backend
            .set_volume(&Node::Sink("s".into()), 5)
            .await
            .unwrap();
        backend
            .set_mute(&Node::SinkInput(3), Mute::Off)
            .await
            .unwrap();
        backend.move_stream(1, "s").await.unwrap();
        assert_eq!(
            *recorder.0.lock().unwrap(),
            vec![
                v(&["set-default-sink", "s"]),
                v(&["set-sink-volume", "s", "5%"]),
                v(&["set-sink-input-mute", "3", "0"]),
                v(&["move-sink-input", "1", "s"]),
            ]
        );
    }

    #[test]
    fn a_flatpak_is_detected_by_either_marker() {
        assert!(!sandbox_markers(false, false));
        assert!(sandbox_markers(true, false));
        assert!(sandbox_markers(false, true));
    }

    /// Feature (keep and test the Flatpak path): inside the sandbox the
    /// host's `pactl` runs through `flatpak-spawn --host`, in the C locale
    /// and tied to `flatpak-spawn`'s life; outside, `pactl` runs directly.
    #[test]
    fn a_flatpak_runs_the_hosts_pactl_in_the_c_locale() {
        let mut cmd = pactl_command_for(true);
        cmd.args(["-f", "json", "info"]);
        let std = cmd.as_std();
        assert_eq!(std.get_program(), FLATPAK_SPAWN);
        let args: Vec<_> = std.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "--host",
                "--watch-bus",
                "--env=LC_ALL=C",
                "--env=LANGUAGE=C",
                PACTL,
                "-f",
                "json",
                "info"
            ]
        );
        assert_eq!(pactl_command_for(false).as_std().get_program(), PACTL);
        assert_eq!(pactl_command_for(false).as_std().get_args().count(), 0);
    }

    #[test]
    fn pactl_runs_in_the_c_locale() {
        let cmd = pactl_command_for(false);
        let envs: Vec<_> = cmd.as_std().get_envs().collect();
        assert_eq!(cmd.as_std().get_program(), PACTL);
        for key in ["LC_ALL", "LANGUAGE"] {
            assert!(
                envs.contains(&(std::ffi::OsStr::new(key), Some(std::ffi::OsStr::new("C")))),
                "{key} not set to C: {envs:?}"
            );
        }
    }

    /// The child must not outlive whoever spawned it: once the spawning
    /// thread exits, the kernel sends it SIGTERM.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_dies_with_the_thread_that_spawned_it() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let mut child = std::thread::spawn(|| {
            let mut cmd = std::process::Command::new("sleep");
            cmd.arg("30");
            // SAFETY: see `die_with_parent`.
            unsafe {
                cmd.pre_exec(parent_death_hook());
            }
            cmd.spawn().unwrap()
        })
        .join()
        .unwrap();
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    }

    #[test]
    fn the_subscriber_is_tied_to_the_plugin() {
        let cmd = subscribe_command();
        let args: Vec<_> = cmd.as_std().get_args().collect();
        assert_eq!(args, vec!["subscribe"]);
    }

    #[test]
    fn relevant_events() {
        assert!(is_relevant_event("Event 'change' on sink #60"));
        assert!(is_relevant_event("Event 'new' on sink-input #12"));
        assert!(is_relevant_event("Event 'change' on source #70"));
        assert!(is_relevant_event("Event 'change' on server #-1"));
        assert!(is_relevant_event("Event 'new' on source-output #5"));
        assert!(!is_relevant_event("Event 'change' on client #90"));
        assert!(!is_relevant_event("garbage"));
    }

    /// A missing `pactl` (or `flatpak-spawn`) is "not installed", which is
    /// not retried; any other spawn failure is plain I/O.
    #[test]
    fn spawn_failures_map_to_not_installed_or_io() {
        let missing = spawn_error(std::io::ErrorKind::NotFound.into());
        assert!(
            matches!(missing, BackendError::NotInstalled(PACTL)),
            "{missing:?}"
        );
        let denied = spawn_error(std::io::ErrorKind::PermissionDenied.into());
        assert!(matches!(denied, BackendError::Io(_)), "{denied:?}");
    }

    fn output(code: i32, stdout: &str, stderr: &str) -> std::process::Output {
        use std::os::unix::process::ExitStatusExt;
        std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_finished_pactl_gives_its_output_or_its_error() {
        let args = v(&["set-sink-mute", "s", "1"]);
        assert_eq!(stdout_of(&args, &output(0, "[]\n", "")).unwrap(), "[]\n");
        match stdout_of(&args, &output(1, "", "Failure: No such entity\n")) {
            Err(BackendError::Failed { args, stderr }) => {
                assert_eq!(args, "set-sink-mute s 1");
                assert_eq!(stderr, "Failure: No such entity");
            }
            other => panic!("{other:?}"),
        }
    }

    /// Only device names are checked: an app stream is a number.
    #[test]
    fn nodes_are_checked_by_name() {
        assert!(check_node(&Node::Sink("s".into())).is_ok());
        assert!(check_node(&Node::SinkInput(7)).is_ok());
        let err = check_node(&Node::Source("-m".into())).unwrap_err();
        assert!(matches!(err, BackendError::UnsafeName(_)), "{err:?}");
    }

    #[test]
    fn missing_pactl_is_not_retried() {
        assert!(!should_retry(&BackendError::NotInstalled(PACTL)));
        assert!(should_retry(&BackendError::Timeout(PACTL)));
        assert!(should_retry(&BackendError::Io(std::io::Error::other("x"))));
    }

    #[test]
    fn backoff_doubles_to_a_cap() {
        assert_eq!(next_backoff(Duration::from_secs(1)), Duration::from_secs(2));
        assert_eq!(
            next_backoff(Duration::from_secs(16)),
            Duration::from_secs(30)
        );
        assert_eq!(
            next_backoff(Duration::from_secs(30)),
            Duration::from_secs(30)
        );
    }
}
