//! Slow operations run outside Wayland dispatch. Only configured modules wake up.
use super::preview::{History, Meter, Preview};
use super::{Action, Item, Settings, Tone, Update, workspace};
use serde_json::json;
use smithay_client_toolkit::reexports::calloop::channel::SyncSender;
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn first_device(root: &str, test: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|d| d.path())
        .find(|p| test(p))
}

fn read(path: &Path, file: &str) -> Option<String> {
    fs::read_to_string(path.join(file))
        .ok()
        .map(|s| s.trim().into())
}

fn remaining(path: &Path) -> Option<String> {
    let get = |key| read(path, key)?.parse::<u64>().ok();
    let seconds = get("time_to_empty_now").filter(|&s| s > 0).or_else(|| {
        [("energy_now", "power_now"), ("charge_now", "current_now")]
            .into_iter()
            .find_map(|(amount, rate)| get(amount)?.checked_mul(3600)?.checked_div(get(rate)?))
    })?;
    let minutes = seconds / 60;
    (1..=5999)
        .contains(&minutes)
        .then(|| format!("{}h{:02}", minutes / 60, minutes % 60))
}

fn battery_tone(cfg: &Settings, percent: u8, charging: bool) -> Tone {
    if charging {
        Tone::Success
    } else if cfg.battery.warning > 0 && percent <= cfg.battery.warning {
        Tone::warning(cfg.battery.warning_color.as_deref())
    } else {
        Tone::Normal
    }
}

fn battery(cfg: &Settings) -> Option<Item> {
    let path = first_device("/sys/class/power_supply", |p| {
        read(p, "type").as_deref() == Some("Battery")
            && read(p, "scope").as_deref() != Some("Device")
            && p.join("capacity").exists()
    })?;
    let percent = read(&path, "capacity")?.parse::<u8>().ok()?;
    let status = read(&path, "status");
    let charging = status.as_deref() == Some("Charging");

    let time = if status.as_deref() == Some("Discharging") {
        remaining(&path)
    } else {
        None
    };
    let text = cfg
        .battery
        .format
        .replace("{percent}", &percent.to_string())
        .replace("{remaining}", time.as_deref().unwrap_or(""));
    let mut item = Item::new(text.trim(), battery_tone(cfg, percent, charging));
    if let Some((before, _)) = item.text.split_once("{icon}") {
        item.battery = Some(super::BatteryMeter {
            column: unicode_width::UnicodeWidthStr::width(before) as u16,
            percent: percent.min(100),
        });
        // Reserve two cells so the gauge is independent of the installed font.
        item.text = item.text.replace("{icon}", "  ");
    }
    let state = status.unwrap_or_else(|| "Battery".to_owned());
    item.value = serde_json::json!({"percent":percent,"status":state});
    let caption = time.map_or_else(|| state.clone(), |t| format!("{state} · {t} left"));
    let tone = item.tone.highlight();
    Some(item.preview(Preview::Meters(vec![Meter {
        name: "Battery".into(),
        percent: percent.into(),
        caption,
        tone,
    }])))
}

fn capacity(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64)
    }
}

fn disk_warning(cfg: &Settings, available: u64, total: u64) -> bool {
    cfg.disk.warning > 0
        && u128::from(available) * 100 <= u128::from(total) * u128::from(cfg.disk.warning)
}

fn disk(cfg: &Settings) -> Option<Item> {
    let mut tone = Tone::Normal;
    let mut labels = Vec::new();
    let mut meters = Vec::new();
    for path in &cfg.disk.paths {
        let Ok(stats) = rustix::fs::statvfs(path.as_str()) else {
            continue;
        };
        if stats.f_blocks == 0 {
            continue;
        }
        let bytes = stats.f_bavail.saturating_mul(stats.f_frsize);
        let available = if bytes >= 1 << 30 {
            format!("{:.0}G", bytes as f64 / (1u64 << 30) as f64)
        } else {
            format!("{}M", bytes >> 20)
        };
        let used = 100 * stats.f_blocks.saturating_sub(stats.f_bfree) / stats.f_blocks;
        let warning = disk_warning(cfg, stats.f_bavail, stats.f_blocks);
        if warning {
            tone = Tone::warning(cfg.disk.warning_color.as_deref());
        }
        if meters.len() < 3 {
            meters.push(Meter {
                name: format!("Disk · {path}"),
                percent: used.min(100) as u16,
                caption: format!(
                    "{} free of {}",
                    capacity(bytes),
                    capacity(stats.f_blocks.saturating_mul(stats.f_frsize))
                ),
                tone: if warning { tone } else { Tone::Accent },
            });
        }
        labels.push(
            cfg.disk
                .format
                .replace("{available}", &available)
                .replace("{percent}", &used.to_string())
                .replace("{path}", path),
        );
    }
    (!labels.is_empty())
        .then(|| Item::new(labels.join("  "), tone).preview(Preview::Meters(meters)))
}

