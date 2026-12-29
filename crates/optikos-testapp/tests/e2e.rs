//! End-to-end integration tests exercising the `optikos` CLI against the live
//! `optikos-testapp` GUI fixture.
//!
//! Spawns `optikos-testapp`, polls snapshots until the expected accessibility tree
//! appears, and verifies text entry, masked password redaction, checkbox toggling, and
//! hardware-fallback button clicking. Requires an active desktop session (or Xvfb +
//! D-Bus on Linux), so tests are marked `#[ignore]` by default.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// `--scope` argument passed to `optikos snapshot` on Linux.
///
/// Targets the fixture process by application name because AT-SPI exposes
/// `"optikos-testapp"` reliably across X11/Wayland/Xvfb sessions.
#[cfg(target_os = "linux")]
const SNAPSHOT_SCOPE: &str = "app:optikos-testapp";

/// `--scope` argument passed to `optikos snapshot` on non-Linux platforms (Windows,
/// macOS).
///
/// Targets the fixture window by its exact viewport title (`"Optikos TestApp"`).
#[cfg(not(target_os = "linux"))]
const SNAPSHOT_SCOPE: &str = "title:Optikos TestApp";

/// RAII guard owning a spawned `optikos-testapp` [`Child`] process so it is always
/// killed and reaped when the test exits or panics.
struct ChildGuard(Child);

/// Terminates and waits on the wrapped [`Child`] process, ignoring errors if it has
/// already exited.
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Computes the expected filesystem path to the compiled `optikos` CLI binary inside
/// the workspace's `target/<profile>` directory.
///
/// Resolves the workspace root by walking two parent directories up from
/// `CARGO_MANIFEST_DIR` (`optikos-testapp`), chooses `"debug"` when
/// `debug_assertions` is enabled (otherwise `"release"`), and appends `.exe` on
/// Windows.
///
/// # Returns
/// - [`PathBuf`] pointing to the expected `optikos` executable.
///
/// # Panics
/// Panics if the workspace root cannot be derived from `CARGO_MANIFEST_DIR`.
fn cli_binary() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root not found");
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let exe = if cfg!(windows) {
        "optikos.exe"
    } else {
        "optikos"
    };
    workspace_root.join("target").join(profile).join(exe)
}

/// Invokes `optikos snapshot --scope <SNAPSHOT_SCOPE> --format dsl --include-hashes`
/// and returns captured output.
///
/// # Inputs
/// - `cli`: Path to the `optikos` CLI executable.
///
/// # Returns
/// - `Ok((stdout, stderr))` when the command exits with a zero status code.
/// - `Err(String)` containing formatted `stdout` and `stderr` when the command fails.
///
/// # Panics
/// Panics if spawning the `optikos` process fails.
fn snapshot_dsl(cli: &PathBuf) -> Result<(String, String), String> {
    let out = Command::new(cli)
        .args([
            "snapshot",
            "--scope",
            SNAPSHOT_SCOPE,
            "--format",
            "dsl",
            "--include-hashes",
        ])
        .output()
        .expect("failed to execute optikos snapshot");

    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if out.status.success() {
        Ok((stdout, stderr))
    } else {
        Err(format!("stdout:\n{stdout}\nstderr:\n{stderr}"))
    }
}

/// Captures a full-desktop DSL snapshot (`--scope desktop --format dsl`) for inclusion
/// in timeout panic messages when the fixture window cannot be located.
///
/// # Inputs
/// - `cli`: Path to the `optikos` CLI executable.
///
/// # Returns
/// - Formatted diagnostic string containing the exit status, `stdout`, and `stderr`,
///   or an error description if spawning failed.
fn dump_desktop_diagnostics(cli: &PathBuf) -> String {
    match Command::new(cli)
        .args(["snapshot", "--scope", "desktop", "--format", "dsl"])
        .output()
    {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            format!(
                "exit={}\nstdout:\n{stdout}\nstderr:\n{stderr}",
                out.status
            )
        }
        Err(err) => format!("failed to run desktop diagnostic snapshot: {err}"),
    }
}

