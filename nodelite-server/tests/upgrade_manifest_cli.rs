use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be after epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "nodelite-upgrade-manifest-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temporary test directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cli_manifest_uses_final_config_and_passkey_paths_not_staging_paths() {
    let temp = TempDir::new();
    let install_root = temp.path().join("install");
    let target_config = install_root.join("config/server.toml");
    let stage_a = temp.path().join("stage-a/server.toml");
    let stage_b = temp.path().join("stage-b/server.toml");
    fs::create_dir_all(target_config.parent().expect("target parent"))
        .expect("create target config directory");
    fs::create_dir_all(stage_a.parent().expect("stage a parent"))
        .expect("create first staging directory");
    fs::create_dir_all(stage_b.parent().expect("stage b parent"))
        .expect("create second staging directory");

    let config =
        "[server]\nlisten = '127.0.0.1:20043'\npublic_base_url = 'https://example.invalid'\n";
    fs::write(&stage_a, config).expect("write first staged config");
    fs::write(&stage_b, config).expect("write second staged config");
    fs::write(
        stage_a.with_file_name("passkeys.json"),
        "staging sentinel A",
    )
    .expect("write first staging sentinel");
    fs::write(
        stage_b.with_file_name("passkeys.json"),
        "staging sentinel B",
    )
    .expect("write second staging sentinel");

    let run_manifest = |staged_config: &Path| {
        let output = Command::new(env!("CARGO_BIN_EXE_nodelite-server"))
            .current_dir(&install_root)
            .arg("--config")
            .arg(staged_config)
            .arg("upgrade-manifest")
            .arg("--target-config")
            .arg(&target_config)
            .output()
            .expect("run upgrade-manifest subcommand");
        assert!(
            output.status.success(),
            "upgrade-manifest failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("manifest should be UTF-8")
    };

    let first = run_manifest(&stage_a);
    let second = run_manifest(&stage_b);
    assert_eq!(
        first, second,
        "staging location must not affect the manifest"
    );
    assert!(first.contains(&format!("path={}\n", target_config.display())));
    assert!(first.contains(&format!(
        "path={}\n",
        target_config.with_file_name("passkeys.json").display()
    )));
    assert!(!first.contains(&stage_a.display().to_string()));
    assert!(!first.contains(&stage_b.display().to_string()));
}
