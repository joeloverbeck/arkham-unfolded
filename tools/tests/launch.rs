#[path = "support/approval.rs"]
mod approval;
mod support;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn launch(binary: &Path, output: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_arkham-tools"));
    command
        .args(["native", "launch", "--binary"])
        .arg(binary)
        .arg("--output-dir")
        .arg(output);
    approval::grant(&mut command, output.parent().unwrap());
    command
}

fn running(directory: &Path) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(bytes) = fs::read(directory.join("run.json")) {
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            if value["status"] == "running" {
                return value;
            }
        }
        assert!(
            Instant::now() < deadline,
            "no running metadata at {}",
            directory.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn check_launch_stdout(stdout: &[u8], expected: [&Value; 2]) -> Result<(), String> {
    let text = std::str::from_utf8(stdout).map_err(|error| error.to_string())?;
    let text = text
        .strip_suffix('\n')
        .ok_or("stdout must end with a newline")?;
    let mut lines = text.split('\n');
    for (index, expected) in expected.into_iter().enumerate() {
        let line = lines.next().ok_or("stdout must contain two manifests")?;
        // Compare both sides after the same JSON parse, without reserializing floats.
        let actual: Value = serde_json::from_str(line)
            .map_err(|error| format!("manifest {} is not one JSON document: {error}", index + 1))?;
        if &actual != expected {
            return Err(format!(
                "manifest {} differs:\nexpected: {expected:#}\nactual: {actual:#}",
                index + 1
            ));
        }
    }
    if lines.next().is_some() {
        return Err("stdout contains output after the two manifests".into());
    }
    Ok(())
}

#[test]
fn launch_stdout_preserves_documents_across_timestamp_round_trips() {
    // Values observed in the failed CI run; parsing can change their decimal spelling.
    let running = r#"{"status":"running","started_unix":1794098585.3929045,"shutdown_unix":1794098590.3929045}"#;
    let completed = r#"{"status":"exited","started_unix":1794098585.3929045,"shutdown_unix":1794098590.3929045}"#;
    let expected = [
        serde_json::from_str(running).unwrap(),
        serde_json::from_str(completed).unwrap(),
    ];
    check_launch_stdout(
        format!("{running}\n{completed}\n").as_bytes(),
        [&expected[0], &expected[1]],
    )
    .unwrap();
}

#[test]
fn launch_stdout_rejects_missing_changed_reordered_or_extra_output() {
    let running = r#"{"status":"running","pid":7}"#;
    let completed = r#"{"status":"exited","pid":7}"#;
    let expected = [
        serde_json::from_str(running).unwrap(),
        serde_json::from_str(completed).unwrap(),
    ];
    for (case, stdout) in [
        ("missing document", format!("{running}\n")),
        ("wrong order", format!("{completed}\n{running}\n")),
        ("extra document", format!("{running}\n{completed}\n{{}}\n")),
        ("extra text", format!("notice\n{running}\n{completed}\n")),
        ("extra blank line", format!("{running}\n{completed}\n\n")),
        ("missing final newline", format!("{running}\n{completed}")),
        ("malformed JSON", format!("{{\n{completed}\n")),
        (
            "missing field",
            format!("{{\"status\":\"running\"}}\n{completed}\n"),
        ),
        (
            "changed field",
            format!("{}\n{completed}\n", running.replace('7', "8")),
        ),
    ] {
        assert!(
            check_launch_stdout(stdout.as_bytes(), [&expected[0], &expected[1]]).is_err(),
            "accepted {case}"
        );
    }
}

#[test]
fn closing_original_approval_stops_an_already_running_owned_process() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("run");
    let mut command = launch(&support::fixture().join("child"), &directory);
    let state = command
        .get_envs()
        .find_map(|(key, value)| (key == "XDG_STATE_HOME").then(|| value.unwrap().to_owned()))
        .unwrap();
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let metadata = running(&directory);
    let close = Command::new(env!("CARGO_BIN_EXE_arkham-tools"))
        .args([
            "native",
            "approval",
            "close",
            "--approval",
            metadata["approval"].as_str().unwrap(),
        ])
        .env("XDG_STATE_HOME", state)
        .output()
        .unwrap();
    assert!(close.status.success());
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("approval is closed"));
    let completed: Value =
        serde_json::from_slice(&fs::read(directory.join("run.json")).unwrap()).unwrap();
    assert_eq!(completed["status"], "interrupted-or-failed");
    assert!(!Path::new(&format!("/proc/{}", metadata["pid"])).exists());
}

