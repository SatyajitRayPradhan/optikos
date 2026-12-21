use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
const SNAPSHOT_SCOPE: &str = "app:optikos-testapp";
#[cfg(not(target_os = "linux"))]
const SNAPSHOT_SCOPE: &str = "title:Optikos TestApp";

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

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

/// Extract `#<hex>` stable hash tokens for lines whose role matches any token in `role_tokens`
/// (e.g., `&["TextArea", "TextField"]`).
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