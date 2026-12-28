#![cfg(target_os = "linux")]

#[test]
fn snapshot_reports_measured_cpu_without_a_desktop_session() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_argus"))
        .arg("--snapshot")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(output.status.success());
    let snapshot: argus_core::Snapshot = serde_json::from_slice(&output.stdout).unwrap();
    assert!(snapshot.system.cores.iter().any(Option::is_some));
}