#[test]
fn launch_stages_fixed_binary_and_autosaves_only_to_its_isolated_copy() {
    let root = tempfile::tempdir().unwrap();
    let binary = root.path().join("candidate");
    fs::copy(support::fixture().join("child"), &binary).unwrap();
    let original = fs::read(&binary).unwrap();
    let save = root.path().join("owner.session.json");
    fs::write(&save, "owner pending decision").unwrap();
    let directory = root.path().join("run");
    let child = launch(&binary, &directory)
        .args(["--entry", "gathering", "--load"])
        .arg(&save)
        .arg("--art-root")
        .arg(root.path().join("art"))
        .args([
            "--screenshot",
            "render.png",
            "--quit-after-screenshot",
            "--initial-view",
            "scenario",
            "--timeout-seconds",
            "5",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let metadata = running(&directory);
    assert_eq!(metadata["initial_view"], "scenario");
    assert_eq!(
        metadata["launch_conditions"]["save_staging"],
        "verified-copy"
    );
    assert_eq!(
        metadata["launch_conditions"]["screenshot"],
        directory.join("render.png").to_str().unwrap()
    );
    assert_eq!(metadata["launch_conditions"]["quit_after_screenshot"], true);
    let process_exe =
        fs::read_link(format!("/proc/{}/exe", metadata["pid"].as_u64().unwrap())).unwrap();
    assert_eq!(process_exe, directory.join("arkham-tabletop"));
    assert_eq!(
        fs::metadata(&process_exe).unwrap().permissions().mode() & 0o777,
        0o555
    );
    assert_eq!(metadata["executable"], process_exe.to_str().unwrap());
    fs::write(root.path().join("replacement"), "new build bytes").unwrap();
    fs::rename(root.path().join("replacement"), &binary).unwrap();
    fs::write(directory.join("finish"), "").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let completed: Value =
        serde_json::from_slice(&fs::read(directory.join("run.json")).unwrap()).unwrap();
    check_launch_stdout(&output.stdout, [&metadata, &completed]).unwrap();
    assert_eq!(completed["status"], "exited");
    assert_eq!(completed["initial_view"], "scenario");
    assert_eq!(
        fs::read(directory.join("arkham-tabletop")).unwrap(),
        original
    );
    assert_eq!(fs::read_to_string(save).unwrap(), "owner pending decision");
    assert_eq!(
        fs::read_to_string(directory.join("session.json")).unwrap(),
        "autosaved copy"
    );
    let log = fs::read_to_string(directory.join("app.log")).unwrap();
    for (name, folder) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
    ] {
        assert!(
            log.contains(&format!("{name}={}", directory.join(folder).display())),
            "{log}"
        );
    }
    assert!(log.ends_with("original executable\n"));
    assert_eq!(
        completed["argv"],
        serde_json::json!([
            directory.join("arkham-tabletop"),
            "--experiment",
            "gathering",
            "--save",
            directory.join("session.json"),
            "--art-root",
            root.path().join("art"),
            "--screenshot",
            directory.join("render.png"),
            "--quit-after-screenshot",
            "--initial-view",
            "scenario"
        ])
    );
}

#[test]
fn gathering_launch_uses_its_save_contract_for_fresh_and_copied_sessions() {
    for (reopen, artwork) in [(false, false), (true, false), (false, true), (true, true)] {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("run");
        let source = root.path().join("owner.session.json");
        fs::write(&source, "owner pending decision").unwrap();
        let mut command = launch(&support::fixture().join("child"), &directory);
        command.args(["--experiment", "gathering", "--timeout-seconds", "5"]);
        let art_root = root.path().join("prepared-art");
        if artwork {
            command.arg("--art-root").arg(&art_root);
        }
        if reopen {
            command.arg("--load").arg(&source);
        }
        let child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let metadata = running(&directory);
        fs::write(directory.join("finish"), "").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut expected = vec![
            directory.join("arkham-tabletop"),
            "--experiment".into(),
            "gathering".into(),
            "--save".into(),
            directory.join("session.json"),
        ];
        if artwork {
            expected.extend(["--art-root".into(), art_root]);
        }
        assert_eq!(metadata["argv"], serde_json::json!(expected));
        assert_eq!(
            metadata["launch_conditions"]["save_staging"],
            if reopen { "verified-copy" } else { "fresh" }
        );
        assert_eq!(
            fs::read_to_string(&source).unwrap(),
            "owner pending decision"
        );
        assert_eq!(
            fs::read_to_string(directory.join("session.json")).unwrap(),
            "autosaved copy"
        );
    }
}

#[test]
fn gathering_launch_forwards_static_capture_options_to_its_isolated_save() {
    for view in ["scenario", "resolve"] {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("run");
        let source = root.path().join("owner.session.json");
        let art_root = root.path().join("prepared-art");
        fs::write(&source, "owner pending decision").unwrap();
        let child = launch(&support::fixture().join("child"), &directory)
            .args(["--experiment", "gathering", "--load"])
            .arg(&source)
            .arg("--art-root")
            .arg(&art_root)
            .args([
                "--initial-view",
                view,
                "--screenshot",
                "scenario.png",
                "--quit-after-screenshot",
                "--timeout-seconds",
                "5",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let metadata = running(&directory);
        fs::write(directory.join("finish"), "").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            metadata["argv"],
            serde_json::json!([
                directory.join("arkham-tabletop"),
                "--experiment",
                "gathering",
                "--save",
                directory.join("session.json"),
                "--art-root",
                art_root,
                "--screenshot",
                directory.join("scenario.png"),
                "--quit-after-screenshot",
                "--initial-view",
                view
            ])
        );
        assert_eq!(metadata["initial_view"], view);
        assert_eq!(
            metadata["launch_conditions"]["screenshot"],
            directory.join("scenario.png").to_str().unwrap()
        );
        assert_eq!(metadata["launch_conditions"]["quit_after_screenshot"], true);
        assert_eq!(
            metadata["launch_conditions"]["save_staging"],
            "verified-copy"
        );
        assert_eq!(
            fs::read_to_string(source).unwrap(),
            "owner pending decision"
        );
        assert_eq!(
            fs::read_to_string(directory.join("session.json")).unwrap(),
            "autosaved copy"
        );
    }
}

#[test]
fn retired_experiments_are_refused_before_staging() {
    let root = tempfile::tempdir().unwrap();
    for experiment in ["jacqueline", "tony", "party"] {
        let directory = root.path().join(experiment);
        let output = launch(&support::fixture().join("child"), &directory)
            .args(["--experiment", experiment, "--initial-view", "resolve"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("invalid value"));
        assert!(!directory.exists());
    }
}

fn summary_events(output: &[u8], directory: &Path, completed: &Value) -> Vec<Value> {
    let events: Vec<Value> = String::from_utf8_lossy(output)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["status"], "running");
    assert!(events[0]["exit_code"].is_null());
    for event in &events {
        assert_eq!(event["pid"], completed["pid"]);
        assert_eq!(event["start_ticks"], completed["start_ticks"]);
        assert_eq!(event["executable"], completed["executable"]);
        assert_eq!(event["executable_sha256"], completed["executable_sha256"]);
        assert_eq!(event["run"], directory.join("run.json").to_str().unwrap());
        assert_eq!(event["log"], completed["log"]);
        assert_eq!(event["save"], completed["save"]);
        assert_eq!(
            event["screenshot"],
            completed["launch_conditions"]["screenshot"]
        );
        assert!(event.get("launch_conditions").is_none());
        assert!(event.get("environment").is_none());
        assert!(event.get("argv").is_none());
    }
    assert_eq!(events[1]["status"], completed["status"]);
    assert!(completed["launch_conditions"].is_object());
    assert!(completed["argv"].is_array());
    assert!(output.len() < completed.to_string().len());
    events
}

#[test]
fn summary_reports_success_and_child_failure_without_shortening_the_manifest() {
    for exit_code in [0, 42] {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("run");
        let child = launch(&support::fixture().join("child"), &directory)
            .args([
                "--output-format",
                "summary",
                "--timeout-seconds",
                "5",
                "--screenshot",
                "capture.png",
            ])
            .env("ARKHAM_FIXTURE_EXIT_CODE", exit_code.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let metadata = running(&directory);
        fs::write(directory.join("finish"), "").unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(exit_code));
        assert!(output.stderr.is_empty());
        let completed: Value =
            serde_json::from_slice(&fs::read(directory.join("run.json")).unwrap()).unwrap();
        assert_eq!(completed["status"], "exited");
        assert_eq!(completed["returncode"], exit_code);
        assert_eq!(
            completed["launch_conditions"],
            metadata["launch_conditions"]
        );
        let events = summary_events(&output.stdout, &directory, &completed);
        assert_eq!(events[1]["exit_code"], exit_code);
        assert!(!process_is_alive(metadata["pid"].as_u64().unwrap()));
    }
}

#[test]
fn summary_exposes_the_earliest_shutdown_and_its_limit() {
    for (timeout, limit) in [("5", "app_timeout"), ("3600", "approval_cleanup_reserve")] {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("run");
        let child = launch(&support::fixture().join("child"), &directory)
            .args(["--output-format", "summary", "--timeout-seconds", timeout])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let metadata = running(&directory);
        fs::write(directory.join("finish"), "").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let first: Value = serde_json::from_str(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        let timing = &first["timing"];
        assert_eq!(timing, &metadata["timing"]);
        assert_eq!(timing["limiting_condition"], limit);
        assert_eq!(first["launch_purpose"], "interactive");
        let shutdown = timing["shutdown_unix_seconds"].as_f64().unwrap();
        let started = timing["started_unix_seconds"].as_f64().unwrap();
        let approval_end = metadata["approval_deadline_unix_seconds"].as_f64().unwrap();
        assert!(shutdown <= approval_end - 15.0);
        if limit == "app_timeout" {
            assert!((shutdown - started - 5.0).abs() < 0.01);
        } else {
            assert!((shutdown - (approval_end - 15.0)).abs() < 0.01);
        }
    }
}

#[test]
fn launch_records_allowlisted_inherited_and_effective_conditions_before_exit() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("run");
    let owner_cache = root.path().join("owner-cache");
    let non_utf8 = OsString::from_vec(b"/driver/\xff.json".to_vec());
    let mut command = launch(&support::fixture().join("child"), &directory);
    let approval_state = command
        .get_envs()
        .find_map(|(key, value)| (key == "XDG_STATE_HOME").then(|| value.unwrap().to_owned()))
        .unwrap();
    let child = command
        .current_dir(root.path())
        .env_clear()
        .env("XDG_STATE_HOME", approval_state)
        .env("WGPU_BACKEND", "vulkan")
        .env("WGPU_ADAPTER_NAME", "")
        .env("VK_DRIVER_FILES", &non_utf8)
        .env("XDG_CACHE_HOME", &owner_cache)
        .env("ARKHAM_TEST_SECRET", "private-test-marker")
        .args(["--timeout-seconds", "5"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let metadata = running(&directory);
    let pid = metadata["pid"].as_u64().unwrap();
    let child_environment = fs::read(format!("/proc/{pid}/environ")).unwrap();
    fs::write(directory.join("finish"), "").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());

    let conditions = &metadata["launch_conditions"];
    let environment = &conditions["environment"];
    assert_eq!(conditions["environment_scope"], "allowlist");
    assert_eq!(
        environment["WGPU_BACKEND"],
        serde_json::json!({"inherited":"vulkan", "effective":"vulkan"})
    );
    assert_eq!(
        environment["WGPU_ADAPTER_NAME"],
        serde_json::json!({"inherited":"", "effective":""})
    );
    assert_eq!(
        environment["WGPU_POWER_PREF"],
        serde_json::json!({"inherited":null, "effective":null})
    );
    assert_eq!(
        environment["XDG_CACHE_HOME"],
        serde_json::json!({"inherited":owner_cache, "effective":directory.join("cache")})
    );
    assert_eq!(
        environment["XDG_CONFIG_HOME"],
        serde_json::json!({"inherited":null, "effective":directory.join("config")})
    );
    assert_eq!(
        environment["VK_DRIVER_FILES"],
        serde_json::json!({
            "inherited":{"unix_bytes":b"/driver/\xff.json"},
            "effective":{"unix_bytes":b"/driver/\xff.json"}
        })
    );
    assert!(environment.get("ARKHAM_TEST_SECRET").is_none());
    assert!(!metadata.to_string().contains("private-test-marker"));
    assert!(
        child_environment
            .split(|byte| *byte == 0)
            .any(|entry| { entry == b"VK_DRIVER_FILES=/driver/\xff.json" })
    );
    assert!(child_environment.split(|byte| *byte == 0).any(|entry| {
        entry == format!("XDG_CACHE_HOME={}", directory.join("cache").display()).as_bytes()
    }));
    assert_eq!(
        metadata["environment"],
        serde_json::json!({
            "XDG_CONFIG_HOME":directory.join("config"),
            "XDG_DATA_HOME":directory.join("data"),
            "XDG_CACHE_HOME":directory.join("cache")
        })
    );
    assert_eq!(conditions["supervisor_cwd"], root.path().to_str().unwrap());
    assert_eq!(conditions["executable_staging"], "verified-read-only-copy");
    assert_eq!(conditions["save_staging"], "none");
    assert_eq!(conditions["stdin"], "null");
    assert_eq!(
        conditions["stdout"],
        directory.join("app.log").to_str().unwrap()
    );
    assert_eq!(conditions["stderr"], conditions["stdout"]);
    assert!(conditions["screenshot"].is_null());
    assert_eq!(conditions["quit_after_screenshot"], false);
    assert_eq!(conditions["verify_executable_hash_after_spawn"], true);
    let completed: Value =
        serde_json::from_slice(&fs::read(directory.join("run.json")).unwrap()).unwrap();
    assert_eq!(completed["launch_conditions"], *conditions);
}

#[test]
fn launch_preserves_existing_paths_and_refuses_escape_or_unbounded_timeout() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("run");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("app.log"), "prior evidence").unwrap();
    let binary = support::fixture().join("child");
    let existing = launch(&binary, &directory).output().unwrap();
    assert_eq!(existing.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(directory.join("app.log")).unwrap(),
        "prior evidence"
    );
    for flags in [
        ["--screenshot", "../escape.png"],
        ["--timeout-seconds", "NaN"],
        ["--timeout-seconds", "0"],
        ["--timeout-seconds", "3601"],
        ["--initial-view", "missing"],
        ["--output-format", "missing"],
    ] {
        let fresh = root.path().join("fresh");
        let result = launch(&binary, &fresh).args(flags).output().unwrap();
        assert!(!result.status.success());
        assert!(!fresh.exists());
    }
    let symlink = root.path().join("existing-link");
    std::os::unix::fs::symlink(&directory, &symlink).unwrap();
    assert!(!launch(&binary, &symlink).output().unwrap().status.success());
}

#[test]
fn failed_executable_copy_removes_partial_bytes_and_preserves_sources_and_prior_runs() {
    use std::os::unix::process::CommandExt;

    let root = tempfile::tempdir().unwrap();
    let binary = support::fixture().join("child");
    let original = fs::read(&binary).unwrap();
    assert!(original.len() > 64 * 1024);
    let previous = root.path().join("previous.log");
    fs::write(&previous, "prior evidence").unwrap();
    let directory = root.path().join("failed");
    let mut command = launch(&binary, &directory);
    // SAFETY: these async-signal-safe calls affect only the new test subprocess.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let limit = libc::rlimit {
                rlim_cur: 64 * 1024,
                rlim_max: 64 * 1024,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        fs::read_dir(&directory).unwrap().next().is_none(),
        "a failed staging copy must leave no partial executable or temporary file"
    );
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains(directory.join("arkham-tabletop").to_str().unwrap()),
        "{error}"
    );
    assert!(
        error.contains(&format!("{} bytes", original.len())),
        "{error}"
    );
    assert!(error.contains("File too large"), "{error}");
    assert_eq!(fs::read(binary).unwrap(), original);
    assert_eq!(fs::read_to_string(previous).unwrap(), "prior evidence");
}