/// Polls `optikos snapshot` in DSL format every `150 ms` until `predicate` returns
/// `true` or `timeout` elapses.
///
/// Also monitors `child.try_wait()` on each iteration so an early crash in
/// `optikos-testapp` fails immediately with the last captured output rather than
/// waiting for the full timeout. On timeout, captures full-desktop diagnostics via
/// [`dump_desktop_diagnostics`] before panicking.
///
/// # Inputs
/// - `cli`: Path to the `optikos` CLI executable.
/// - `child`: Mutable handle to the running `optikos-testapp` process.
/// - `timeout`: Maximum duration to keep polling before panicking.
/// - `label`: Human-readable description of the condition being awaited.
/// - `predicate`: Closure receiving the DSL snapshot `stdout` and returning `true`
///   once the desired state is observed.
///
/// # Returns
/// - The matching DSL snapshot `stdout` string.
///
/// # Panics
/// Panics if `optikos-testapp` exits early or if `timeout` expires before `predicate`
/// succeeds.
fn wait_for_snapshot<F>(
    cli: &PathBuf,
    child: &mut Child,
    timeout: Duration,
    label: &str,
    predicate: F,
) -> String
where
    F: Fn(&str) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut last_stdout = String::new();
    let mut last_stderr = String::new();

    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            panic!(
                "optikos-testapp exited early with {status} while waiting for: {label}\n--- last stdout ---\n{last_stdout}\n--- last stderr ---\n{last_stderr}"
            );
        }
        match snapshot_dsl(cli) {
            Ok((stdout, stderr)) => {
                if predicate(&stdout) {
                    return stdout;
                }
                last_stdout = stdout;
                last_stderr = stderr;
            }
            Err(err) => {
                last_stderr = err;
            }
        }
        thread::sleep(Duration::from_millis(150));
    }

    let desktop_diag = dump_desktop_diagnostics(cli);
    panic!(
        "Timed out waiting for: {label}\n--- last stdout ---\n{last_stdout}\n--- last stderr ---\n{last_stderr}\n--- desktop diagnostics ---\n{desktop_diag}"
    );
}

/// Executes `optikos act <args...>` and asserts that it exits successfully.
///
/// Prints both `stdout` and `stderr` to aid debugging when run with `--nocapture`.
///
/// # Inputs
/// - `cli`: Path to the `optikos` CLI executable.
/// - `args`: Subcommand arguments forwarded after `act` (for example,
///   `&["click", "name=\"Increment\"", "--hardware"]`).
///
/// # Returns
/// - Captured `stdout` from the `optikos act` command.
///
/// # Panics
/// Panics if spawning fails or the command exits with a non-zero status code.
fn run_act(cli: &PathBuf, args: &[&str]) -> String {
    let out = Command::new(cli)
        .arg("act")
        .args(args)
        .output()
        .expect("failed to execute optikos act");

    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();

    println!("act {:?} ->\nstdout: {stdout}stderr: {stderr}", args);

    assert!(
        out.status.success(),
        "optikos act {:?} failed:\nstdout: {stdout}\nstderr: {stderr}",
        args
    );

    stdout
}

/// Extracts `#<hex>` stable-hash target tokens from DSL snapshot lines whose node role
/// matches any entry in `role_tokens` (for example, `&["TextArea", "TextField"]`).
///
/// Expects node lines starting with `@<ref_id> <Role> ... #<hash>`.
///
/// # Inputs
/// - `dsl`: DSL-formatted snapshot text returned by `optikos snapshot --include-hashes`.
/// - `role_tokens`: Slice of canonical role names to match.
///
/// # Returns
/// - Ordered `Vec<String>` of `#<hex>` hash tokens matching the requested roles.
fn find_refs_by_roles(dsl: &str, role_tokens: &[&str]) -> Vec<String> {
    dsl.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if !trimmed.starts_with('@') {
                return None;
            }
            let mut parts = trimmed.split_whitespace();
            let _node_ref = parts.next()?;
            let role = parts.next()?;
            if !role_tokens.contains(&role) {
                return None;
            }
            parts.find(|tok| tok.starts_with('#')).map(|h| h.to_string())
        })
        .collect()
}

