use std::{
    collections::BTreeSet,
    env,
    error::Error,
    fmt::Write as _,
    process::{self, Command},
    thread,
    time::{Duration, Instant},
};

const NAME: &str = "Port Desk";
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    if let Err(err) = run() {
        eprintln!("{NAME}: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse(env::args().skip(1))?;

    if cli.help {
        print_help();
        return Ok(());
    }
    if cli.version {
        println!("{NAME} {VERSION}");
        return Ok(());
    }

    match cli.command {
        CommandKind::List => print_entries(None, cli.json),
        CommandKind::Who { port } => print_entries(Some(port), cli.json),
        CommandKind::Kill { port, force } => kill_port(port, force),
        CommandKind::Open {
            port,
            host,
            path,
            https,
        } => open_port(port, &host, &path, https),
        CommandKind::Wait {
            port,
            wait_for,
            timeout,
        } => wait_port(port, wait_for, timeout, cli.json),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cli {
    command: CommandKind,
    json: bool,
    help: bool,
    version: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandKind {
    List,
    Who {
        port: u16,
    },
    Kill {
        port: u16,
        force: bool,
    },
    Open {
        port: u16,
        host: String,
        path: String,
        https: bool,
    },
    Wait {
        port: u16,
        wait_for: WaitFor,
        timeout: Duration,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitFor {
    Busy,
    Free,
}

impl Cli {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, Box<dyn Error>> {
        let mut args = args.into_iter().collect::<Vec<_>>();
        if args.is_empty() {
            return Ok(Self::base(CommandKind::List));
        }

        let mut json = false;
        let mut help = false;
        let mut version = false;
        let mut index = 0;
        while index < args.len() {
            match args[index].as_str() {
                "--json" => {
                    json = true;
                    args.remove(index);
                }
                "-h" | "--help" => {
                    help = true;
                    args.remove(index);
                }
                "-V" | "--version" => {
                    version = true;
                    args.remove(index);
                }
                _ => index += 1,
            }
        }

        if help || version {
            return Ok(Self {
                command: CommandKind::List,
                json,
                help,
                version,
            });
        }

        if args.len() == 1 && is_port(&args[0]) {
            return Ok(Self {
                command: CommandKind::Who {
                    port: parse_port(&args[0])?,
                },
                json,
                help,
                version,
            });
        }

        let Some(command) = args.first().map(String::as_str) else {
            return Ok(Self {
                command: CommandKind::List,
                json,
                help,
                version,
            });
        };

        let command = match command {
            "list" | "ls" => CommandKind::List,
            "who" | "show" => {
                let port = required_port(args.get(1), "who")?;
                CommandKind::Who { port }
            }
            "kill" | "free" => {
                let port = required_port(args.get(1), "kill")?;
                let force = args
                    .iter()
                    .any(|arg| matches!(arg.as_str(), "-9" | "--force"));
                CommandKind::Kill { port, force }
            }
            "open" => {
                let port = required_port(args.get(1), "open")?;
                let mut host = "127.0.0.1".to_string();
                let mut path = "/".to_string();
                let mut https = false;
                let mut index = 2;
                while index < args.len() {
                    match args[index].as_str() {
                        "--host" => {
                            index += 1;
                            host = args.get(index).ok_or("--host needs a value")?.clone();
                        }
                        "--path" => {
                            index += 1;
                            path = args.get(index).ok_or("--path needs a value")?.clone();
                        }
                        "--https" => https = true,
                        other => return Err(format!("unknown option: {other}").into()),
                    }
                    index += 1;
                }
                CommandKind::Open {
                    port,
                    host,
                    path,
                    https,
                }
            }
            "wait" => {
                let port = required_port(args.get(1), "wait")?;
                let mut wait_for = WaitFor::Busy;
                let mut timeout = Duration::from_secs(30);
                let mut index = 2;
                while index < args.len() {
                    match args[index].as_str() {
                        "--busy" => wait_for = WaitFor::Busy,
                        "--free" => wait_for = WaitFor::Free,
                        "--timeout" => {
                            index += 1;
                            timeout =
                                parse_duration(args.get(index).ok_or("--timeout needs a value")?)?;
                        }
                        other => return Err(format!("unknown option: {other}").into()),
                    }
                    index += 1;
                }
                CommandKind::Wait {
                    port,
                    wait_for,
                    timeout,
                }
            }
            other => return Err(format!("unknown command: {other}").into()),
        };

        Ok(Self {
            command,
            json,
            help,
            version,
        })
    }

    fn base(command: CommandKind) -> Self {
        Self {
            command,
            json: false,
            help: false,
            version: false,
        }
    }
}

fn required_port(port: Option<&String>, command: &str) -> Result<u16, Box<dyn Error>> {
    let port = port.ok_or_else(|| format!("{command} needs a port"))?;
    parse_port(port)
}

fn parse_port(port: &str) -> Result<u16, Box<dyn Error>> {
    let port = port.parse::<u16>()?;
    if port == 0 {
        return Err("port must be 1..65535".into());
    }
    Ok(port)
}

fn is_port(value: &str) -> bool {
    value.chars().all(|ch| ch.is_ascii_digit()) && parse_port(value).is_ok()
}

fn parse_duration(value: &str) -> Result<Duration, Box<dyn Error>> {
    let (number, unit) = value
        .trim()
        .split_at(value.chars().take_while(|ch| ch.is_ascii_digit()).count());
    if number.is_empty() {
        return Err("duration needs a number".into());
    }
    let number = number.parse::<u64>()?;
    match unit {
        "" | "s" => Ok(Duration::from_secs(number)),
        "ms" => Ok(Duration::from_millis(number)),
        "m" => Ok(Duration::from_secs(number * 60)),
        _ => Err("duration unit must be ms, s, or m".into()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PortEntry {
    command: String,
    pid: u32,
    user: String,
    protocol: String,
    address: String,
    port: u16,
}

fn print_entries(port: Option<u16>, json: bool) -> Result<(), Box<dyn Error>> {
    let entries = list_ports(port)?;
    if json {
        println!("{}", entries_json(&entries));
    } else if entries.is_empty() {
        println!("No ports");
    } else {
        println!("{}", entries_table(&entries));
    }
    Ok(())
}

fn list_ports(port: Option<u16>) -> Result<Vec<PortEntry>, Box<dyn Error>> {
    #[cfg(windows)]
    {
        list_ports_windows(port)
    }
    #[cfg(not(windows))]
    {
        list_ports_unix(port)
    }
}

#[cfg(not(windows))]
fn list_ports_unix(port: Option<u16>) -> Result<Vec<PortEntry>, Box<dyn Error>> {
    let mut command = Command::new("lsof");
    command.args(["-nP", "-iTCP", "-sTCP:LISTEN"]);
    if let Some(port) = port {
        command.arg(format!("-iTCP:{port}"));
    }

    let output = command.output();
    let Ok(output) = output else {
        return Err("lsof not found".into());
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut entries = stdout
        .lines()
        .skip(1)
        .filter_map(parse_lsof_line)
        .collect::<Vec<_>>();

    if let Some(port) = port {
        entries.retain(|entry| entry.port == port);
    }
    sort_entries(&mut entries);
    Ok(entries)
}

#[cfg(windows)]
fn list_ports_windows(port: Option<u16>) -> Result<Vec<PortEntry>, Box<dyn Error>> {
    let output = Command::new("netstat")
        .args(["-ano", "-p", "TCP"])
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut entries = stdout
        .lines()
        .filter_map(parse_netstat_line)
        .collect::<Vec<_>>();

    if let Some(port) = port {
        entries.retain(|entry| entry.port == port);
    }
    sort_entries(&mut entries);
    Ok(entries)
}

fn sort_entries(entries: &mut Vec<PortEntry>) {
    entries.sort_by_key(|entry| {
        (
            entry.port,
            entry.pid,
            entry.command.clone(),
            entry.user.clone(),
            entry.address.clone(),
        )
    });
    entries.dedup_by(|a, b| {
        a.port == b.port
            && a.pid == b.pid
            && a.command == b.command
            && a.user == b.user
            && a.address == b.address
    });
}

#[cfg(not(windows))]
fn parse_lsof_line(line: &str) -> Option<PortEntry> {
    let columns = line.split_whitespace().collect::<Vec<_>>();
    if columns.len() < 9 {
        return None;
    }

    let command = columns[0].to_string();
    let pid = columns[1].parse().ok()?;
    let user = columns[2].to_string();
    let protocol = columns[7].to_string();
    let name = columns[8..].join(" ");
    let (address, port) = parse_name_port(&name)?;

    Some(PortEntry {
        command,
        pid,
        user,
        protocol,
        address,
        port,
    })
}

#[cfg(windows)]
fn parse_netstat_line(line: &str) -> Option<PortEntry> {
    let columns = line.split_whitespace().collect::<Vec<_>>();
    if columns.len() < 5 || !columns[0].eq_ignore_ascii_case("TCP") || columns[3] != "LISTENING" {
        return None;
    }

    let (address, port) = parse_address_port(columns[1])?;
    let pid = columns[4].parse().ok()?;
    let command = windows_process_name(pid).unwrap_or_else(|| "unknown".to_string());

    Some(PortEntry {
        command,
        pid,
        user: "-".to_string(),
        protocol: "TCP".to_string(),
        address,
        port,
    })
}

#[cfg(windows)]
fn windows_process_name(pid: u32) -> Option<String> {
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .next()
        .and_then(|line| line.split(',').next())
        .map(|name| name.trim_matches('"').to_string())
}

fn parse_name_port(name: &str) -> Option<(String, u16)> {
    let name = name.trim_end_matches(" (LISTEN)");
    parse_address_port(name)
}

fn parse_address_port(value: &str) -> Option<(String, u16)> {
    let value = value.trim();
    if let Some(end) = value.rfind("]:") {
        let address = value[..=end - 1].trim_start_matches('[').to_string();
        let port = value[end + 2..].parse().ok()?;
        return Some((address, port));
    }

    let (address, port) = value.rsplit_once(':')?;
    Some((address.to_string(), port.parse().ok()?))
}

fn entries_table(entries: &[PortEntry]) -> String {
    let mut out = String::from("PORT   PID     COMMAND              USER        ADDRESS\n");
    for entry in entries {
        let _ = writeln!(
            out,
            "{:<6} {:<7} {:<20} {:<11} {}",
            entry.port,
            entry.pid,
            truncate(&entry.command, 20),
            truncate(&entry.user, 11),
            entry.address
        );
    }
    out.trim_end().to_string()
}

fn entries_json(entries: &[PortEntry]) -> String {
    let mut out = String::from("[");
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"port\":{},\"pid\":{},\"command\":\"{}\",\"user\":\"{}\",\"protocol\":\"{}\",\"address\":\"{}\"}}",
            entry.port,
            entry.pid,
            json_escape(&entry.command),
            json_escape(&entry.user),
            json_escape(&entry.protocol),
            json_escape(&entry.address)
        );
    }
    out.push(']');
    out
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => {
                let _ = write!(out, "\\u{:04X}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out
}

fn truncate(value: &str, width: usize) -> String {
    if value.chars().count() <= width {
        return value.to_string();
    }
    value
        .chars()
        .take(width.saturating_sub(1))
        .collect::<String>()
        + "~"
}

fn kill_port(port: u16, force: bool) -> Result<(), Box<dyn Error>> {
    let entries = list_ports(Some(port))?;
    if entries.is_empty() {
        println!("Free {port}");
        return Ok(());
    }

    let mut pids = BTreeSet::new();
    for entry in entries {
        pids.insert(entry.pid);
    }

    for pid in pids {
        kill_pid(pid, force)?;
        println!("Killed {pid}");
    }
    Ok(())
}

fn kill_pid(pid: u32, force: bool) -> Result<(), Box<dyn Error>> {
    #[cfg(windows)]
    {
        let mut command = Command::new("taskkill");
        command.args(["/PID", &pid.to_string()]);
        if force {
            command.arg("/F");
        }
        let status = command.status()?;
        if !status.success() {
            return Err(format!("failed to kill {pid}").into());
        }
    }

    #[cfg(not(windows))]
    {
        let signal = if force { "-9" } else { "-TERM" };
        let status = Command::new("kill")
            .args([signal, &pid.to_string()])
            .status()?;
        if !status.success() {
            return Err(format!("failed to kill {pid}").into());
        }
    }

    Ok(())
}

fn open_port(port: u16, host: &str, path: &str, https: bool) -> Result<(), Box<dyn Error>> {
    let scheme = if https { "https" } else { "http" };
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let url = format!("{scheme}://{host}:{port}{path}");
    open_url(&url)?;
    println!("{url}");
    Ok(())
}

fn open_url(url: &str) -> Result<(), Box<dyn Error>> {
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(url).status()?;

    #[cfg(target_os = "linux")]
    let status = Command::new("xdg-open").arg(url).status()?;

    #[cfg(windows)]
    let status = Command::new("cmd")
        .args(["/C", "start", "", url])
        .status()?;

    if !status.success() {
        return Err(format!("failed to open {url}").into());
    }
    Ok(())
}

fn wait_port(
    port: u16,
    wait_for: WaitFor,
    timeout: Duration,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let start = Instant::now();
    loop {
        let busy = !list_ports(Some(port))?.is_empty();
        let done = match wait_for {
            WaitFor::Busy => busy,
            WaitFor::Free => !busy,
        };

        if done {
            if json {
                println!(
                    "{{\"port\":{},\"state\":\"{}\",\"elapsedMs\":{}}}",
                    port,
                    if busy { "busy" } else { "free" },
                    start.elapsed().as_millis()
                );
            } else {
                println!("{} {port}", if busy { "Busy" } else { "Free" });
            }
            return Ok(());
        }

        if start.elapsed() >= timeout {
            return Err(format!("timeout waiting for {port}").into());
        }

        thread::sleep(Duration::from_millis(250));
    }
}

fn print_help() {
    println!(
        r#"{NAME}

Usage:
  port-desk
  port-desk <port>
  port-desk list [--json]
  port-desk who <port> [--json]
  port-desk kill <port> [--force]
  port-desk open <port> [--host 127.0.0.1] [--path /] [--https]
  port-desk wait <port> [--busy|--free] [--timeout 30s] [--json]

Short:
  pd 3000
  pd kill 3000
  pd open 5173
  pd wait 5432 --busy
"#
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numeric_shortcut() {
        let cli = Cli::parse(["3000".to_string()]).unwrap();
        assert_eq!(cli.command, CommandKind::Who { port: 3000 });
    }

    #[test]
    fn parses_wait() {
        let cli = Cli::parse([
            "wait".to_string(),
            "5432".to_string(),
            "--free".to_string(),
            "--timeout".to_string(),
            "1500ms".to_string(),
            "--json".to_string(),
        ])
        .unwrap();
        assert_eq!(
            cli,
            Cli {
                command: CommandKind::Wait {
                    port: 5432,
                    wait_for: WaitFor::Free,
                    timeout: Duration::from_millis(1500),
                },
                json: true,
                help: false,
                version: false,
            }
        );
    }

    #[test]
    fn parses_duration_units() {
        assert_eq!(parse_duration("42").unwrap(), Duration::from_secs(42));
        assert_eq!(parse_duration("2s").unwrap(), Duration::from_secs(2));
        assert_eq!(parse_duration("3m").unwrap(), Duration::from_secs(180));
        assert_eq!(parse_duration("10ms").unwrap(), Duration::from_millis(10));
    }

    #[test]
    fn parses_lsof_names() {
        assert_eq!(
            parse_name_port("*:3000 (LISTEN)").unwrap(),
            ("*".to_string(), 3000)
        );
        assert_eq!(
            parse_name_port("[::1]:5173 (LISTEN)").unwrap(),
            ("::1".to_string(), 5173)
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn parses_lsof_line() {
        let line = "node 1234 yun 22u IPv6 0x0 0t0 TCP *:5173 (LISTEN)";
        let entry = parse_lsof_line(line).unwrap();
        assert_eq!(entry.command, "node");
        assert_eq!(entry.pid, 1234);
        assert_eq!(entry.user, "yun");
        assert_eq!(entry.protocol, "TCP");
        assert_eq!(entry.port, 5173);
    }

    #[test]
    fn writes_json() {
        let json = entries_json(&[PortEntry {
            command: "dev\"server".to_string(),
            pid: 7,
            user: "w".to_string(),
            protocol: "TCP".to_string(),
            address: "127.0.0.1".to_string(),
            port: 3000,
        }]);
        assert!(json.contains("\"command\":\"dev\\\"server\""));
        assert!(json.contains("\"port\":3000"));
    }

    #[test]
    fn dedupes_same_listener() {
        let mut entries = vec![
            PortEntry {
                command: "node".to_string(),
                pid: 1,
                user: "w".to_string(),
                protocol: "TCP".to_string(),
                address: "*".to_string(),
                port: 3000,
            },
            PortEntry {
                command: "node".to_string(),
                pid: 1,
                user: "w".to_string(),
                protocol: "TCP".to_string(),
                address: "*".to_string(),
                port: 3000,
            },
        ];
        sort_entries(&mut entries);
        assert_eq!(entries.len(), 1);
    }
}