#[derive(Default)]
struct Samples {
    cpu_ticks: Option<(u64, u64)>,
    cpu: History,
    memory: History,
    temperature: History,
}

fn cpu_ticks(line: &str) -> Option<(u64, u64)> {
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    // Guest time is already counted in user and nice.
    let mut ticks = [0u64; 8];
    for (i, tick) in ticks.iter_mut().enumerate() {
        match fields.next() {
            Some(value) => *tick = value.parse().ok()?,
            None if i < 4 => return None,
            None => break,
        }
    }
    Some((ticks.iter().sum(), ticks[3] + ticks[4]))
}

fn cpu(cfg: &Settings, samples: &mut Samples) -> Option<Item> {
    // Only the aggregate line is needed, regardless of CPU and IRQ count.
    let mut reader = BufReader::with_capacity(512, fs::File::open("/proc/stat").ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let (total, idle) = cpu_ticks(&line)?;
    let (a, b) = samples.cpu_ticks.replace((total, idle))?;
    let delta = total.saturating_sub(a).max(1);
    let usage = 100. * delta.saturating_sub(idle.saturating_sub(b)) as f64 / delta as f64;
    let value = format!("{usage:.0}%");
    let tone = cfg.cpu.tone(usage.round_ties_even());
    Some(
        Item::new(format!("CPU {value}"), tone)
            .value(serde_json::json!({"percent":usage.round_ties_even() as u32}))
            .preview(samples.cpu.record("CPU", value, usage, tone)),
    )
}

fn memory(cfg: &Settings, history: &mut History) -> Option<Item> {
    let data = fs::read_to_string("/proc/meminfo").ok()?;
    let number = |key: &str| {
        data.lines()
            .find(|line| line.starts_with(key))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
    };
    let total = number("MemTotal:")?;
    let used = total.saturating_sub(number("MemAvailable:")?) as f64;
    let tone = cfg.memory.tone(100. * used / total.max(1) as f64);
    let used = used / 1048576.;
    let value = format!("{used:.1} / {:.1} GiB", total as f64 / 1048576.);
    Some(
        Item::new(format!("▥ {used:.1}G"), tone)
            .value(serde_json::json!({"used_gib":(used*10.).round()/10.}))
            .preview(history.record("Memory", value, used, tone)),
    )
}

// The standalone bar has no agent log reader. Reported costs and
// notification counts are also available through the workspace socket.
fn reported(name: &str, socket: &Path) -> Option<String> {
    match name {
        "costs" => {
            let total =
                workspace::call(socket, "cost.list", json!({})).ok()?["usd_micros"].as_u64()?;
            Some(format!("${:.2}", total as f64 / 1e6))
        }
        "notifications" => {
            let count = workspace::call(socket, "notification.list", json!({}))
                .ok()?
                .as_array()?
                .len();
            Some(format!("◉ {count}"))
        }
        _ => None,
    }
}

// Prefer the interface with the cheapest active default route over VPNs
// and bridges. Reading the local interface list sends no network traffic.
fn default_interface(routes: &str) -> Option<&str> {
    routes
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let interface = fields.next()?;
            let destination = fields.next()?;
            let flags = u32::from_str_radix(fields.nth(1)?, 16).ok()?;
            let metric = fields.nth(2)?.parse::<u32>().ok()?;
            (destination == "00000000" && flags & 1 != 0 && fields.next()? == "00000000")
                .then_some((metric, interface))
        })
        .min()
        .map(|(_, interface)| interface)
}

fn local_ipv4() -> Option<(String, std::net::Ipv4Addr)> {
    use nix::net::if_::InterfaceFlags as Flags;
    let routes = fs::read_to_string("/proc/net/route").unwrap_or_default();
    let preferred = default_interface(&routes);
    nix::ifaddrs::getifaddrs()
        .ok()?
        .filter_map(|entry| {
            if !entry.flags.contains(Flags::IFF_UP) || entry.flags.contains(Flags::IFF_LOOPBACK) {
                return None;
            }
            let ip = entry.address?.as_sockaddr_in()?.ip();
            Some((entry.interface_name, ip))
        })
        .min_by_key(|(name, ip)| (Some(name.as_str()) != preferred, ip.is_link_local()))
}

