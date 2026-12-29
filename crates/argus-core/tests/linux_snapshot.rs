#![cfg(target_os = "linux")]

use argus_core::procfs::{EndTaskAccess, LinuxCollector, terminate_task};

#[test]
fn terminate_targets_only_the_selected_instance() {
    use std::{os::unix::process::ExitStatusExt, process::Command};

    let mut child = Command::new("sleep").arg("10").spawn().unwrap();
    let pid = child.id();
    let snapshot = LinuxCollector::new().unwrap().sample().unwrap();
    let row = snapshot
        .processes
        .iter()
        .find(|row| row.pid == pid)
        .unwrap();
    let key = row.instance_key.as_deref().unwrap();
    assert_eq!(row.end_task_access, EndTaskAccess::Available);
    assert_eq!(
        terminate_task(pid, "stale").unwrap_err().raw_os_error(),
        Some(libc::ESRCH)
    );
    assert!(child.try_wait().unwrap().is_none());
    terminate_task(pid, key).unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
    assert!(terminate_task(pid, key).is_err());
}

#[test]
fn protected_rows_disable_termination() {
    let snapshot = LinuxCollector::new().unwrap().sample().unwrap();
    for pid in [1, std::process::id()] {
        let row = snapshot
            .processes
            .iter()
            .find(|row| row.pid == pid)
            .unwrap();
        assert_eq!(row.end_task_access, EndTaskAccess::Protected);
        assert_eq!(
            terminate_task(pid, row.instance_key.as_deref().unwrap())
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EPERM)
        );
    }
    // Container PID namespaces may hide the host's kernel threads.
    if let Some(task) = snapshot
        .processes
        .iter()
        .find(|r| r.pid == 2 && r.name.as_ref() == "kthreadd")
    {
        assert_eq!(task.end_task_access, EndTaskAccess::Protected);
    }
}

#[test]
fn samples_real_linux_processes_and_memory() {
    let mut collector = LinuxCollector::new().unwrap();
    let before = collector.sample().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    let after = collector.sample().unwrap();
    assert!(after.system.mem_total > 0 && after.system.logical_cpus > 0);
    assert!(after.system.mem_used <= after.system.mem_total);
    assert_eq!(after.seq, before.seq + 1);
    // Offline CPU numbers leave gaps; a newly online CPU has no baseline yet.
    let online = after.system.logical_cpus as usize;
    let measured = after.system.cores.iter().flatten().count();
    assert!(after.system.cores.len() >= online);
    assert!((1..=online).contains(&measured));
    assert!((0. ..=100.).contains(&after.system.cpu));
    let identity = |snapshot: &argus_core::Snapshot| {
        let process = snapshot
            .processes
            .iter()
            .find(|row| row.pid == std::process::id())
            .unwrap();
        assert!(process.working_set > 0);
        assert!(process.threads > 0);
        process.instance_key.clone()
    };
    assert_eq!(identity(&before), identity(&after));
}

#[test]
fn tree_termination_checks_live_parentage_and_the_confirmed_root() {
    use argus_core::procfs::TaskTree;
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };

    let mut root = Command::new("sh")
        .args(["-c", "sleep 20 & echo $!; wait"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(root.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let child: u32 = line.trim().parse().unwrap();
    let mut other = Command::new("sleep").arg("20").spawn().unwrap();
    let mut snapshot = LinuxCollector::new().unwrap().sample().unwrap();
    let rows = &mut snapshot.processes;
    let key = rows
        .iter()
        .find(|r| r.pid == root.id())
        .unwrap()
        .instance_key
        .clone()
        .unwrap();
    let actual = TaskTree::from_snapshot(rows, root.id(), &key).unwrap();
    assert_eq!(actual.descendants(), 1);
    assert!(TaskTree::from_snapshot(rows, root.id(), "stale").is_none());
    // Simulate an outdated edge in the displayed snapshot.
    rows.iter_mut().find(|r| r.pid == other.id()).unwrap().ppid = root.id();
    let confirmed = TaskTree::from_snapshot(rows, root.id(), &key).unwrap();
    assert_eq!(confirmed.descendants(), 2);
    rows.iter_mut()
        .find(|r| r.pid == root.id())
        .unwrap()
        .instance_key = Some("stale".into());
    let stale = TaskTree::from_snapshot(rows, root.id(), "stale").unwrap();
    assert!(stale.request_end().is_err());
    assert!(root.try_wait().unwrap().is_none());
    assert_eq!(confirmed.request_end().unwrap(), (2, 1));
    root.wait().unwrap();
    let running = || {
        std::fs::read_to_string(format!("/proc/{child}/stat"))
            .is_ok_and(|s| !s.contains(") Z ") && !s.contains(") X "))
    };
    for _ in 0..50 {
        if !running() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!running());
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();
}

#[test]
fn replacing_a_running_executable_preserves_its_name_including_a_literal_suffix() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("argus-replaced-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("program (deleted)");
    // Other tests spawn processes concurrently. Keep the writable executable descriptor
    // in the copy process so that none of those children can inherit it before exec.
    assert!(
        std::process::Command::new("cp")
            .arg("/usr/bin/sleep")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let mut child = std::process::Command::new(&exe).arg("30").spawn().unwrap();
    let pid = child.id();
    let mut collector = LinuxCollector::new().unwrap();
    let before = collector.sample().unwrap();
    std::fs::hard_link(&exe, dir.join("old-inode")).unwrap();
    std::fs::remove_file(&exe).unwrap();
    std::fs::copy("/usr/bin/true", &exe).unwrap();
    let after = collector.sample().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    for snap in [before, after] {
        let row = snap.processes.iter().find(|p| p.pid == pid).unwrap();
        assert_eq!(row.path.as_deref(), exe.to_str());
    }
}
