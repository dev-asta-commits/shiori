use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::Terminal;
use shiori_tui::app::{App, AppInit, AppOutcome, MessageKind};
use shiori_tui::config::{
    default_config_file, default_config_path, expand_path, load_config, Config, Icons,
    ImageProtocol,
};
use shiori_tui::editor::{resolve_editor, run_editor};
use shiori_tui::images::{cell_pixel_size, detect_protocol, ImagePainter};
use shiori_tui::keys::Keymap;
use shiori_tui::theme::Theme;
use shiori_tui::util;
use shiori_tui::vault::{build_index, load_content, spawn_worker, LoadedContent};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
struct Cli {
    path: Option<String>,
    config: Option<String>,
    init_config: bool,
    set_vault: bool,
    force: bool,
    print: bool,
    ascii: bool,
    width: Option<u16>,
    help: bool,
    version: bool,
}

fn parse_args(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-h" | "--help" => cli.help = true,
            "-V" | "--version" => cli.version = true,
            "--init-config" => cli.init_config = true,
            "--set-vault" => cli.set_vault = true,
            "--force" => cli.force = true,
            "--print" | "--no-tui" => cli.print = true,
            "--ascii" => cli.ascii = true,
            "--config" => {
                i += 1;
                if i >= args.len() {
                    return Err("option `--config` requires a path".into());
                }
                cli.config = Some(args[i].clone());
            }
            "--width" => {
                i += 1;
                if i >= args.len() {
                    return Err("option `--width` requires a number".into());
                }
                let w: u16 = args[i]
                    .parse()
                    .map_err(|_| format!("invalid width `{}`", args[i]))?;
                cli.width = Some(w.clamp(20, 200));
            }
            "--" => {
                positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            s if s.starts_with("--config=") => {
                cli.config = Some(s["--config=".len()..].to_string())
            }
            s if s.starts_with("--width=") => {
                let v = &s["--width=".len()..];
                let w: u16 = v.parse().map_err(|_| format!("invalid width `{v}`"))?;
                cli.width = Some(w.clamp(20, 200));
            }
            s if s.starts_with('-') && s.len() > 1 => {
                return Err(format!("unknown option `{s}`"));
            }
            s => positional.push(s.to_string()),
        }
        i += 1;
    }
    if positional.len() > 1 {
        return Err("expected at most one vault/note argument".into());
    }
    cli.path = positional.pop();
    Ok(cli)
}

fn help_text() -> String {
    format!(
        r#"shiori {version} — read and traverse Obsidian vaults in the terminal

USAGE:
  shiori [OPTIONS] [PATH|NOTE]

ARGS:
  PATH|NOTE            Vault directory, a file inside a vault, or a note name
                       inside the configured vault. Defaults to [general] vault,
                       or the current directory when it contains .obsidian.

OPTIONS:
  --config <PATH>      Use this config file instead of the XDG default
  --set-vault <DIR>    Save the default vault and exit
  --init-config        Write a fully commented default config and exit
  --force              With --init-config: overwrite an existing file
  --print, --no-tui    Print the rendered note as plain text and exit
  --width <N>          Wrap width for --print (default 88)
  --ascii              Use ASCII glyphs instead of Unicode
  -h, --help           Show this help
  -V, --version        Show version

CONFIG:
  $XDG_CONFIG_HOME/shiori/config.toml  (default: ~/.config/shiori/config.toml)
  Missing config files fall back to built-in defaults. Run --init-config to
  create a documented starting point.

KEYS (defaults; all rebindable under [keys]):
  / or ctrl+p  find notes or #tags          ctrl+e      edit in $EDITOR
  ctrl+f       grep vault contents (regex)
  v / V        visual / visual line        y           copy selection or code
  enter        follow link / toggle fold    ctrl+b      backlinks
  b / e        word start / end             B / E       line start / end
  {{ / }}        previous / next paragraph
  t / o        outline / links
  h l / arrows left / right                 v / V       select text / lines
  j k / arrows move                         backspace   go back in history
  R            refresh vault                ?           show all bindings
  q / ctrl+c   quit                         ctrl+z      suspend
"#,
        version = env!("CARGO_PKG_VERSION")
    )
}

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn init_config(cli: &Cli) -> i32 {
    let path = match &cli.config {
        Some(c) => expand_path(c, &cwd()),
        None => match default_config_path() {
            Some(p) => p,
            None => {
                eprintln!(
                    "shiori: cannot determine config directory (set XDG_CONFIG_HOME or HOME)"
                );
                return 1;
            }
        },
    };
    if path.exists() && !cli.force {
        eprintln!(
            "shiori: config already exists: {} (use --force to overwrite, or --config PATH)",
            path.display()
        );
        return 2;
    }
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("shiori: cannot create {}: {e}", parent.display());
            return 1;
        }
    }
    match std::fs::write(&path, default_config_file()) {
        Ok(()) => {
            println!("{}", path.display());
            0
        }
        Err(e) => {
            eprintln!("shiori: cannot write {}: {e}", path.display());
            1
        }
    }
}

