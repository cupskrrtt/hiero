use crate::{config, keys};
use anyhow::Result;
use clap::Subcommand;
use hc_client::{AgentState, Client, Filter, TerminalSet, WatchMsg, Watcher, endpoint};

#[derive(Subcommand)]
pub enum Debug {
    /// Handshake and server status.
    Status,
    /// List terminals.
    Ls {
        /// Include finished terminals.
        #[arg(long)]
        all: bool,
    },
    /// Print the screen of a terminal.
    Read {
        terminal: String,
        #[arg(long, default_value_t = 0)]
        lines: usize,
    },
    /// Follow live events (reconnects if the core restarts).
    Events {
        /// Print raw event data too.
        #[arg(long)]
        raw: bool,
    },
    /// Compare Hiero's terminal emulator with herdr-core's own screen for a
    /// terminal, and list escape sequences Hiero's emulator doesn't handle.
    Vtcompare {
        terminal: String,
        /// How long to watch, in seconds.
        #[arg(long, default_value_t = 20)]
        secs: u64,
        /// Also write the raw bytes received to this file.
        #[arg(long)]
        dump: Option<std::path::PathBuf>,
    },
    /// Show the key events your terminal sends (to check a prefix key).
    Keys,
    /// Type raw bytes into a terminal over an attach stream.
    /// Escapes: \r \n \t \e \\ and \xNN.
    Type { terminal: String, text: String },
    /// Read or write a document in the core (the workspaces are `hiero-ws`).
    Doc {
        /// JSON to store; omit to read.
        value: Option<String>,
        /// Which document; no default, so a write never lands on the wrong one.
        #[arg(long)]
        name: String,
    },
}

pub async fn run(cmd: Debug) -> Result<()> {
    match cmd {
        Debug::Status => {
            let hc = Client::connect().await?;
            let hello = hc.hello().await?;
            let st = hc.status().await?;
            println!("socket     {}", endpoint::socket_path().display());
            println!("core       {} ({})", hello.core.name, hello.core.id);
            println!("version    {} (protocol gen {})", hello.version, hello.generation);
            println!("pid        {}  uptime {}s", st.pid, st.uptime_ms / 1000);
            println!("terminals  {} live, {} finished", st.live, st.finished);
            println!("features   {}", hello.features.join(", "));
        }
        Debug::Ls { all } => {
            let hc = Client::connect().await?;
            let list = hc.list(all, &Default::default()).await?;
            println!("{:<8} {:<16} {:<9} {:<8} CWD / CMD", "ADDR", "NAME", "STATE", "STATUS");
            for t in &list.terminals {
                println!(
                    "{:<8} {:<16} {:<9} {:<8} {}  {}",
                    t.address,
                    t.name.as_deref().unwrap_or("-"),
                    format!("{:?}", t.state).to_lowercase(),
                    status_word(t),
                    t.cwd,
                    t.argv.join(" ")
                );
            }
            if list.hidden_finished > 0 {
                println!("({} finished hidden; --all shows them)", list.hidden_finished);
            }
        }
        Debug::Read { terminal, lines } => {
            let hc = Client::connect().await?;
            print!("{}", hc.read(&terminal, lines).await?.text);
        }
        Debug::Events { raw } => {
            let mut rx = Watcher::spawn(endpoint::socket_path(), Filter::default());
            let mut set = TerminalSet::new();
            eprintln!("following events from {} (ctrl+c to stop)", endpoint::socket_path().display());
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => break,
                    msg = rx.recv() => {
                        let Some(msg) = msg else { break };
                        set.apply_watch(&msg);
                        match &msg {
                            WatchMsg::Snapshot { seq, terminals } => {
                                println!("[snapshot] seq={seq} terminals={}", terminals.len());
                            }
                            WatchMsg::Disconnected { error } => println!("[disconnected] {error}; retrying"),
                            WatchMsg::Event(e) => {
                                let who = e.terminal.as_deref().unwrap_or("-");
                                let name = e.terminal.as_deref()
                                    .and_then(|a| set.get(a))
                                    .map(|t| t.display_name().to_string())
                                    .unwrap_or_default();
                                if raw {
                                    println!("[{:>5}] {who:<6} {name:<14} {:?}", e.seq, e.data);
                                } else {
                                    println!("[{:>5}] {who:<6} {name:<14} {}", e.seq, summarize(&e.data));
                                }
                            }
                        }
                    }
                }
            }
        }
        Debug::Keys => debug_keys()?,
        Debug::Vtcompare { terminal, secs, dump } => vtcompare(&terminal, secs, dump).await?,
        Debug::Type { terminal, text } => {
            let hc = Client::connect().await?;
            let t = hc.get(&terminal).await?;
            let params = hc_client::AttachParams::new(&terminal, t.cols, t.rows);
            let mut stream = hc_client::AttachStream::open(&params).await?;
            // Drain the first paint so the core sees an active viewer.
            let _ = tokio::time::timeout(std::time::Duration::from_millis(200), stream.recv()).await;
            stream.input(&unescape(&text)).await?;
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            stream.close().await;
        }
        Debug::Doc { value, name } => {
            let hc = Client::connect().await?;
            let cur = hc.doc_get(&name).await?;
            match value {
                None => println!("v{} {}", cur.version, serde_json::to_string_pretty(&cur.value)?),
                Some(v) => {
                    let v: serde_json::Value = serde_json::from_str(&v)?;
                    let set = hc.doc_set(&name, &v, cur.version).await?;
                    println!("wrote v{}", set.version);
                }
            }
        }
    }
    Ok(())
}