/// Full end-to-end test verifying Optikos capture and action execution against
/// `optikos-testapp`.
///
/// Requires a prebuilt `optikos` CLI binary (`cargo build -p optikos-cli`) and a live
/// desktop session (or Xvfb + D-Bus on Linux). Executes the following sequence:
/// 1. Launches `optikos-testapp` wrapped in [`ChildGuard`].
/// 2. Waits up to `10 s` for the initial fixture tree (`"Optikos E2E Fixture"`,
///    `"Username:"`, `"Password:"`, `"Remember me"`, `"Increment"`, `"Clicks: 0"`).
/// 3. Locates the two text inputs (`TextArea`/`TextField`), sets Username to
///    `"satyajit"`, and waits for the value to appear in the snapshot.
/// 4. Sets Password to `"SuperSecret123!"` and asserts the plaintext never leaks into
///    the accessibility tree.
/// 5. Toggles `"Remember me"` on and checks the JSON snapshot reports
///    `"Toggle":"On"` or `CHECKED`.
/// 6. Clicks `"Increment"` twice with `--hardware`, waiting for `"Clicks: 1"` and then
///    `"Clicks: 2"`.
#[test]
#[ignore = "requires a desktop session (or xvfb + dbus on Linux)"]
fn e2e_fixture_full() {
    let cli = cli_binary();
    assert!(
        cli.exists(),
        "optikos binary not found at {}. Run `cargo build -p optikos-cli` first.",
        cli.display()
    );

    let testapp = env!("CARGO_BIN_EXE_optikos-testapp");

    // 1. Launch optikos-testapp
    let child = Command::new(testapp)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("failed to launch optikos-testapp");
    let mut guard = ChildGuard(child);

    // 2. Wait for initial fixture tree
    let initial = wait_for_snapshot(
        &cli,
        &mut guard.0,
        Duration::from_secs(10),
        "initial Optikos TestApp tree",
        |s| {
            s.contains("Optikos E2E Fixture")
                && s.contains("Username:")
                && s.contains("Password:")
                && s.contains("Remember me")
                && s.contains("Increment")
                && s.contains("Clicks: 0")
        },
    );

    let text_inputs = find_refs_by_roles(&initial, &["TextArea", "TextField"]);
    assert_eq!(
        text_inputs.len(),
        2,
        "Expected 2 text input nodes (Username, Password), got {text_inputs:?}\n{initial}"
    );
    let username_ref = &text_inputs[0];
    let password_ref = &text_inputs[1];

    // 3. Set Username and verify it appears in the tree
    run_act(&cli, &["set-text", username_ref, "satyajit"]);
    wait_for_snapshot(
        &cli,
        &mut guard.0,
        Duration::from_secs(5),
        "Username field updated to 'satyajit'",
        |s| s.contains("satyajit"),
    );

    // 4. Set Password (masked) and verify plaintext is not exposed
    run_act(&cli, &["set-text", password_ref, "SuperSecret123!"]);
    let after_pw = wait_for_snapshot(
        &cli,
        &mut guard.0,
        Duration::from_secs(5),
        "post-password snapshot readable",
        |s| s.contains("Optikos E2E Fixture"),
    );
    assert!(
        !after_pw.contains("SuperSecret123!"),
        "Password plaintext leaked in accessibility tree!\n{after_pw}"
    );

    // 5. Toggle "Remember me" checkbox on and verify state change
    run_act(&cli, &["toggle", "name=\"Remember me\"", "--state", "on"]);
    let after_toggle_json = Command::new(&cli)
        .args(["snapshot", "--scope", SNAPSHOT_SCOPE, "--format", "json"])
        .output()
        .expect("failed to run json snapshot");
    let after_toggle_str = String::from_utf8_lossy(&after_toggle_json.stdout);
    println!("after toggle JSON:\n{after_toggle_str}");
    assert!(
        after_toggle_str.contains("\"Toggle\":\"On\"") || after_toggle_str.contains("CHECKED"),
        "Remember me did not report checked state in JSON!"
    );

    // 6. Click "Increment" twice via --hardware and verify Clicks: 1 -> Clicks: 2
    run_act(&cli, &["click", "name=\"Increment\"", "--hardware"]);
    wait_for_snapshot(&cli, &mut guard.0, Duration::from_secs(5), "Clicks: 1", |s| {
        s.contains("Clicks: 1")
    });

    run_act(&cli, &["click", "name=\"Increment\"", "--hardware"]);
    wait_for_snapshot(&cli, &mut guard.0, Duration::from_secs(5), "Clicks: 2", |s| {
        s.contains("Clicks: 2")
    });
}