fn set_vault(path: &Path, dir: &str) -> Result<(), Box<dyn std::error::Error>> {
    use toml_edit::{DocumentMut, Item, Table};
    let vault = expand_path(dir, &cwd()).canonicalize()?;
    if dir.is_empty() || !vault.is_dir() {
        return Err("expected a vault directory".into());
    }
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => default_config_file(),
        Err(e) => return Err(e.into()),
    };
    let mut doc = source.parse::<DocumentMut>()?;
    let general = doc.entry("general").or_insert(Item::Table(Table::new()));
    let table = general
        .as_table_like_mut()
        .ok_or("expected [general] table")?;
    let mut value = toml_edit::Value::from(vault.to_str().ok_or("vault path must be UTF-8")?);
    if let Some(old) = table.get("vault").and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    table.insert("vault", Item::Value(value));
    let updated = doc.to_string();
    shiori_tui::config::parse_config(&updated, path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, updated)?;
    println!("Default vault: {}", vault.display());
    Ok(())
}

struct Startup {
    vault: PathBuf,
    initial_rel: Option<String>,
    initial_query: Option<String>,
}

fn canonical_ish(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn resolve_startup(
    cli_path: Option<&str>,
    cfg: &Config,
    config_path: &Path,
) -> Result<Startup, String> {
    let base = config_path.parent().unwrap_or_else(|| Path::new("."));
    let cfg_vault: Option<PathBuf> = cfg
        .general
        .vault
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| canonical_ish(&expand_path(v, base)));
    let here = cwd();
    match cli_path {
        Some(p) => {
            let pp = expand_path(p, &here);
            if pp.is_dir() {
                Ok(Startup {
                    vault: canonical_ish(&pp),
                    initial_rel: None,
                    initial_query: None,
                })
            } else if pp.is_file() {
                let abs_file = canonical_ish(&pp);
                if let Some(cv) = &cfg_vault {
                    if let Ok(rel) = abs_file.strip_prefix(cv) {
                        return Ok(Startup {
                            vault: cv.clone(),
                            initial_rel: Some(rel.to_string_lossy().replace('\\', "/")),
                            initial_query: None,
                        });
                    }
                }
                let parent = abs_file
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("/"));
                let name = abs_file
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string());
                Ok(Startup {
                    vault: parent,
                    initial_rel: name,
                    initial_query: None,
                })
            } else if let Some(cv) = cfg_vault {
                Ok(Startup {
                    vault: cv,
                    initial_rel: None,
                    initial_query: Some(p.to_string()),
                })
            } else {
                Err(format!(
                    "path not found: {p} (and no default vault is configured; set [general] vault or pass a vault directory)"
                ))
            }
        }
        None => {
            if let Some(cv) = cfg_vault {
                Ok(Startup {
                    vault: cv,
                    initial_rel: None,
                    initial_query: None,
                })
            } else if here.join(".obsidian").is_dir() {
                Ok(Startup {
                    vault: here,
                    initial_rel: None,
                    initial_query: None,
                })
            } else {
                Err("no vault configured: pass a vault path (`shiori ~/vault`), set `vault` under [general] in config.toml, or run inside a vault folder".into())
            }
        }
    }
}