/// Records what Hiero's emulator (vt100) could not interpret.
#[derive(Default)]
struct Unhandled(std::collections::BTreeMap<String, usize>);

impl vt100::Callbacks for Unhandled {
    fn unhandled_char(&mut self, _: &mut vt100::Screen, c: char) {
        *self.0.entry(format!("char {c:?}")).or_default() += 1;
    }
    fn unhandled_control(&mut self, _: &mut vt100::Screen, b: u8) {
        *self.0.entry(format!("control 0x{b:02x}")).or_default() += 1;
    }
    fn unhandled_escape(&mut self, _: &mut vt100::Screen, i1: Option<u8>, i2: Option<u8>, b: u8) {
        let i: String = [i1, i2].into_iter().flatten().map(char::from).collect();
        *self.0.entry(format!("ESC {i}{}", b as char)).or_default() += 1;
    }
    fn unhandled_csi(&mut self, _: &mut vt100::Screen, i1: Option<u8>, i2: Option<u8>, params: &[&[u16]], c: char) {
        let i: String = [i1, i2].into_iter().flatten().map(char::from).collect();
        let p: Vec<String> = params.iter().map(|g| g.iter().map(u16::to_string).collect::<Vec<_>>().join(":")).collect();
        *self.0.entry(format!("CSI {i}{}{c}", p.join(";"))).or_default() += 1;
    }
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        let head = params.first().map(|p| String::from_utf8_lossy(p).into_owned()).unwrap_or_default();
        *self.0.entry(format!("OSC {head}")).or_default() += 1;
    }
}

/// Watch a terminal as an observer, feed its output to vt100, and every
/// second compare the screen with herdr-core's (Ghostty's) rendering.
async fn vtcompare(terminal: &str, secs: u64, dump: Option<std::path::PathBuf>) -> Result<()> {
    let mut raw = Vec::new();
    use hc_client::{AttachParams, AttachStream, StreamMsg};
    let hc = Client::connect().await?;
    let t = hc.get(terminal).await?;
    let (cols, rows) = (t.cols.max(1), t.rows.max(1));
    let mut params = AttachParams::new(terminal, cols, rows);
    params.observe = true;
    let mut stream = AttachStream::open(&params).await?;
    let nz = |n: u16| std::num::NonZeroU16::new(n).unwrap();
    let mut parser = vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 0, Unhandled::default());
    println!("watching {terminal} ({cols}x{rows}) for {secs}s; use the program now");
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
    tick.tick().await; // the first tick is immediate, before the first paint lands
    let mut worst = 0usize;
    // Rows that differed at the last check: only a difference seen twice in
    // a row counts, so output caught mid-flight doesn't.
    let mut last: Vec<usize> = Vec::new();
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(end) => break,
            msg = stream.next() => match msg {
                StreamMsg::Data(bytes) => {
                    if dump.is_some() {
                        raw.extend_from_slice(&bytes);
                    }
                    parser.process(&bytes);
                    stream.credit(bytes.len()).await;
                }
                StreamMsg::Closed(_) => break,
                StreamMsg::Resize { .. } => {}
            },
            _ = tick.tick() => {
                let theirs = hc.read(terminal, 0).await?.text;
                let theirs: Vec<&str> = theirs.lines().collect();
                let ours: Vec<String> = parser.screen().rows(0, cols).collect();
                let differ: Vec<usize> = (0..rows as usize)
                    .filter(|&i| ours.get(i).map(|s| s.trim_end()).unwrap_or("") != theirs.get(i).map(|s| s.trim_end()).unwrap_or(""))
                    .collect();
                let stuck: Vec<usize> = differ.iter().copied().filter(|i| last.contains(i)).collect();
                last = differ;
                let differ = stuck;
                if differ.len() > worst {
                    worst = differ.len();
                    println!("\n{} differing row(s):", differ.len());
                    for &i in differ.iter().take(6) {
                        println!("  row {i:>3} hiero: {:?}", ours.get(i).map(|s| s.trim_end()).unwrap_or(""));
                        println!("          herdr: {:?}", theirs.get(i).map(|s| s.trim_end()).unwrap_or(""));
                    }
                }
            }
        }
    }
    stream.close().await;
    if let Some(path) = &dump {
        std::fs::write(path, &raw)?;
        println!("wrote {} bytes to {}", raw.len(), path.display());
    }
    println!("\nmost differing rows seen: {worst}");
    let unhandled = &parser.callbacks().0;
    if unhandled.is_empty() {
        println!("vt100 handled every sequence");
    } else {
        println!("sequences vt100 did not handle (count):");
        for (k, n) in unhandled {
            println!("  {n:>6}  {k}");
        }
    }
    Ok(())
}

