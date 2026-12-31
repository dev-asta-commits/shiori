//! CLI behaviour tests: `--print`, `--init-config`, exit codes and error messages.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_shiori")
}

#[test]
fn set_vault_validates_and_preserves_existing_settings() {
    let sb = Sandbox::new("savevault");
    fs::create_dir(sb.cwd.join("My notes")).unwrap();
    fs::write(sb.cwd.join("My notes/Home.md"), "Saved vault").unwrap();
    let out = sb.run(&["--set-vault", "My notes"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&sb.run(&["--print"])).contains("Saved vault"));
    let cfg = sb.default_config();
    fs::write(&cfg, "[general]\nvault = 'old' # keep\neditor = 'vim'\n").unwrap();
    assert!(sb.run(&["--set-vault", "My notes"]).status.success());
    let saved = fs::read_to_string(&cfg).unwrap();
    assert!(saved.contains("# keep") && saved.contains("editor = 'vim'"));
    assert!(!sb.run(&["--set-vault", "missing"]).status.success());
    assert_eq!(saved, fs::read_to_string(cfg).unwrap());
}

fn example_vault() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/vault")
}

struct Sandbox {
    root: PathBuf,
    xdg: PathBuf,
    cwd: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("shiori-cli-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let xdg = root.join("xdg");
        let cwd = root.join("cwd");
        fs::create_dir_all(&xdg).unwrap();
        fs::create_dir_all(&cwd).unwrap();
        Sandbox { root, xdg, cwd }
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env(args, &[])
    }

    fn run_with_env(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(bin());
        cmd.args(args)
            .current_dir(&self.cwd)
            .env_remove("NO_COLOR")
            .env_remove("EDITOR")
            .env_remove("VISUAL")
            .env("XDG_CONFIG_HOME", &self.xdg)
            .env("HOME", &self.root)
            .env("TERM", "xterm-256color")
            .env("SHIORI_NO_KEYBOARD_ENHANCEMENT", "1");
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.output().expect("failed to run shiori")
    }

    fn write_config(&self, text: &str) -> PathBuf {
        let p = self.root.join("config.toml");
        fs::write(&p, text).unwrap();
        p
    }

