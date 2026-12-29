//! Read-only inventory queries run on a worker only while the matching page is open.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fs,
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    process::Command,
};

use argus_core::i18n::text;
use argus_view_logic::page::Page;

#[derive(Clone)]
pub(super) enum Target {
    Service {
        unit: String,
        user: bool,
        active: bool,
        masked: bool,
    },
    Startup {
        source: PathBuf,
        hidden: bool,
        eligible: bool,
    },
    Socket,
}

pub(super) struct Entry {
    pub id: String,
    pub cells: Vec<String>,
    pub target: Target,
    pub group: String,
}

pub(super) fn collect(page: Page) -> io::Result<Vec<Entry>> {
    match page {
        Page::Services => services(),
        Page::Startup => startup(),
        Page::Network => sockets(),
        _ => Ok(Vec::new()),
    }
}

fn systemctl(user: bool, args: &[&str]) -> io::Result<String> {
    let mut command = Command::new("systemctl");
    if user {
        command.arg("--user");
    }
    let out = command
        .args(["--no-pager", "--no-ask-password"])
        .args(args)
        .env("LC_ALL", "C")
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A template such as `foo@.service` only runs as a named instance
/// (`foo@bar.service`); systemd refuses to start the template itself.
fn is_template(unit: &str) -> bool {
    unit.ends_with("@.service")
}

/// The unit a service control acts on, if the action applies to this row.
pub(super) fn service_control<'a>(target: &'a Target, verb: &str) -> Option<&'a str> {
    let Target::Service {
        unit,
        user: true,
        active,
        masked,
    } = target
    else {
        return None;
    };
    let allowed = match verb {
        "start" => !active && !masked,
        "restart" => *active && !masked,
        "stop" => *active,
        _ => false,
    };
    (allowed && !is_template(unit)).then_some(unit.as_str())
}

pub(super) fn service_action(unit: &str, verb: &str) -> io::Result<()> {
    if !matches!(verb, "start" | "stop" | "restart")
        || !unit.ends_with(".service")
        || is_template(unit)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    systemctl(true, &[verb, "--", unit]).map(drop)
}

fn services() -> io::Result<Vec<Entry>> {
    let mut rows = Vec::new();
    let mut found = false;
    for user in [false, true] {
        let Ok(payload) = systemctl(
            user,
            &[
                "show",
                "--all",
                "--type=service",
                "--property=Id,Description,MainPID,ActiveState,SubState,UnitFileState,LoadState",
                "*.service",
            ],
        ) else {
            continue;
        };
        found = true;
        let files = systemctl(user, &["list-unit-files", "--type=service", "--no-legend"])
            .unwrap_or_default();
        rows.extend(service_rows(user, &payload, &files));
    }
    if found {
        Ok(rows)
    } else {
        Err(io::Error::other("systemd · D-Bus"))
    }
}