/// Print each key event as crossterm sees it, and whether it is the prefix.
fn debug_keys() -> Result<()> {
    use crossterm::event::{Event, KeyCode, read};
    let prefix = config::get().prefix();
    println!("Press keys to see what Hiero receives (prefix is {}). Esc twice quits.\r", prefix.label());
    crossterm::terminal::enable_raw_mode()?;
    let result = (|| -> Result<()> {
        let mut last_esc = false;
        loop {
            if let Event::Key(k) = read()? {
                if !keys::is_input(k.kind) {
                    continue;
                }
                let tag = if prefix.matches(&k) { "  <- PREFIX" } else { "" };
                println!("{:?} {:?}{tag}\r", k.code, k.modifiers);
                if k.code == KeyCode::Esc {
                    if last_esc {
                        return Ok(());
                    }
                    last_esc = true;
                } else {
                    last_esc = false;
                }
            }
        }
    })();
    crossterm::terminal::disable_raw_mode()?;
    result
}

fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            match b[i] {
                b'r' => out.push(b'\r'),
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'e' => out.push(0x1b),
                b'x' if i + 2 < b.len() => {
                    if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                        .ok()
                        .and_then(|h| u8::from_str_radix(h, 16).ok())
                    {
                        out.push(v);
                    }
                    i += 2;
                }
                c => out.push(c),
            }
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    out
}

fn status_word(t: &hc_client::Terminal) -> String {
    match t.agent_state() {
        AgentState::Unknown => "-".into(),
        s => format!("{s:?}").to_lowercase(),
    }
}

fn summarize(d: &hc_client::EventData) -> String {
    use hc_client::EventData::*;
    match d {
        Created(t) => format!("created  {}", t.argv.join(" ")),
        Restarted(_) => "restarted (new shell)".into(),
        Lost(e) => format!("lost     {:?}", e.reason),
        Finished(e) => format!("finished {} code={:?}", e.reason.as_deref().unwrap_or("?"), e.exit_code),
        Removed => "removed".into(),
        Keep { keep } => format!("keep     {keep}"),
        Status { status, .. } => match status {
            Some(s) if !s.msg.is_empty() => format!("status   {} — {}", s.state, s.msg),
            Some(s) => format!("status   {}", s.state),
            None => "status   cleared".into(),
        },
        Turn { turn, state } => format!("turn     #{turn} ended {state}"),
        Title { title } => format!("title    {title}"),
        Labels { labels, .. } => format!("labels   {labels:?}"),
        Size { cols, rows } => format!("size     {cols}x{rows}"),
        Foreground(Some(f)) => format!("fg       {} in {}", f.name, f.cwd),
        Foreground(None) => "fg       -".into(),
        Doc { name, version } => format!("doc      {name} v{version}"),
        Unknown { kind, .. } => format!("{kind} (unknown)"),
    }
}

#[cfg(test)]
mod tests {
    use super::unescape;

    #[test]
    fn unescape_handles_hex_and_multibyte_after_backslash_x() {
        assert_eq!(unescape(r"a\x1bb\r\n"), b"a\x1bb\r\n");
        // Must not panic when a multi-byte UTF-8 char follows \x.
        assert_eq!(unescape(r"\xéok"), b"ok");
        assert_eq!(unescape(r"\x─ok"), &[0x80, b'o', b'k']);
    }
}
