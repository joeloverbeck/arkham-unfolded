use std::{fs, path::Path, process::Command};
mod support;

const OTHER_REVISION: &str = "3121c60b39744f8cd92e46ce3d634d7674897ebb";

fn drift_line(text: &str, name: &str, from: &str, to: &str) -> String {
    let mut moved = 0;
    let lines: Vec<_> = text
        .lines()
        .map(|line| {
            if line.starts_with(&format!("{name} = ")) && line.contains("unfolded-tabletop") {
                moved += 1;
                line.replace(from, to)
            } else {
                line.to_owned()
            }
        })
        .collect();
    assert_eq!(moved, 1, "{name}");
    lines.join("\n")
}

#[test]
fn the_launcher_checks_aligned_drifted_and_short_pins_through_arkham_tools() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for path in [
        "scripts/check-shared-pins",
        "Cargo.toml",
        "tools/Cargo.toml",
        "Cargo.lock",
    ] {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::copy(repository.join(path), root.join(path)).unwrap();
    }
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink(support::fixture().join("child"), bin.join("cargo")).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = || {
        Command::new("bash")
            .arg(root.join("scripts/check-shared-pins"))
            .env("PATH", &path)
            .env("ARKHAM_FIXTURE_TOOLS", env!("CARGO_BIN_EXE_arkham-tools"))
            .current_dir(root)
            .output()
            .unwrap()
    };

    let root_manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let tools_manifest = fs::read_to_string(root.join("tools/Cargo.toml")).unwrap();
    let revision = tools_manifest.split_once("rev = \"").unwrap().1[..40].to_owned();

    let aligned = run();
    let stdout = String::from_utf8_lossy(&aligned.stdout);
    assert!(
        aligned.status.success(),
        "{}",
        String::from_utf8_lossy(&aligned.stderr)
    );
    assert!(stdout.contains(&revision), "{stdout}");
    assert!(stdout.contains("Cargo.lock: Bevy "), "{stdout}");

    for (manifest, original, name) in [
        ("Cargo.toml", &root_manifest, "unfolded-random"),
        ("Cargo.toml", &root_manifest, "wgpu-hal"),
        ("tools/Cargo.toml", &tools_manifest, "unfolded-dev-tools"),
    ] {
        fs::write(
            root.join(manifest),
            drift_line(original, name, &revision, OTHER_REVISION),
        )
        .unwrap();
        let drifted = run();
        let stderr = String::from_utf8_lossy(&drifted.stderr);
        assert_eq!(drifted.status.code(), Some(1), "{name}: {stderr}");
        assert!(stderr.contains("name 2 revisions"), "{name}: {stderr}");
        assert!(
            stderr.contains(&format!("  {revision}\n"))
                && stderr.contains(&format!("  {OTHER_REVISION}\n")),
            "{name}: {stderr}"
        );
        fs::write(root.join(manifest), original).unwrap();
    }

    // One Bevy package a patch release ahead of `bevy` is a second Bevy version.
    let lockfile = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    let field = "name = \"bevy_ecs\"\nversion = \"";
    let start = lockfile.find(field).unwrap() + field.len();
    let end = start + lockfile[start..].find('"').unwrap();
    let (minor, patch) = lockfile[start..end].rsplit_once('.').unwrap();
    let ahead = format!("{minor}.{}", patch.parse::<u32>().unwrap() + 1);
    fs::write(
        root.join("Cargo.lock"),
        format!("{}{ahead}{}", &lockfile[..start], &lockfile[end..]),
    )
    .unwrap();
    let drifted = run();
    let stderr = String::from_utf8_lossy(&drifted.stderr);
    assert_eq!(drifted.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(&format!("at {ahead}")), "{stderr}");
    assert!(stderr.contains("bevy_ecs"), "{stderr}");
    fs::write(root.join("Cargo.lock"), lockfile).unwrap();

    fs::write(
        root.join("tools/Cargo.toml"),
        drift_line(&tools_manifest, "unfolded-dev-tools", &revision, "0510364"),
    )
    .unwrap();
    let short = run();
    let stderr = String::from_utf8_lossy(&short.stderr);
    assert_eq!(short.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("40-character hexadecimal"), "{stderr}");
}