/// Rows for one manager from `systemctl show` and `systemctl list-unit-files`.
fn service_rows(user: bool, payload: &str, files: &str) -> Vec<Entry> {
    let mut rows = Vec::new();
    let mut units = HashSet::new();
    let mut insert = |unit: &str, description: &str, pid: &str, state: &str, startup: &str| {
        if unit.is_empty() || !units.insert(unit.to_string()) {
            return;
        }
        let active = state == "active";
        let status = match state {
            "active" => text("services.state.running"),
            "inactive" => text("services.state.stopped"),
            "failed" => text("services.state.failed"),
            "activating" => text("services.state.startPending"),
            "deactivating" => text("services.state.stopPending"),
            other => other.to_string(),
        };
        let start_type = match startup {
            "enabled" | "enabled-runtime" => text("services.startType.auto"),
            "disabled" => text("services.startType.manual"),
            "masked" | "masked-runtime" => text("services.startType.disabled"),
            other => other.to_string(),
        };
        rows.push(Entry {
            id: format!("{user}/{unit}"),
            group: if state == "failed" { "inactive" } else { state }.into(),
            cells: vec![
                description.to_string(),
                unit.into(),
                if pid == "0" {
                    String::new()
                } else {
                    pid.into()
                },
                status,
                start_type,
                if user {
                    "systemd --user".into()
                } else {
                    "systemd".into()
                },
            ],
            target: Target::Service {
                unit: unit.into(),
                user,
                active,
                masked: matches!(startup, "masked" | "masked-runtime"),
            },
        });
    };
    for block in payload.split("\n\n") {
        let p: HashMap<_, _> = block
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();
        let get = |key| p.get(key).copied().unwrap_or("");
        // `show --all` also lists units that are only referenced (by a
        // dependency, for instance) and have no unit file: not installed.
        if get("LoadState") == "not-found" {
            continue;
        }
        insert(
            get("Id"),
            get("Description"),
            get("MainPID"),
            get("ActiveState"),
            if get("LoadState") == "masked" {
                "masked"
            } else {
                get("UnitFileState")
            },
        );
    }
    for line in files.lines() {
        let mut fields = line.split_whitespace();
        if let (Some(unit), Some(mode)) = (fields.next(), fields.next()) {
            if mode != "alias" {
                insert(
                    unit,
                    unit.trim_end_matches(".service"),
                    "",
                    "inactive",
                    mode,
                );
            }
        }
    }
    rows
}

pub(super) fn config_home() -> io::Result<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .ok_or(io::ErrorKind::NotFound.into())
}

pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}

fn main_section(contents: &str) -> HashMap<&str, &str> {
    let mut main = false;
    let mut values = HashMap::new();
    for line in contents.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        if main && !line.starts_with('#') {
            if let Some((key, value)) = line.split_once('=') {
                values.insert(key.trim(), value.trim());
            }
        }
    }
    values
}

/// The user's autostart folder and the system ones, in XDG precedence order.
fn autostart_dirs() -> io::Result<(PathBuf, Vec<PathBuf>)> {
    let local = config_home()?.join("autostart");
    let system = env::var_os("XDG_CONFIG_DIRS")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    let system = env::split_paths(&system)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("autostart"))
        .collect();
    Ok((local, system))
}

fn startup() -> io::Result<Vec<Entry>> {
    let (local, system) = autostart_dirs()?;
    startup_in(
        &local,
        &system,
        &env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
    )
}

fn startup_in(local: &Path, system: &[PathBuf], desktops: &str) -> io::Result<Vec<Entry>> {
    let locale = argus_core::i18n::locale().tag();
    let language = locale.split('-').next().unwrap_or(locale);
    let regional_name = format!("Name[{}]", locale.replace('-', "_"));
    let language_name = format!("Name[{language}]");
    let mut entries = BTreeMap::new();
    let mut failure = None;
    for dir in std::iter::once(local).chain(system.iter().map(PathBuf::as_path)) {
        let files = match fs::read_dir(dir) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            // One unreadable location must not hide the entries of the others.
            Err(e) => {
                failure.get_or_insert(e);
                continue;
            }
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                continue;
            }
            let key = file.file_name().to_string_lossy().into_owned();
            if entries.contains_key(&key) {
                continue;
            }
            let Ok(contents) = fs::read_to_string(&path) else {
                continue;
            };
            let fields = main_section(&contents);
            let get = |k| fields.get(k).copied().unwrap_or("");
            let mask = dir == local && bare_mask(&contents, &fields);
            let hidden = is_hidden(&fields) || mask;
            let matches = |list: &str| {
                list.split(';')
                    .filter(|v| !v.is_empty())
                    .any(|v| desktops.split(':').any(|d| d == v))
            };
            let try_exec = get("TryExec");
            let executable = |p: &Path| {
                use std::os::unix::fs::PermissionsExt;
                p.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            };
            let eligible = (mask || has_startup_command(&fields))
                && (get("OnlyShowIn").is_empty() || matches(get("OnlyShowIn")))
                && !matches(get("NotShowIn"))
                && (try_exec.is_empty()
                    || if try_exec.contains('/') {
                        executable(Path::new(try_exec))
                    } else {
                        env::split_paths(&env::var_os("PATH").unwrap_or_default())
                            .any(|p| executable(&p.join(try_exec)))
                    });
            let name = [regional_name.as_str(), language_name.as_str(), "Name"]
                .into_iter()
                .map(get)
                .find(|value| !value.is_empty())
                .unwrap_or(&key);
            let cells = vec![
                name.into(),
                get("X-KDE-PluginInfo-Author").into(),
                text(if hidden || !eligible {
                    "common.disabled"
                } else {
                    "common.enabled"
                }),
                text(if dir == local {
                    "startup.location.userFolder"
                } else {
                    "startup.location.commonFolder"
                }),
                get("Exec").into(),
            ];
            entries.insert(
                key.clone(),
                Entry {
                    id: key,
                    cells,
                    group: if !hidden && eligible { "on" } else { "off" }.into(),
                    target: Target::Startup {
                        source: path,
                        hidden,
                        eligible,
                    },
                },
            );
        }
    }
    match failure {
        Some(error) if entries.is_empty() => Err(error),
        _ => Ok(entries.into_values().collect()),
    }
}

