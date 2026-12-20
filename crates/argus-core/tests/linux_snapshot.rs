#![cfg(target_os = "linux")]

use argus_core::procfs::LinuxCollector;

#[test]
fn samples_real_linux_processes_and_memory() {
    let mut collector = LinuxCollector::new().unwrap();
    let before = collector.sample().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    let after = collector.sample().unwrap();
    assert!(after.system.mem_total > 0 && after.system.logical_cpus > 0);
    assert!(after.system.mem_used <= after.system.mem_total);
    assert_eq!(after.seq, before.seq + 1);
    assert_eq!(after.system.cores.len(), after.system.logical_cpus as usize);
    assert!(after.system.cores.iter().any(Option::is_some));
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