fn run_print(cli: &Cli, cfg: &Config, startup: Startup) -> i32 {
    let index = match build_index(&startup.vault, &cfg.general.ignore, &mut |_, _| {}) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("shiori: {e}");
            return 1;
        }
    };
    let rel = if let Some(rel) = startup.initial_rel {
        if index.file_entry(&rel).is_none() {
            eprintln!("shiori: file not found in vault: {rel}");
            return 1;
        }
        rel
    } else if let Some(q) = startup.initial_query {
        let t = q.trim();
        let mut found = None;
        if let Some(norm) = util::normalize_rel(t) {
            if index.file_entry(&norm).is_some() {
                found = Some(norm);
            }
        }
        if found.is_none() {
            found = index
                .resolve_note(t, "")
                .or_else(|| index.resolve_file(t, ""));
        }
        match found {
            Some(r) => r,
            None => {
                eprintln!("shiori: note not found: {q}");
                return 1;
            }
        }
    } else {
        let found = index
            .notes
            .keys()
            .find(|r| r.eq_ignore_ascii_case("readme.md"))
            .or_else(|| index.notes.keys().find(|r| !r.contains('/')))
            .or_else(|| index.notes.keys().next())
            .cloned();
        match found {
            Some(r) => r,
            None => {
                eprintln!(
                    "shiori: no Markdown notes in vault {}",
                    startup.vault.display()
                );
                return 1;
            }
        }
    };
    let content = load_content(
        &startup.vault,
        &index,
        &rel,
        cfg.general.max_embed_depth as usize,
    );
    let doc = match content {
        LoadedContent::Note(d) => d,
        LoadedContent::Image(img) => shiori_tui::markdown::Doc::image_only(img),
        LoadedContent::Other { rel, .. } => {
            eprintln!("shiori: no text preview for {rel}");
            return 1;
        }
        LoadedContent::Error(e) => {
            eprintln!("shiori: {e}");
            return 1;
        }
    };
    let width = cli.width.unwrap_or(88);
    print!("{}", shiori_tui::plain::render_plain(&doc, cfg, width));
    0
}

// ---------------------------------------------------------------------------
// Terminal lifecycle
// ---------------------------------------------------------------------------

static PASTE_ON: AtomicBool = AtomicBool::new(false);
static KBD_ON: AtomicBool = AtomicBool::new(false);
static PANIC_HOOK: Once = Once::new();

fn kbd_enhancement_supported() -> bool {
    if std::env::var_os("SHIORI_NO_KEYBOARD_ENHANCEMENT").is_some() {
        return false;
    }
    if let Ok(term) = std::env::var("TERM") {
        if term == "dumb" || term.is_empty() {
            return false;
        }
    } else {
        return false;
    }
    matches!(
        ratatui::crossterm::terminal::supports_keyboard_enhancement(),
        Ok(true)
    )
}

fn tty_enter() -> io::Result<()> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    if kbd_enhancement_supported() {
        if execute!(
            out,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )
        .is_ok()
        {
            KBD_ON.store(true, Ordering::SeqCst);
        }
    }
    if let Err(e) = execute!(out, EnterAlternateScreen) {
        if KBD_ON.swap(false, Ordering::SeqCst) {
            let _ = execute!(out, PopKeyboardEnhancementFlags);
        }
        let _ = disable_raw_mode();
        return Err(e);
    }
    if execute!(out, EnableBracketedPaste).is_ok() {
        PASTE_ON.store(true, Ordering::SeqCst);
    }
    let _ = out.flush();
    Ok(())
}

fn tty_leave() {
    let mut out = io::stdout();
    if PASTE_ON.swap(false, Ordering::SeqCst) {
        let _ = execute!(out, DisableBracketedPaste);
    }
    if KBD_ON.swap(false, Ordering::SeqCst) {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(out, LeaveAlternateScreen, ratatui::crossterm::cursor::Show);
    let _ = disable_raw_mode();
    let _ = out.flush();
}

fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Disable extra modes, leave the alternate screen and restore the cursor/raw mode.
            tty_leave();
            prev(info);
        }));
    });
}

// ---------------------------------------------------------------------------
// TUI event loop
// ---------------------------------------------------------------------------

fn open_url(url: &str) -> Result<(), String> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not open browser: {e}"))
}

fn run_tui(
    cli: &Cli,
    cfg: Config,
    theme: Theme,
    keymap: Keymap,
    startup: Startup,
    config_path: PathBuf,
) -> i32 {
    if !io::stdout().is_terminal() {
        eprintln!("shiori: stdout is not a terminal. Use `shiori --print` for plain output.");
        return 2;
    }
    install_panic_hook();
    if let Err(e) = tty_enter() {
        eprintln!("shiori: cannot initialize terminal: {e}");
        return 1;
    }
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            tty_leave();
            eprintln!("shiori: cannot initialize terminal: {e}");
            return 1;
        }
    };
    let _ = cli;
    let protocol = detect_protocol(cfg.ui.image_protocol);
    let cell_px = cell_pixel_size();
    let worker = spawn_worker();
    let initial_target = startup
        .initial_rel
        .clone()
        .or(startup.initial_query.clone());
    let mut app = App::new(AppInit {
        cfg,
        theme,
        keymap,
        vault: startup.vault,
        config_path,
        worker_tx: worker.tx,
        worker_rx: worker.rx,
        protocol,
        cell_px,
        initial_target,
        indexing_expected: true,
    });
    let mut painter = ImagePainter::new(protocol);
    let result = event_loop(&mut terminal, &mut app, &mut painter);
    let _ = painter.teardown(&mut io::stdout());
    let _ = io::stdout().flush();
    tty_leave();
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("shiori: {e}");
            1
        }
    }
}