pub(super) fn toggle_startup(source: &Path, previously_hidden: bool) -> io::Result<()> {
    let (local, system) = autostart_dirs()?;
    let name = source.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    // The entry a user copy overrides: the first one in XDG_CONFIG_DIRS order.
    let shadowed = system.iter().map(|d| d.join(name)).find(|p| p.is_file());
    toggle_at(
        source,
        &local.join(name),
        previously_hidden,
        shadowed.as_deref(),
    )
}

fn is_hidden(fields: &HashMap<&str, &str>) -> bool {
    fields
        .get("Hidden")
        .is_some_and(|s| s.eq_ignore_ascii_case("true"))
}

// Older versions could leave a user mask as Hidden=false without restoring its
// launch command. Treat that file as disabled until the user enables it again.
fn bare_mask(raw: &str, fields: &HashMap<&str, &str>) -> bool {
    fields.len() == 1
        && fields.contains_key("Hidden")
        && raw
            .lines()
            .map(str::trim)
            .all(|line| !line.starts_with('[') || line == "[Desktop Entry]")
}

fn has_startup_command(fields: &HashMap<&str, &str>) -> bool {
    fields.get("Exec").is_some_and(|s| !s.trim().is_empty())
}

/// `raw` with a single `Hidden` key in its main section.
fn with_hidden(raw: &str, hidden: bool) -> String {
    let mut output = String::new();
    let mut main = false;
    for line in raw.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            main = l == "[Desktop Entry]";
            output.push_str(line);
            output.push('\n');
            if main {
                output.push_str(if hidden {
                    "Hidden=true\n"
                } else {
                    "Hidden=false\n"
                });
            }
        } else if !(main
            && l.split_once('=')
                .is_some_and(|(key, _)| key.trim() == "Hidden"))
        {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

fn toggle_at(
    source: &Path,
    dest: &Path,
    previously_hidden: bool,
    shadowed: Option<&Path>,
) -> io::Result<()> {
    if dest != source && dest.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let raw = fs::read_to_string(source)?;
    let fields = main_section(&raw);
    let mask = source == dest && bare_mask(&raw, &fields);
    if fields.is_empty() || (is_hidden(&fields) || mask) != previously_hidden {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if previously_hidden && !has_startup_command(&fields) {
        // Without Exec the session starts nothing. A user copy that holds
        // nothing but Hidden only masks the system entry: enabling it means
        // bringing that entry back. Anything else is refused rather than
        // reported as enabled while it still cannot start.
        let Some(system) = shadowed.filter(|_| mask) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let raw = fs::read_to_string(system)?;
        let fields = main_section(&raw);
        if !has_startup_command(&fields) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        return if is_hidden(&fields) {
            // The system entry is disabled as well: keep an enabled copy.
            atomic_write(dest, with_hidden(&raw, false).as_bytes())
        } else {
            fs::remove_file(dest)
        };
    }
    atomic_write(dest, with_hidden(&raw, !previously_hidden).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{
        Target, endpoint, is_template, main_section, service_action, service_control, service_rows,
        startup_in, toggle_at,
    };
    use std::{fs, io, path::Path};
    #[test]
    fn startup_override_roundtrip_keeps_actions_and_system_entry() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.desktop");
        let local = dir.path().join("user/example.desktop");
        let text = "[Desktop Entry]\nName=Argus Test\nExec=/bin/true\n[Desktop Action Extra]\nHidden=true\n";
        fs::write(&original, text).unwrap();
        toggle_at(&original, &local, false, None).unwrap();
        assert_eq!(
            main_section(&fs::read_to_string(&local).unwrap())["Hidden"],
            "true"
        );
        assert!(toggle_at(&original, &local, false, None).is_err());
        toggle_at(&local, &local, true, Some(original.as_path())).unwrap();
        let raw = fs::read_to_string(local).unwrap();
        assert_eq!(main_section(&raw)["Hidden"], "false");
        assert!(raw.ends_with("[Desktop Action Extra]\nHidden=true\n"));
        assert_eq!(fs::read_to_string(original).unwrap(), text);
    }

    const SYSTEM_ENTRY: &str =
        "[Desktop Entry]\nType=Application\nName=Argus Test\nExec=/usr/bin/argus-test --tray\n";

    /// A user folder and a system folder holding `example.desktop`.
    fn masked(system: &str, user: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        for (dir, text) in [("system/autostart", system), ("user/autostart", user)] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
            fs::write(root.path().join(dir).join("example.desktop"), text).unwrap();
        }
        let user = root.path().join("user/autostart/example.desktop");
        (root, user)
    }

    fn startup_rows(root: &Path) -> Vec<super::Entry> {
        startup_in(
            &root.join("user/autostart"),
            &[root.join("system/autostart")],
            "",
        )
        .unwrap()
    }

    #[test]
    fn enabling_a_bare_mask_brings_back_the_system_entry() {
        let (root, user) = masked(SYSTEM_ENTRY, "[Desktop Entry]\nHidden=true\n");
        let system = root.path().join("system/autostart/example.desktop");
        let before = startup_rows(root.path());
        assert_eq!(before[0].group, "off");
        assert_eq!(before[0].cells[4], "");

        toggle_at(&user, &user, true, Some(system.as_path())).unwrap();
        assert!(
            !user.exists(),
            "the mask must not keep overriding the entry"
        );
        assert_eq!(fs::read_to_string(&system).unwrap(), SYSTEM_ENTRY);
        let after = startup_rows(root.path());
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].group, "on");
        assert_eq!(after[0].cells[0], "Argus Test");
        assert_eq!(after[0].cells[4], "/usr/bin/argus-test --tray");
    }

    #[test]
    fn old_empty_enabled_override_can_be_repaired_from_the_table() {
        let (root, user) = masked(SYSTEM_ENTRY, "[Desktop Entry]\nHidden=false\n");
        let system = root.path().join("system/autostart/example.desktop");
        let before = startup_rows(root.path());
        assert_eq!(before[0].group, "off");
        let Target::Startup { hidden, .. } = before[0].target else {
            panic!()
        };
        toggle_at(&user, &user, hidden, Some(system.as_path())).unwrap();
        assert_eq!(
            startup_rows(root.path())[0].cells[4],
            "/usr/bin/argus-test --tray"
        );
    }

    #[test]
    fn entries_without_an_autostart_command_stay_disabled() {
        let entry = "[Desktop Entry]\nType=Application\nDBusActivatable=true\n";
        let (root, user) = masked(entry, "[Desktop Entry]\nHidden=true\n");
        let system = root.path().join("system/autostart/example.desktop");
        assert!(toggle_at(&user, &user, true, Some(system.as_path())).is_err());
        fs::remove_file(user).unwrap();
        assert_eq!(startup_rows(root.path())[0].group, "off");
    }

    #[test]
    fn enabling_a_mask_over_a_hidden_system_entry_keeps_an_enabled_copy() {
        let system_text = format!("{SYSTEM_ENTRY}Hidden=true\n");
        let (root, user) = masked(&system_text, "[Desktop Entry]\nHidden=true\n");
        let system = root.path().join("system/autostart/example.desktop");
        toggle_at(&user, &user, true, Some(system.as_path())).unwrap();
        let raw = fs::read_to_string(&user).unwrap();
        let fields = main_section(&raw);
        assert_eq!(fields["Hidden"], "false");
        assert_eq!(fields["Exec"], "/usr/bin/argus-test --tray");
        assert_eq!(fields["Type"], "Application");
        assert_eq!(fs::read_to_string(&system).unwrap(), system_text);
        assert_eq!(startup_rows(root.path())[0].group, "on");
    }

    #[test]
    fn enabling_a_customised_copy_keeps_its_own_values() {
        let custom = "[Desktop Entry]\nType=Application\nName=Mine\nExec=/opt/mine --quiet\nX-GNOME-Autostart-Delay=5\nHidden=true\n";
        let (root, user) = masked(SYSTEM_ENTRY, custom);
        let system = root.path().join("system/autostart/example.desktop");
        toggle_at(&user, &user, true, Some(system.as_path())).unwrap();
        let raw = fs::read_to_string(&user).unwrap();
        let fields = main_section(&raw);
        assert_eq!(fields["Hidden"], "false");
        assert_eq!(fields["Name"], "Mine");
        assert_eq!(fields["Exec"], "/opt/mine --quiet");
        assert_eq!(fields["X-GNOME-Autostart-Delay"], "5");
    }

    #[test]
    fn a_mask_without_a_system_entry_is_not_reported_as_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("example.desktop");
        let mask = "[Desktop Entry]\nHidden=true\n";
        fs::write(&user, mask).unwrap();
        assert_eq!(
            toggle_at(&user, &user, true, None).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read_to_string(&user).unwrap(), mask);
    }

    #[test]
    fn an_unreadable_location_keeps_the_other_startup_entries() {
        let root = tempfile::tempdir().unwrap();
        let good = root.path().join("good/autostart");
        fs::create_dir_all(&good).unwrap();
        fs::write(good.join("good.desktop"), SYSTEM_ENTRY).unwrap();
        // `autostart` is a regular file here: read_dir fails with ENOTDIR.
        fs::create_dir_all(root.path().join("bad")).unwrap();
        let bad = root.path().join("bad/autostart");
        fs::write(&bad, "").unwrap();
        let local = root.path().join("home/autostart");

        let rows = startup_in(&local, &[bad.clone(), good], "").unwrap();
        let ids: Vec<_> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["good.desktop"]);
        assert!(startup_in(&local, &[bad], "").is_err());
    }

    #[test]
    fn failed_services_are_listed_as_stopped() {
        let show = "Id=broken.service\nDescription=Broken\nMainPID=0\nActiveState=failed\nSubState=failed\nUnitFileState=static\nLoadState=loaded\n";
        let rows = service_rows(true, show, "");
        assert_eq!(rows.len(), 1);
        // Key used by the "Stopped" filter in tables.rs.
        assert_eq!(rows[0].group, "inactive");
        assert_eq!(
            service_control(&rows[0].target, "start"),
            Some("broken.service")
        );
        assert_eq!(service_control(&rows[0].target, "stop"), None);
    }

    #[test]
    fn services_leave_out_missing_units() {
        let show = "Id=present.service\nDescription=Present\nMainPID=0\nActiveState=inactive\nSubState=dead\nUnitFileState=disabled\nLoadState=loaded\n\nId=gone.service\nDescription=gone.service\nMainPID=0\nActiveState=inactive\nSubState=dead\nUnitFileState=\nLoadState=not-found\n";
        let files = "present.service disabled enabled\nworker@.service static -\n";
        let rows = service_rows(true, show, files);
        let ids: Vec<_> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["true/present.service", "true/worker@.service"]);
    }

    #[test]
    fn masked_services_can_only_be_stopped_while_active() {
        let payload = "Id=already-running.service\nLoadState=masked\nActiveState=active";
        let files = "persist.service masked disabled\nruntime.service masked-runtime disabled";
        let rows = service_rows(true, payload, files);
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert!(service_control(&row.target, "start").is_none());
            assert!(service_control(&row.target, "restart").is_none());
            assert_eq!(
                service_control(&row.target, "stop").is_some(),
                row.group == "active"
            );
        }
    }

    #[test]
    fn templates_cannot_be_started_without_an_instance() {
        let service = |unit: &str, active| Target::Service {
            unit: unit.into(),
            user: true,
            active,
            masked: false,
        };
        assert!(is_template("worker@.service"));
        assert!(!is_template("worker@one.service"));
        assert_eq!(
            service_control(&service("worker@.service", false), "start"),
            None
        );
        assert_eq!(
            service_control(&service("worker@one.service", false), "start"),
            Some("worker@one.service")
        );
        assert_eq!(
            service_control(&service("plain.service", true), "stop"),
            Some("plain.service")
        );
        assert_eq!(
            service_control(&service("plain.service", true), "start"),
            None
        );
        assert_eq!(
            service_action("worker@.service", "start")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    #[test]
    #[cfg(target_endian = "little")]
    fn decodes_kernel_endpoints() {
        assert_eq!(
            endpoint("0100007F:01BB"),
            Some(("127.0.0.1".into(), "443".into()))
        );
        assert_eq!(
            endpoint("00000000000000000000000001000000:0050"),
            Some(("::1".into(), "80".into()))
        );
        assert_eq!(endpoint("0000:01BB"), None);
    }
    #[test]
    fn sockets_only_show_a_peer_when_connected() {
        use std::net::{TcpListener, UdpSocket};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        // Some systems disable IPv6. Exercise its procfs representation whenever available.
        let listener6 = TcpListener::bind("[::1]:0").ok();
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.connect(receiver.local_addr().unwrap()).unwrap();

        let rows = super::sockets().unwrap();
        let pid = std::process::id().to_string();
        let check = |proto: &str, port: u16, address: &str, peer_port: &str| {
            let row = rows
                .iter()
                .find(|r| {
                    r.id.starts_with(proto) && r.cells[1] == pid && r.cells[4] == port.to_string()
                })
                .unwrap();
            assert_eq!(
                (row.cells[5].as_str(), row.cells[6].as_str()),
                (address, peer_port)
            );
        };
        check("tcp/", listener.local_addr().unwrap().port(), "—", "—");
        if let Some(listener6) = listener6 {
            check("tcp6/", listener6.local_addr().unwrap().port(), "—", "—");
        }
        let port = receiver.local_addr().unwrap().port();
        check("udp/", port, "—", "—");
        check(
            "udp/",
            sender.local_addr().unwrap().port(),
            "127.0.0.1",
            &port.to_string(),
        );
    }

    #[test]
    fn linux_sources_on_host() {
        use argus_view_logic::page::Page;
        if std::env::var_os("ARGUS_TEST_HOST").is_none() {
            return;
        }
        for page in [Page::Services, Page::Startup, Page::Network] {
            let rows = super::collect(page).unwrap();
            println!("{page}: {}", rows.len());
            assert!(!rows.is_empty());
        }
    }
}

fn endpoint(raw: &str) -> Option<(String, String)> {
    let (addr, port) = raw.split_once(':')?;
    let bytes = |s: &str| u32::from_str_radix(s, 16).ok().map(u32::to_ne_bytes);
    let ip = match addr.len() {
        8 => Ipv4Addr::from(bytes(addr)?).to_string(),
        32 => {
            let mut b = [0; 16];
            for (i, chunk) in b.chunks_exact_mut(4).enumerate() {
                chunk.copy_from_slice(&bytes(addr.get(i * 8..i * 8 + 8)?)?);
            }
            Ipv6Addr::from(b).to_string()
        }
        _ => return None,
    };
    Some((ip, u16::from_str_radix(port, 16).ok()?.to_string()))
}

fn sockets() -> io::Result<Vec<Entry>> {
    let mut rows = Vec::new();
    let mut inodes = HashSet::new();
    let mut available = false;
    for proto in ["tcp", "tcp6", "udp", "udp6"] {
        let Ok(contents) = fs::read_to_string(format!("/proc/net/{proto}")) else {
            continue;
        };
        available = true;
        for line in contents.lines().skip(1) {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() < 10 {
                continue;
            }
            let (Some((local, lp)), Some((remote, rp))) =
                (endpoint(fields[1]), endpoint(fields[2]))
            else {
                continue;
            };
            let state = match fields[3] {
                "01" => "established",
                "02" => "synSent",
                "03" | "0C" => "synReceived",
                "04" => "finWait1",
                "05" => "finWait2",
                "06" => "timeWait",
                "07" if proto.starts_with("udp") => "",
                "07" => "closed",
                "08" => "closeWait",
                "09" => "lastAck",
                "0A" => "listen",
                "0B" => "closing",
                _ => "",
            };
            // The kernel uses an unspecified address and port zero for a socket without a peer.
            let (remote, rp) = if rp == "0" && matches!(remote.as_str(), "0.0.0.0" | "::") {
                ("—".into(), "—".into())
            } else {
                (remote, rp)
            };
            inodes.insert(fields[9].to_string());
            rows.push((
                fields[9].to_string(),
                Entry {
                    id: format!("{proto}/{}/{}/{}", fields[1], fields[2], fields[9]),
                    group: state.into(),
                    cells: vec![
                        "—".into(),
                        String::new(),
                        text(&format!("connections.protocolFilter.{proto}")),
                        local,
                        lp,
                        remote,
                        rp,
                        if state.is_empty() {
                            "—".into()
                        } else {
                            text(&format!("connections.state.{state}"))
                        },
                    ],
                    target: Target::Socket,
                },
            ));
        }
    }
    if !available {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut owners = BTreeMap::new();
    for proc in fs::read_dir("/proc")?.flatten() {
        let Ok(pid) = proc.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(fds) = fs::read_dir(proc.path().join("fd")) else {
            continue;
        };
        let mut name = None;
        for fd in fds.flatten() {
            let Ok(link) = fs::read_link(fd.path()) else {
                continue;
            };
            let Some(inode) = link
                .to_str()
                .and_then(|s| s.strip_prefix("socket:["))
                .and_then(|s| s.strip_suffix(']'))
            else {
                continue;
            };
            if inodes.contains(inode) {
                let name = name.get_or_insert_with(|| {
                    fs::read_to_string(proc.path().join("comm"))
                        .unwrap_or_default()
                        .trim_end()
                        .to_string()
                });
                let entry = owners
                    .entry(inode.to_owned())
                    .or_insert_with(|| (pid, name.clone()));
                if pid < entry.0 {
                    *entry = (pid, name.clone());
                }
            }
        }
    }
    Ok(rows
        .into_iter()
        .map(|(inode, mut row)| {
            if let Some((pid, name)) = owners.get(&inode) {
                row.cells[0] = name.clone();
                row.cells[1] = pid.to_string();
            }
            row
        })
        .collect())
}