#[test]
fn selects_lowest_metric_active_default_route() {
    let routes = "lo 00000000 0 0000 0 0 0 00000000
        eth0 00000000 0 0001 0 0 1 00FFFFFF
        wlan0 00000000 0 0003 0 0 600 00000000
        eth1 00000000 0 0003 0 0 100 00000000";
    assert_eq!(default_interface(routes), Some("eth1"));
    assert_eq!(default_interface("no routes"), None);
}

fn network() -> Option<Item> {
    let root = Path::new("/sys/class/net");
    let (path, address) = if let Some((interface, ip)) = local_ipv4() {
        (root.join(interface), Some(ip.to_string()))
    } else {
        // Leave Wi-Fi clickable when there's no route or address yet.
        let path = first_device("/sys/class/net", |p| {
            p.file_name().is_some_and(|s| s != "lo")
                && read(p, "operstate").as_deref() == Some("up")
        })
        .or_else(|| {
            first_device("/sys/class/net", |p| {
                p.join("wireless").exists() || p.join("phy80211").exists()
            })
        })?;
        (path, None)
    };
    let interface = path.file_name()?.to_str()?;
    let offline = address.is_none() && read(&path, "operstate").as_deref() != Some("up");
    let label = address.as_deref().unwrap_or(interface);
    let item = if offline {
        Item::new("Wi-Fi offline", Tone::Muted)
    } else {
        Item::new(format!("↗ {label}"), Tone::Normal)
    }
    .value(json!({"interface":interface,"address":address}));
    let mut rows = vec![];
    if let Some(ip) = address {
        rows.push(format!("IPv4       {ip}"));
    }
    for (file, label) in [("rx_bytes", "Received"), ("tx_bytes", "Sent")] {
        if let Some(bytes) =
            read(&path.join("statistics"), file).and_then(|v| v.parse::<u64>().ok())
        {
            rows.push(format!("{label:<10} {}", capacity(bytes)));
        }
    }
    Some(item.preview(Preview::Network {
        interface: interface.to_owned(),
        traffic: rows,
        sessions: vec![],
    }))
}

fn bluetooth(root: &Path) -> Option<Item> {
    // rfkill reports whether the radio is blocked, not BlueZ pairing or power.
    let mut radios = fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if read(&path, "type")?.as_str() != "bluetooth" {
                return None;
            }
            let name = read(&path, "name")?;
            let blocked = read(&path, "state")? != "1";
            Some((blocked, name))
        })
        .collect::<Vec<_>>();
    radios.sort_unstable();
    let blocked = radios.first()?.0;
    let item = if blocked {
        Item::new("BT off", Tone::Muted)
    } else {
        Item::new("BT", Tone::Normal)
    };
    let rows = radios
        .into_iter()
        .map(|(blocked, name)| {
            let state = if blocked { "blocked" } else { "available" };
            format!("{name} · {state}")
        })
        .collect();
    Some(
        item.value(json!({"blocked":blocked}))
            .preview(Preview::List("Bluetooth".into(), rows)),
    )
}

fn sample(
    name: &str,
    cfg: &Settings,
    samples: &mut Samples,
    socket: Option<&Path>,
    provider: &mut Option<super::SummaryProvider>,
) -> Option<Item> {
    if let Some(label) = super::config::component_label(name) {
        let value = provider
            .as_mut()
            .and_then(|f| f(name))
            .or_else(|| reported(name, socket?));
        let item = match value {
            Some(text) => Item::new(text, Tone::Normal),
            None => Item::new(label, Tone::Muted),
        };
        return Some(item.click(Action::Api(
            "component.open",
            json!({
                "component":name, "popup":true, "scope":"workspace"
            }),
        )));
    }
    match name {
        "cpu" => cpu(cfg, samples),
        "memory" => memory(cfg, &mut samples.memory),
        "disk" => disk(cfg),
        "battery" => battery(cfg),
        "network" => network(),
        "bluetooth" => bluetooth(Path::new("/sys/class/rfkill")),
        "temperature" => {
            let path = first_device("/sys/class/thermal", |p| p.join("temp").exists())?;
            let degrees = read(&path, "temp")?.parse::<i32>().ok()? as f64 / 1000.;
            let value = format!("{degrees:.0}°C");
            let tone = cfg.temperature.tone(degrees.round_ties_even());
            Some(
                Item::new(&value, tone)
                    .value(serde_json::json!({"celsius":degrees.round_ties_even() as i32}))
                    .preview(
                        samples
                            .temperature
                            .record("Temperature", value, degrees, tone),
                    ),
            )
        }
        _ => None,
    }
}

