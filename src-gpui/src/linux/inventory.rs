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

pub(super) fn service_action(unit: &str, verb: &str) -> io::Result<()> {
    if !matches!(verb, "start" | "stop" | "restart") || !unit.ends_with(".service") {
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
                "--property=Id,Description,MainPID,ActiveState,SubState,UnitFileState",
                "*.service",
            ],
        ) else {
            continue;
        };
        found = true;
        let mut units = HashSet::new();
        let mut insert = |unit: &str, description: &str, pid: &str, state: &str, startup: &str| {
            if unit.is_empty() || !units.insert(unit.to_string()) {
                return;
            }
            let active = state == "active";
            let status = match state {
                "active" => text("services.state.running"),
                "inactive" => text("services.state.stopped"),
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
                group: state.into(),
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
                },
            });
        };
        for block in payload.split("\n\n") {
            let p: HashMap<_, _> = block
                .lines()
                .filter_map(|line| line.split_once('='))
                .collect();
            let get = |key| p.get(key).copied().unwrap_or("");
            insert(
                get("Id"),
                get("Description"),
                get("MainPID"),
                get("ActiveState"),
                get("UnitFileState"),
            );
        }
        if let Ok(files) = systemctl(user, &["list-unit-files", "--type=service", "--no-legend"]) {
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
        }
    }
    if found {
        Ok(rows)
    } else {
        Err(io::Error::other("systemd · D-Bus"))
    }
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

fn startup() -> io::Result<Vec<Entry>> {
    let local = config_home()?.join("autostart");
    let mut dirs = vec![local.clone()];
    let system = env::var_os("XDG_CONFIG_DIRS")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    dirs.extend(
        env::split_paths(&system)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("autostart")),
    );
    let locale = argus_core::i18n::locale().tag();
    let language = locale.split('-').next().unwrap_or(locale);
    let regional_name = format!("Name[{}]", locale.replace('-', "_"));
    let language_name = format!("Name[{language}]");
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let mut entries = BTreeMap::new();
    for dir in dirs {
        let files = match fs::read_dir(&dir) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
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
            let hidden = get("Hidden").eq_ignore_ascii_case("true");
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
            let eligible = (get("OnlyShowIn").is_empty() || matches(get("OnlyShowIn")))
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
    Ok(entries.into_values().collect())
}

pub(super) fn toggle_startup(source: &Path, previously_hidden: bool) -> io::Result<()> {
    let dest = config_home()?
        .join("autostart")
        .join(source.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    toggle_at(source, &dest, previously_hidden)
}
fn toggle_at(source: &Path, dest: &Path, previously_hidden: bool) -> io::Result<()> {
    if dest != source && dest.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let raw = fs::read_to_string(source)?;
    let fields = main_section(&raw);
    if fields.is_empty()
        || fields
            .get("Hidden")
            .is_some_and(|s| s.eq_ignore_ascii_case("true"))
            != previously_hidden
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut output = String::new();
    let mut main = false;
    for line in raw.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            main = l == "[Desktop Entry]";
            output.push_str(line);
            output.push('\n');
            if main {
                output.push_str(if previously_hidden {
                    "Hidden=false\n"
                } else {
                    "Hidden=true\n"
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
    atomic_write(dest, output.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{endpoint, main_section, toggle_at};
    use std::fs;
    #[test]
    fn startup_override_roundtrip_keeps_actions_and_system_entry() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.desktop");
        let local = dir.path().join("user/example.desktop");
        let text = "[Desktop Entry]\nName=Argus Test\nExec=/bin/true\n[Desktop Action Extra]\nHidden=true\n";
        fs::write(&original, text).unwrap();
        toggle_at(&original, &local, false).unwrap();
        assert_eq!(
            main_section(&fs::read_to_string(&local).unwrap())["Hidden"],
            "true"
        );
        assert!(toggle_at(&original, &local, false).is_err());
        toggle_at(&local, &local, true).unwrap();
        let raw = fs::read_to_string(local).unwrap();
        assert_eq!(main_section(&raw)["Hidden"], "false");
        assert!(raw.ends_with("[Desktop Action Extra]\nHidden=true\n"));
        assert_eq!(fs::read_to_string(original).unwrap(), text);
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