fn process_is_alive(pid: u64) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        !stat
            .rsplit_once(')')
            .unwrap()
            .1
            .trim_start()
            .starts_with('Z')
    })
}

#[test]
fn timeout_cleans_resistant_owned_group_and_leaves_unrelated_process_alive() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("run");
    let binary = support::fixture().join("child");
    let mut unrelated = Command::new(&binary)
        .arg("--fixture-descendant")
        .spawn()
        .unwrap();
    let output = launch(&binary, &directory)
        .args(["--entry", "gathering"])
        .args(["--timeout-seconds", "0.3", "--output-format", "summary"])
        .env("ARKHAM_FIXTURE_IGNORE_TERM", "1")
        .env("ARKHAM_FIXTURE_DESCENDANT", "1")
        .output()
        .unwrap();
    let unrelated_alive = unrelated.try_wait().unwrap().is_none();
    unrelated.kill().unwrap();
    unrelated.wait().unwrap();
    assert!(unrelated_alive);
    assert_eq!(
        output.status.code(),
        Some(124),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let completed: Value =
        serde_json::from_slice(&fs::read(directory.join("run.json")).unwrap()).unwrap();
    assert_eq!(completed["status"], "timed-out");
    let events = summary_events(&output.stdout, &directory, &completed);
    assert_eq!(events[1]["exit_code"], 124);
    assert_eq!(completed["returncode"], -9);
    assert!(!process_is_alive(completed["pid"].as_u64().unwrap()));
    let descendant: u64 = fs::read_to_string(directory.join("descendant.pid"))
        .unwrap()
        .parse()
        .unwrap();
    assert!(!process_is_alive(descendant));
    assert_eq!(
        fs::read_to_string(directory.join("session.json")).unwrap(),
        "autosaved copy"
    );
}