fn custom(command: &str) -> Option<String> {
    let mut child = Command::new("sh")
        .args(["-c", command])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take(4096)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() == 4096 {
        let _ = child.kill();
    }
    child
        .wait()
        .ok()?
        .success()
        .then(|| String::from_utf8_lossy(&bytes).trim().to_owned())
}

pub fn start(
    cfg: &Settings,
    socket: Option<PathBuf>,
    tx: SyncSender<Update>,
    mut provider: Option<super::SummaryProvider>,
) -> std::io::Result<()> {
    let mut jobs = std::collections::BTreeMap::new();
    for name in cfg.modules() {
        let seconds = match name {
            "cpu" | "memory" => 2,
            "network" | "temperature" | "bluetooth" => 5,
            "battery" | "disk" => 30,
            "costs" | "notifications" | "ports" | "processes" if socket.is_some() => 5,
            _ => continue,
        };
        jobs.insert(
            name.to_string(),
            (Instant::now(), Duration::from_secs(seconds)),
        );
    }
    for (name, cmd) in &cfg.custom {
        let key = format!("custom.{name}");
        if !cfg.has(&key) {
            continue;
        }
        let tx = tx.clone();
        let cmd = cmd.clone();
        thread::Builder::new()
            .name("spacebar-custom".into())
            .spawn(move || {
                loop {
                    let item = custom(&cmd.command).map(|s| {
                        Item::new(s, Tone::Normal)
                            .click(cmd.on_click.clone().map_or(Action::None, Action::Command))
                    });
                    if tx.send(Update::Module(key.clone(), item)).is_err() {
                        break;
                    }
                    thread::sleep(Duration::from_secs(cmd.interval));
                }
            })?;
    }
    if cfg.has("volume") {
        super::volume::start(tx.clone(), cfg.volume.clone())?;
    }
    if jobs.is_empty() {
        return Ok(());
    }
    let cfg = cfg.clone();
    thread::Builder::new()
        .name("spacebar-system".into())
        .spawn(move || {
            let mut samples = Samples::default();
            loop {
                let now = Instant::now();
                let mut next = now + Duration::from_secs(60);
                for (name, (at, period)) in &mut jobs {
                    if *at <= now {
                        let item =
                            sample(name, &cfg, &mut samples, socket.as_deref(), &mut provider);
                        if tx.send(Update::Module(name.clone(), item)).is_err() {
                            return;
                        }
                        *at = now + *period;
                    }
                    next = next.min(*at);
                }
                thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_cpu_excludes_guests_and_accepts_optional_fields() {
        assert_eq!(cpu_ticks("cpu  1 2 3 4 5 6 7 8 9 10\n"), Some((36, 9)));
        assert_eq!(cpu_ticks("cpu 1 2 3 4"), Some((10, 4)));
        assert_eq!(cpu_ticks("cpu 1 2"), None);
        assert_eq!(cpu_ticks("cpu0 1 2 3 4"), None);
    }

    #[test]
    fn warnings_follow_thresholds_and_widget_colors() {
        let cfg = Settings::from_path(
            None,
            toml::from_str(
                r##"
            cpu.warning_color = "#12ab34"
            memory.warning = 75
            temperature.warning = 0
            battery.warning = 10
            disk.warning = 15
        "##,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(cfg.cpu.tone(89.), Tone::Normal);
        assert_eq!(cfg.cpu.tone(90.), Tone::Color([0x12, 0xab, 0x34]));
        assert_eq!(cfg.memory.tone(74.9), Tone::Normal);
        assert_eq!(cfg.memory.tone(75.), Tone::Warning);
        assert_eq!(cfg.temperature.tone(100.), Tone::Normal);
        assert_eq!(battery_tone(&cfg, 11, false), Tone::Normal);
        assert_eq!(battery_tone(&cfg, 10, false), Tone::Warning);
        assert_eq!(battery_tone(&cfg, 10, true), Tone::Success);
        assert!(disk_warning(&cfg, 3, 20));
        assert!(!disk_warning(&cfg, 4, 20));
    }

    #[test]
    fn zero_disables_low_resource_warnings_even_when_empty() {
        let mut cfg = Settings::default();
        cfg.battery.warning = 0;
        cfg.disk.warning = 0;
        assert_eq!(battery_tone(&cfg, 0, false), Tone::Normal);
        assert!(!disk_warning(&cfg, 0, u64::MAX));
    }
}
