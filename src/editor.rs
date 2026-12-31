//! Editor command resolution ($EDITOR / $VISUAL / config) and execution.

use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorSource {
    Config,
    Editor,
    Visual,
}

impl EditorSource {
    pub fn label(&self) -> &'static str {
        match self {
            EditorSource::Config => "config [general] editor",
            EditorSource::Editor => "$EDITOR",
            EditorSource::Visual => "$VISUAL",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorCmd {
    pub program: String,
    pub args: Vec<String>,
    pub source: EditorSource,
}

fn parse_cmd(spec: &str, source: EditorSource) -> Result<EditorCmd, String> {
    let parts = shlex::split(spec).ok_or_else(|| {
        format!(
            "invalid quoting in editor command from {}: {spec}",
            source.label()
        )
    })?;
    let mut it = parts.into_iter();
    let program = it
        .next()
        .filter(|p| !p.is_empty())
        .ok_or_else(|| format!("empty editor command from {}", source.label()))?;
    Ok(EditorCmd {
        program,
        args: it.collect(),
        source,
    })
}

/// Resolve the editor: config override, then $EDITOR, then $VISUAL.
pub fn resolve_editor(
    config_editor: Option<&str>,
    env_editor: Option<&str>,
    env_visual: Option<&str>,
) -> Result<EditorCmd, String> {
    if let Some(spec) = config_editor.map(str::trim).filter(|s| !s.is_empty()) {
        return parse_cmd(spec, EditorSource::Config);
    }
    if let Some(spec) = env_editor.map(str::trim).filter(|s| !s.is_empty()) {
        return parse_cmd(spec, EditorSource::Editor);
    }
    if let Some(spec) = env_visual.map(str::trim).filter(|s| !s.is_empty()) {
        return parse_cmd(spec, EditorSource::Visual);
    }
    Err("EDITOR is not set (set $EDITOR or configure [general] editor in config.toml)".into())
}

/// Run the editor on `file`, inheriting the terminal. Waits for it to exit.
pub fn run_editor(cmd: &EditorCmd, file: &Path) -> Result<ExitStatus, String> {
    let status = Command::new(&cmd.program)
        .args(&cmd.args)
        .arg(file)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| {
            format!(
                "could not run editor `{}` (from {}): {}",
                cmd.program,
                cmd.source.label(),
                e
            )
        })?;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_config_then_editor_then_visual() {
        let c = resolve_editor(Some("hx"), Some("nvim"), Some("vi")).unwrap();
        assert_eq!(c.program, "hx");
        assert_eq!(c.source, EditorSource::Config);
        let c = resolve_editor(Some("  "), Some("nvim"), Some("vi")).unwrap();
        assert_eq!(c.program, "nvim");
        assert_eq!(c.source, EditorSource::Editor);
        let c = resolve_editor(None, Some(""), Some("vi")).unwrap();
        assert_eq!(c.program, "vi");
        assert_eq!(c.source, EditorSource::Visual);
        let e = resolve_editor(None, None, None).unwrap_err();
        assert!(e.contains("EDITOR is not set"));
        let e = resolve_editor(Some("  "), Some(" "), Some("")).unwrap_err();
        assert!(e.contains("EDITOR is not set"));
    }

    #[test]
    fn parses_arguments_and_quotes() {
        let c = resolve_editor(None, Some("code --wait --new-window"), None).unwrap();
        assert_eq!(c.program, "code");
        assert_eq!(c.args, vec!["--wait", "--new-window"]);
        let c = resolve_editor(None, Some("nvim -c 'set wrap'"), None).unwrap();
        assert_eq!(c.args, vec!["-c", "set wrap"]);
        assert!(resolve_editor(None, Some("nvim 'unterminated"), None).is_err());
    }

    #[test]
    fn runs_command_with_file_argument() {
        let dir = std::env::temp_dir().join(format!("shiori-editor-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("args.txt");
        let target = dir.join("note.md");
        std::fs::write(&target, "hi").unwrap();
        let script = format!("printf '%s' \"$@\" > '{}'", out.display());
        let c = resolve_editor(None, Some(&format!("sh -c \"{script}\" _")), None).unwrap();
        let st = run_editor(&c, &target).unwrap();
        assert!(st.success());
        let got = std::fs::read_to_string(&out).unwrap();
        assert_eq!(got, target.to_string_lossy());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_missing_program() {
        let c = resolve_editor(None, Some("definitely-not-a-real-editor-xyz"), None).unwrap();
        let err = run_editor(&c, Path::new("/tmp/x")).unwrap_err();
        assert!(err.contains("could not run editor"));
    }
}