type DefaultTerminal = Terminal<CrosstermBackend<io::Stdout>>;

fn enter_after_child(
    terminal: &mut DefaultTerminal,
    painter: &mut ImagePainter,
) -> Result<(), String> {
    tty_enter().map_err(|e| format!("cannot re-enter terminal: {e}"))?;
    painter.reset_cache();
    terminal
        .clear()
        .map_err(|e| format!("cannot clear terminal: {e}"))?;
    Ok(())
}

fn local_copy(text: &str) -> bool {
    if std::env::var_os("SSH_CONNECTION").is_some() {
        return false;
    }
    let (program, args): (_, &[&str]) = if cfg!(target_os = "macos") {
        ("pbcopy", &[])
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        ("wl-copy", &[])
    } else if std::env::var_os("DISPLAY").is_some() {
        ("xclip", &["-selection", "clipboard"])
    } else {
        return false;
    };
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let written = child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .is_ok();
    child.wait().is_ok_and(|s| s.success()) && written
}

fn event_loop(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    painter: &mut ImagePainter,
) -> io::Result<()> {
    let (theme_tx, theme_rx) = std::sync::mpsc::sync_channel(1);
    if app.theme.colors {
        let path = app.config_path.with_file_name("theme.toml");
        let overrides = app.cfg.theme.clone();
        // Keep file I/O off the input thread. Ignore partial writes and retain
        // the last good palette while a theme generator replaces the file.
        if path != app.config_path {
            std::thread::spawn(move || {
                let mut last = String::new();
                loop {
                    if let Ok(source) = std::fs::read_to_string(&path) {
                        if source != last && !source.trim().is_empty() {
                            if let Ok(theme) = overrides.with_palette_file(&source) {
                                if theme_tx.send(theme).is_err() {
                                    break;
                                }
                                last = source;
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
        }
    }
    let (send, receive) = std::sync::mpsc::channel::<String>();
    let (done, results) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for text in receive {
            let fallback = (!local_copy(&text)).then_some(text);
            if done.send(fallback).is_err() {
                break;
            }
        }
    });
    let mut dirty = true;
    loop {
        if let Ok(theme) = theme_rx.try_recv() {
            app.theme = theme;
            app.layout_dirty = true;
            dirty = true;
        }
        while let Ok(result) = results.try_recv() {
            match result {
                None => app.set_message(MessageKind::Success, "Copied to clipboard"),
                Some(text) if text.len() <= 75000 => {
                    use base64::Engine;
                    let data = base64::engine::general_purpose::STANDARD.encode(text);
                    let mut out = io::stdout().lock();
                    write!(out, "\x1b]52;c;{data}\x1b\\")?;
                    out.flush()?;
                    app.set_message(MessageKind::Info, "Sent to terminal clipboard");
                }
                Some(_) => app.set_message(MessageKind::Error, "Too large for terminal clipboard"),
            }
            dirty = true;
        }
        if app.pump() {
            dirty = true;
        }
        if app.tick(Instant::now()) {
            dirty = true;
        }
        if dirty {
            let mut out = io::stdout();
            out.write_all(b"\x1b[?2026h")?;
            let frame_res: io::Result<()> = (|| {
                if painter.needs_clear_before_draw() {
                    terminal.clear()?;
                    painter.forget_placed();
                }
                let mut placements = Vec::new();
                terminal.draw(|frame| {
                    let res = shiori_tui::render::draw(app, frame);
                    placements = res.placements;
                })?;
                if !placements.is_empty() {
                    out.write_all(b"\x1b7")?;
                }
                painter.paint(&mut out, &placements)?;
                if !placements.is_empty() {
                    out.write_all(b"\x1b8")?;
                }
                Ok(())
            })();
            // Always close the synchronized update, even when drawing failed.
            let _ = out.write_all(b"\x1b[?2026l");
            let _ = out.flush();
            frame_res?;
            dirty = app.animating();
        }
        if app.should_quit {
            return Ok(());
        }
        if let Some(outcome) = app.take_outcome() {
            match outcome {
                AppOutcome::Copy(text) => {
                    if text.is_empty() {
                        app.set_message(MessageKind::Info, "Nothing selected");
                    } else if send.send(text).is_err() {
                        app.set_message(MessageKind::Error, "Clipboard unavailable");
                    }
                    dirty = true;
                }
                AppOutcome::Edit(path) => {
                    let editor_cmd = resolve_editor(
                        app.cfg.general.editor.as_deref(),
                        std::env::var("EDITOR").ok().as_deref(),
                        std::env::var("VISUAL").ok().as_deref(),
                    );
                    match editor_cmd {
                        Err(msg) => {
                            app.set_message(MessageKind::Error, msg);
                            dirty = true;
                        }
                        Ok(cmd) => {
                            let _ = painter.teardown(&mut io::stdout());
                            dirty = true;
                            tty_leave();
                            let child_result = run_editor(&cmd, &path);
                            let reenter = enter_after_child(terminal, painter);
                            match reenter {
                                Err(e) => {
                                    // Cannot restore the TUI: report and exit rather than run blind.
                                    eprintln!("shiori: {e}");
                                    return Err(io::Error::new(io::ErrorKind::Other, e));
                                }
                                Ok(()) => {
                                    app.after_editor(child_result);
                                }
                            }
                        }
                    }
                }
                AppOutcome::Suspend => {
                    let _ = painter.teardown(&mut io::stdout());
                    tty_leave();
                    // Stop this process; the shell takes over until `fg` continues us.
                    unsafe {
                        libc::raise(libc::SIGTSTP);
                    }
                    if let Err(e) = enter_after_child(terminal, painter) {
                        eprintln!("shiori: {e}");
                        return Err(io::Error::new(io::ErrorKind::Other, e));
                    }
                    app.on_resume();
                    dirty = true;
                }
                AppOutcome::OpenUrl(url) => {
                    if let Err(e) = open_url(&url) {
                        app.set_message(MessageKind::Error, e);
                    }
                    dirty = true;
                }
            }
            continue;
        }
        // Wait for the next input event, waking periodically to pump worker messages.
        if event::poll(Duration::from_millis(if dirty { 16 } else { 80 }))? {
            match event::read()? {
                Event::Key(ev)
                    if ev.kind == KeyEventKind::Press || ev.kind == KeyEventKind::Repeat =>
                {
                    app.handle_key(ev, Instant::now());
                }
                Event::Paste(text) => {
                    app.handle_paste(&text);
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
            dirty = true;
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&args);
    std::process::exit(code);
}

fn run(args: &[String]) -> i32 {
    let cli = match parse_args(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("shiori: {e}");
            eprintln!("Try `shiori --help` for usage.");
            return 2;
        }
    };
    if cli.help {
        print!("{}", help_text());
        return 0;
    }
    if cli.version {
        println!("shiori {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    if cli.set_vault && (cli.init_config || cli.print || cli.path.is_none()) {
        eprintln!("shiori: use --set-vault DIR with an optional --config PATH");
        return 2;
    }
    if cli.init_config {
        return init_config(&cli);
    }
    let explicit_cfg = cli.config.as_deref().map(|c| expand_path(c, &cwd()));
    if cli.set_vault {
        let Some(path) = explicit_cfg.or_else(default_config_path) else {
            eprintln!("shiori: cannot determine config directory");
            return 2;
        };
        return match set_vault(&path, cli.path.as_deref().unwrap()) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("shiori: cannot set vault in {}: {e}", path.display());
                2
            }
        };
    }
    let (mut cfg, config_path, _exists) = match load_config(explicit_cfg.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("shiori: {e}");
            return 2;
        }
    };
    if cli.ascii {
        cfg.ui.icons = Icons::Ascii;
    }
    let theme = match cfg.theme() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("shiori: {}: {e}", config_path.display());
            return 2;
        }
    };
    let keymap = match cfg.keymap() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("shiori: {}: {e}", config_path.display());
            return 2;
        }
    };
    let startup = match resolve_startup(cli.path.as_deref(), &cfg, &config_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("shiori: {e}");
            return 2;
        }
    };
    if !startup.vault.is_dir() {
        eprintln!(
            "shiori: vault not found or not a directory: {}",
            startup.vault.display()
        );
        return 2;
    }
    if cli.print {
        run_print(&cli, &cfg, startup)
    } else {
        run_tui(&cli, cfg, theme, keymap, startup, config_path)
    }
}

// Keep ImageProtocol imported for documentation/config completeness checks in tests.
#[allow(dead_code)]
fn _protocol_variants() -> [ImageProtocol; 4] {
    [
        ImageProtocol::Auto,
        ImageProtocol::Kitty,
        ImageProtocol::Iterm,
        ImageProtocol::None,
    ]
}