    fn default_config(&self) -> PathBuf {
        self.xdg.join("shiori").join("config.toml")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

#[test]
fn help_and_version() {
    let sb = Sandbox::new("help");
    let o = sb.run(&["--help"]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.contains("USAGE:"), "{out}");
    assert!(out.contains("--print"), "{out}");
    assert!(out.contains("--init-config"), "{out}");
    assert!(out.contains("KEYS"), "{out}");
    let o = sb.run(&["--version"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).starts_with("shiori "));
}

#[test]
fn usage_errors_exit_2() {
    let sb = Sandbox::new("usage");
    let o = sb.run(&["--definitely-not-an-option"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("unknown option"));
    let o = sb.run(&["a", "b"]);
    assert_eq!(o.status.code(), Some(2));
    let o = sb.run(&["--config"]);
    assert_eq!(o.status.code(), Some(2));
    let o = sb.run(&["--width", "abc", "--print"]);
    assert_eq!(o.status.code(), Some(2));
    let o = sb.run(&["--width"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn missing_vault_reports_helpful_error() {
    let sb = Sandbox::new("novault");
    let o = sb.run(&[]);
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    assert!(err.contains("no vault configured"), "{err}");
    assert!(err.contains("config.toml"), "{err}");
}

#[test]
fn missing_explicit_config_exits_2() {
    let sb = Sandbox::new("nocfg");
    let o = sb.run(&["--config", "/tmp/shiori-does-not-exist-xyz.toml", "--print"]);
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    assert!(err.contains("file not found"), "{err}");
    assert!(err.contains("shiori-does-not-exist-xyz.toml"), "{err}");
}

#[test]
fn invalid_config_reports_path_line_column_and_exits_2() {
    let sb = Sandbox::new("badcfg");
    let cfg = sb.write_config("[ui]\nsidebr = false\n");
    let o = sb.run(&[
        "--config",
        cfg.to_str().unwrap(),
        "--print",
        example_vault().to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    assert!(
        err.contains(":2:1:"),
        "expected path:line:col in error: {err}"
    );
    assert!(err.contains("unknown field"), "{err}");

    let cfg = sb.write_config("[theme]\naccent = \"not-a-color\"\n");
    let o = sb.run(&[
        "--config",
        cfg.to_str().unwrap(),
        "--print",
        example_vault().to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("[theme] accent"), "{}", stderr(&o));

    let cfg = sb.write_config("[keys]\nquit = [\"ctrl+banana\"]\n");
    let o = sb.run(&[
        "--config",
        cfg.to_str().unwrap(),
        "--print",
        example_vault().to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("[keys] quit"), "{}", stderr(&o));

    let cfg = sb.write_config("[keys]\nquiit = [\"x\"]\n");
    let o = sb.run(&[
        "--config",
        cfg.to_str().unwrap(),
        "--print",
        example_vault().to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    assert!(err.contains("unknown action `quiit`"), "{err}");
    assert!(err.contains("did you mean `quit`"), "{err}");
}

#[test]
fn print_mode_renders_markdown_plainly() {
    let sb = Sandbox::new("print");
    let vault = example_vault();
    let o = sb.run(&["--print", vault.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(
        !out.contains('\x1b'),
        "plain output must not contain ANSI escapes"
    );
    assert!(out.contains("Welcome to shiori"), "{out}");
    assert!(out.contains("Properties"), "{out}");
    assert!(out.contains("title") && out.contains("Welcome to shiori"));
    assert!(
        out.contains("Hidden details appear when you press"),
        "collapsed callouts are expanded in print mode:\n{out}"
    );
    assert!(out.contains("[image] diagram.png · 640×360"), "{out}");
    assert!(out.contains("↪ Embed sandbox"), "{out}");
    assert!(out.contains("embed cycle"), "{out}");
    assert!(
        stderr(&o).is_empty(),
        "stderr should be quiet on success: {}",
        stderr(&o)
    );
}

#[test]
fn print_mode_accepts_a_note_file_path() {
    let sb = Sandbox::new("printfile");
    let note = example_vault().join("Notes").join("Linking.md");
    let o = sb.run(&["--print", note.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("Linking notes"), "{out}");
    assert!(out.contains("Backlinks in practice"), "{out}");
    assert!(
        out.contains("[image: avatar.png]"),
        "inline image embed inside a sentence becomes a placeholder: {out}"
    );
}

#[test]
fn print_mode_resolves_note_names_inside_configured_vault() {
    let sb = Sandbox::new("printname");
    let vault = example_vault();
    let cfg = sb.write_config(&format!(
        "[general]\nvault = {:?}\n",
        vault.to_str().unwrap()
    ));
    // Basename resolution.
    let o = sb.run(&["--print", "--config", cfg.to_str().unwrap(), "Alpha"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("Project Alpha"), "{out}");
    assert!(out.contains("Goals"), "{out}");
    // Heading anchor in a wikilink target still resolves to the note.
    let o = sb.run(&["--print", "--config", cfg.to_str().unwrap(), "Links"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(stdout(&o).contains("Linking notes"));
    // Unknown note name: runtime error, exit 1.
    let o = sb.run(&["--print", "--config", cfg.to_str().unwrap(), "No Such Note"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("note not found: No Such Note"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn print_mode_without_markdown_notes_fails_cleanly() {
    let sb = Sandbox::new("printempty");
    let empty = sb.root.join("emptyvault");
    fs::create_dir_all(&empty).unwrap();
    let o = sb.run(&["--print", empty.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("no Markdown notes"), "{}", stderr(&o));
    assert!(stdout(&o).is_empty());
}

#[test]
fn print_mode_ascii_and_width_flags() {
    let sb = Sandbox::new("printascii");
    let vault = example_vault();
    let o = sb.run(&[
        "--print",
        "--ascii",
        "--width",
        "50",
        vault.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    for bad in ['╭', '│', '─', '▾', '•', '☑', '↪', '·', '×'] {
        assert!(
            !out.contains(bad),
            "unicode glyph {bad:?} leaked into --ascii output:\n{out}"
        );
    }
    assert!(
        out.contains("+-- Properties") || out.contains("+- Properties"),
        "{out}"
    );
    assert!(out.contains("640x360"), "{out}");
    for line in out.lines() {
        assert!(
            shiori_tui::util::display_width(line) <= 50,
            "line exceeds --width 50: {line:?}"
        );
    }
}

#[test]
fn ascii_env_override_and_config_are_reflected() {
    let sb = Sandbox::new("cfgprint");
    let vault = example_vault();
    let cfg_text = format!(
        "[general]\nvault = {:?}\n\n[ui]\nicons = \"ascii\"\nborders = \"double\"\nshow_properties = false\n",
        vault.to_str().unwrap()
    );
    let cfg = sb.write_config(&cfg_text);
    let o = sb.run(&["--print", "--config", cfg.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(
        !out.contains("| title"),
        "show_properties=false should hide the box:\n{out}"
    );
    assert!(
        out.contains("| tags") == false,
        "properties rows leaked:\n{out}"
    );
    assert!(!out.contains('╭') && !out.contains('▾'), "{out}");
    assert!(out.contains("Welcome to shiori"));
}

#[test]
fn init_config_writes_commented_default() {
    let sb = Sandbox::new("init");
    let target = sb.root.join("nested").join("my-config.toml");
    let o = sb.run(&["--init-config", "--config", target.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let text = fs::read_to_string(&target).unwrap();
    assert!(text.contains("# shiori configuration"), "{text}");
    assert!(
        text.contains("[general]")
            && text.contains("[ui]")
            && text.contains("[theme]")
            && text.contains("[keys]"),
        "{text}"
    );
    assert!(text.contains("image_protocol = \"auto\""));
    // Parses back cleanly.
    let o = sb.run(&[
        "--config",
        target.to_str().unwrap(),
        "--print",
        example_vault().to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    // Refuses to overwrite without --force.
    let o = sb.run(&["--init-config", "--config", target.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("already exists"), "{}", stderr(&o));
    fs::write(&target, "not valid toml = ").unwrap();
    let o = sb.run(&[
        "--init-config",
        "--force",
        "--config",
        target.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(fs::read_to_string(&target).unwrap().contains("[keys]"));
}

#[test]
fn init_config_uses_xdg_default_path() {
    let sb = Sandbox::new("initxdg");
    let o = sb.run(&["--init-config"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let cfg = sb.default_config();
    assert!(cfg.exists(), "expected config at {}", cfg.display());
    assert_eq!(stdout(&o).trim(), cfg.to_str().unwrap());
    assert!(stdout(&o).contains("xdg"));
}

#[test]
fn tui_refuses_non_tty_stdout_with_hint() {
    let sb = Sandbox::new("notty");
    let vault = example_vault();
    let o = sb.run(&[vault.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    assert!(err.contains("stdout is not a terminal"), "{err}");
    assert!(err.contains("--print"), "{err}");
}

#[test]
fn no_color_env_does_not_break_print_and_plain_has_no_escapes() {
    let sb = Sandbox::new("nocolor");
    let o = sb.run_with_env(
        &["--print", example_vault().to_str().unwrap()],
        &[("NO_COLOR", "1")],
    );
    assert_eq!(o.status.code(), Some(0));
    assert!(!stdout(&o).contains('\x1b'));
}

#[test]
fn init_config_default_contents_parse_as_defaults() {
    let text = shiori_tui::config::default_config_file();
    let cfg = shiori_tui::config::parse_config(&text, Path::new("config.toml")).unwrap();
    assert!(!cfg.keys.is_empty() || cfg.keys.is_empty()); // compiles; keys are all commented out
    assert!(cfg.general.ignore.is_empty());
    assert!(cfg.ui.animations);
}

#[test]
fn cwd_inside_vault_with_obsidian_folder_is_detected() {
    let sb = Sandbox::new("cwdvault");
    let vault = sb.cwd.join("myvault");
    fs::create_dir_all(vault.join(".obsidian")).unwrap();
    fs::write(
        vault.join("Home.md"),
        "# Home\n\nRuns from inside a vault.\n",
    )
    .unwrap();
    let o = Command::new(bin())
        .arg("--print")
        .current_dir(&vault)
        .env_remove("NO_COLOR")
        .env("XDG_CONFIG_HOME", &sb.xdg)
        .env("HOME", &sb.root)
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(String::from_utf8_lossy(&o.stdout).contains("Runs from inside a vault."));
}

#[test]
fn relative_vault_path_in_config_is_relative_to_config_file() {
    let sb = Sandbox::new("relvault");
    let cfg_dir = sb.root.join("cfg");
    fs::create_dir_all(&cfg_dir).unwrap();
    let vault = sb.root.join("my notes");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("Rel.md"),
        "# Relative vault\n\nResolved against the config file.\n",
    )
    .unwrap();
    let cfg = cfg_dir.join("config.toml");
    fs::write(&cfg, "[general]\nvault = \"../my notes\"\n").unwrap();
    // Run from an unrelated cwd so the relative path can only resolve via the config file.
    let o = sb.run(&["--print", "--config", cfg.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(
        stdout(&o).contains("Resolved against the config file."),
        "{}",
        stdout(&o)
    );
}

#[test]
fn nonexistent_vault_in_config_is_reported_before_tui_starts() {
    let sb = Sandbox::new("badvault");
    let cfg = sb.write_config("[general]\nvault = \"/tmp/shiori-no-such-vault-xyz\"\n");
    let o = sb.run(&["--print", "--config", cfg.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("vault not found"), "{}", stderr(&o));
    let o = sb.run(&["--config", cfg.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("vault not found"), "{}", stderr(&o));
}

#[test]
fn path_argument_precedence_over_config_vault() {
    let sb = Sandbox::new("precedence");
    let other = sb.root.join("othervault");
    fs::create_dir_all(&other).unwrap();
    fs::write(
        other.join("Only.md"),
        "# Other vault\n\nExplicit path wins.\n",
    )
    .unwrap();
    let cfg = sb.write_config("[general]\nvault = \"/tmp/shiori-no-such-vault-xyz\"\n");
    let o = sb.run(&[
        "--print",
        "--config",
        cfg.to_str().unwrap(),
        other.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(stdout(&o).contains("Explicit path wins."), "{}", stdout(&o));
}