#[test]
fn interruption_cleans_owned_child_and_records_honest_status() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("run");
    let child = launch(&support::fixture().join("child"), &directory)
        .args(["--timeout-seconds", "5", "--output-format", "summary"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let metadata = running(&directory);
    assert!(metadata.get("initial_view").is_some_and(Value::is_null));
    assert!(
        metadata["argv"]
            .as_array()
            .unwrap()
            .iter()
            .all(|arg| arg != "--initial-view")
    );
    // SAFETY: signal only the supervisor spawned and still owned by this test.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(130));
    assert!(!process_is_alive(metadata["pid"].as_u64().unwrap()));
    let completed: Value =
        serde_json::from_slice(&fs::read(directory.join("run.json")).unwrap()).unwrap();
    assert_eq!(completed["status"], "interrupted-or-failed");
    let events = summary_events(&output.stdout, &directory, &completed);
    assert_eq!(events[1]["exit_code"], 130);
    assert!(String::from_utf8_lossy(&output.stderr).contains("Launch interrupted"));
}

#[test]
fn timeout_cleans_the_owned_group_after_its_leader_executes_another_program() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("run");
    let child = launch(&support::fixture().join("child"), &directory)
        .args(["--timeout-seconds", "0.5"])
        .env("ARKHAM_FIXTURE_EXEC_HANDOFF", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let metadata = running(&directory);
    let pid = metadata["pid"].as_u64().unwrap();
    let output = child.wait_with_output().unwrap();
    let leaked = process_is_alive(pid);
    if leaked {
        // SAFETY: clean the exact test-owned group even on the expected red run.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    assert_eq!(
        output.status.code(),
        Some(124),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!leaked, "the exec handoff escaped timeout cleanup");
    let completed: Value =
        serde_json::from_slice(&fs::read(directory.join("run.json")).unwrap()).unwrap();
    assert_eq!(completed["status"], "timed-out");
}
