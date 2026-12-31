//! Frame-level tests: drive the real `App` against a temporary or example vault and
//! render pinned terminal sizes through Ratatui's `TestBackend`.

use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;
use shiori_tui::app::{App, AppInit, AppOutcome, Modal, Preview};
use shiori_tui::config::{Borders, Config, Icons};
use shiori_tui::images::Protocol;
use shiori_tui::keys::Keymap;
use shiori_tui::render::{self, DrawResult};
use shiori_tui::theme::Theme;
use shiori_tui::vault::spawn_worker;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn example_vault() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/vault")
}

fn temp_vault(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("shiori-frame-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_app(vault: &Path, target: Option<&str>, tweak: impl FnOnce(&mut Config)) -> App {
    let mut cfg = Config::default().normalized();
    tweak(&mut cfg);
    let theme = match cfg.theme.to_palette() {
        Ok(p) => Theme::new(cfg.theme.colors, p),
        Err(e) => panic!("palette: {e}"),
    };
    let keymap = Keymap::with_overrides(&cfg.keys).unwrap();
    let worker = spawn_worker();
    let mut app = App::new(AppInit {
        cfg,
        theme,
        keymap,
        vault: vault.to_path_buf(),
        config_path: PathBuf::from("/home/user/.config/shiori/config.toml"),
        worker_tx: worker.tx,
        worker_rx: worker.rx,
        protocol: Protocol::None,
        cell_px: None,
        initial_target: target.map(|s| s.to_string()),
        indexing_expected: true,
    });
    app.set_view(120, 36);
    pump_until_ready(&mut app);
    app
}

fn pump_until_ready(app: &mut App) {
    let start = Instant::now();
    loop {
        app.pump();
        let loading = app.indexing.is_some()
            || matches!(app.preview, Preview::Loading { .. })
            || app.index.is_none();
        if !loading {
            app.ensure_layout();
            return;
        }
        if start.elapsed() > Duration::from_secs(8) {
            panic!(
                "worker timeout: indexing={:?} preview_loading={} index={}",
                app.indexing,
                matches!(app.preview, Preview::Loading { .. }),
                app.index.is_some()
            );
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn render(app: &mut App, w: u16, h: u16) -> (Vec<String>, DrawResult, Buffer) {
    let backend = TestBackend::new(w, h);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut res = DrawResult::default();
    terminal
        .draw(|frame| {
            res = render::draw(app, frame);
        })
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    let mut lines = Vec::new();
    for y in 0..h {
        let mut s = String::new();
        for x in 0..w {
            let cell = &buf[(x, y)];
            s.push_str(cell.symbol());
        }
        lines.push(s.trim_end().to_string());
    }
    (lines, res, buf)
}

fn key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    app.handle_key(KeyEvent::new(code, mods), Instant::now());
}

fn press(app: &mut App, c: char) {
    key(app, KeyCode::Char(c), KeyModifiers::NONE);
}

fn type_str(app: &mut App, s: &str) {
    for c in s.chars() {
        press(app, c);
    }
}

fn frame_text(lines: &[String]) -> String {
    lines.join("\n")
}

#[test]
fn grep_searches_source_and_opens_selected_match() {
    fn wait(app: &mut App) {
        let start = Instant::now();
        loop {
            app.pump();
            let Some(Modal::Finder(f)) = &app.modal else {
                panic!("missing grep")
            };
            if f.searching.is_none() {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let vault = temp_vault("grep");
    std::fs::write(
        vault.join("Start.md"),
        "---\ntags: [guide]\naliases: [First Place]\n---\nNothing here",
    )
    .unwrap();
    std::fs::write(
        vault.join("Tasks.md"),
        "# Tasks\n\nTODO 12\n\n猫 TODO 12 again",
    )
    .unwrap();
    std::fs::write(vault.join(".hidden.md"), "TODO 12").unwrap();
    let mut app = make_app(&vault, Some("Start"), |_| {});
    key(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    type_str(&mut app, "[");
    wait(&mut app);
    assert!(frame_text(&render(&mut app, 80, 24).0).contains("Invalid"));
    key(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
    type_str(&mut app, r"todo \d+");
    wait(&mut app);
    let screen = frame_text(&render(&mut app, 80, 24).0);
    assert!(
        screen.contains("2 lines") && screen.contains("Tasks.md:5"),
        "{screen}"
    );
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump_until_ready(&mut app);
    assert_eq!(app.current_rel.as_deref(), Some("Tasks.md"));
    assert_eq!(
        (app.cursor_row, app.cursor_col),
        (row_with(&app, "again"), 2)
    );
    key(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    app.handle_paste("# Tasks");
    wait(&mut app);
    assert!(frame_text(&render(&mut app, 44, 10).0).contains("Tasks.md:1"));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    app.ensure_layout();
    assert!(app.modal.is_none());
    assert_eq!(app.cursor_row, row_with(&app, "Tasks"));
    key(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    app.handle_paste("#guide");
    wait(&mut app);
    assert!(frame_text(&render(&mut app, 80, 24).0).contains("tags: #guide"));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump_until_ready(&mut app);
    assert_eq!(app.cursor_row, row_with(&app, "guide"));
    press(&mut app, 'p');
    assert!(app.props_collapsed);
    key(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    app.handle_paste("alias:first");
    wait(&mut app);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    app.ensure_layout();
    assert!(!app.props_collapsed);
    assert_eq!(app.cursor_row, row_with(&app, "First Place"));
    std::fs::remove_dir_all(vault).unwrap();
}

fn row_with(app: &App, needle: &str) -> usize {
    let rd = app.rendered.as_ref().expect("rendered");
    rd.rows
        .iter()
        .position(|r| r.text().contains(needle))
        .unwrap_or_else(|| {
            panic!(
                "no row contains {needle:?}\nrows:\n{}",
                rd.rows
                    .iter()
                    .map(|r| r.text())
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        })
}

fn wait_for_note(app: &mut App, rel: &str) {
    let start = Instant::now();
    loop {
        app.pump();
        app.ensure_layout();
        if app.current_rel.as_deref() == Some(rel) && matches!(app.preview, Preview::Note { .. }) {
            return;
        }
        if start.elapsed() > Duration::from_secs(5) {
            panic!(
                "timeout waiting for note {rel}; current={:?} preview_loading={}",
                app.current_rel,
                matches!(app.preview, Preview::Loading { .. })
            );
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[test]
fn wide_layout_120x36_shows_preview_status() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    assert_eq!(app.current_rel.as_deref(), Some("Welcome.md"));
    let (lines, res, _buf) = render(&mut app, 120, 36);
    let text = frame_text(&lines);

    assert!(!text.contains("Explorer"));
    assert!(lines[1].contains("─"));
    assert!(text.contains("Welcome to shiori"), "title missing:\n{text}");
    assert!(lines[35].contains("edit"), "hints missing: {:?}", lines[35]);
    assert!(lines[35].ends_with("enter collapse"));
    assert!(!lines[35].contains("Preview"));
    // Properties box inside preview.
    assert!(text.contains("╭─ Properties"), "{text}");
    assert!(text.contains("title") && text.contains("Welcome to shiori"));
    assert!(text.contains("meta") && text.contains("area: demo, revision: 3"));
    // Collapsed callout shows a collapsed glyph and hides its body.
    assert!(
        text.contains("▸ Warning This one starts collapsed"),
        "{text}"
    );
    assert!(!text.contains("Hidden details appear"), "{text}");
    // Expanded callout with bar.
    assert!(text.contains("▾ Tip Quick start"), "{text}");
    // Image placeholders without an image protocol live further down the document.
    let all_rows = app
        .rendered
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .map(|r| r.text())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        all_rows.contains("[image] diagram.png · 640×360"),
        "{all_rows}"
    );
    assert!(res.placements.is_empty());
    assert_eq!(res.cursor, Some((22, 2)));
    // Frame rows never exceed the requested width.
    for l in &lines {
        assert!(
            shiori_tui::util::display_width(l) <= 120,
            "line too wide: {l:?}"
        );
    }
}

#[test]
fn narrow_60x24_falls_back_to_single_pane() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (lines, _res, _buf) = render(&mut app, 60, 24);
    let text = frame_text(&lines);
    assert!(
        !text.contains("Explorer"),
        "sidebar must be hidden at 60 cols:\n{text}"
    );
    assert!(
        lines[0].starts_with("   Welcome ") && lines[0].ends_with("vault"),
        "preview header on first row: {:?}",
        lines[0]
    );
    // Preview is still fully usable: properties and content render.
    assert!(text.contains("Properties"), "{text}");
    assert!(text.contains("Welcome to shiori"));
    assert!(lines[23].contains("edit"), "hints on 60 cols:\n{text}");
    for l in &lines {
        assert!(
            shiori_tui::util::display_width(l) <= 60,
            "line too wide: {l:?}"
        );
    }
}

#[test]
fn too_small_shows_truthful_dimensions_and_quits() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (lines, _res, _buf) = render(&mut app, 40, 9);
    let text = frame_text(&lines);
    assert!(text.contains("Terminal too small"), "{text}");
    assert!(text.contains("need 44"), "{text}");
    assert!(text.contains("have 40"), "{text}");
    assert!(!text.contains("Explorer"));
    // Esc does nothing at the root; q still quits from the too-small screen.
    press(&mut app, 27 as char); // not Esc; ignore
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.should_quit);
    press(&mut app, 'q');
    assert!(app.should_quit);
    // Ctrl+C quits too.
    let mut app2 = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (_, _, _) = render(&mut app2, 30, 8);
    key(&mut app2, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(app2.should_quit);
}

#[test]
fn callout_toggle_from_keyboard_collapses_and_expands() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (_, _, _) = render(&mut app, 120, 36);
    // Toggle the collapsed warning callout open.
    app.cursor_row = row_with(&app, "▸ Warning This one starts collapsed");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let (lines, _, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(
        text.contains("▾ Warning This one starts collapsed"),
        "{text}"
    );
    assert!(
        text.contains("Hidden details appear when you press"),
        "{text}"
    );
    // Toggle the tip callout closed.
    app.cursor_row = row_with(&app, "▾ Tip Quick start");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let (lines2, _, _) = render(&mut app, 120, 36);
    let text2 = frame_text(&lines2);
    assert!(text2.contains("▸ Tip Quick start"), "{text2}");
    assert!(!text2.contains("Press / to search notes"), "{text2}");
    let (_, res, _) = render(&mut app, 120, 36);
    let rd = app.rendered.as_ref().unwrap();
    let cursor_y: u16 = 2 + rd.rows[app.scroll_row..app.cursor_row]
        .iter()
        .map(|r| r.height.max(1))
        .sum::<u16>();
    assert_eq!(res.cursor, Some((22, cursor_y)));
}

#[test]
fn properties_toggle_via_enter_and_p() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (_, _, _) = render(&mut app, 120, 36);
    app.cursor_row = 0;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let (lines, _, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(text.contains("▸ Properties · 7"), "{text}");
    assert!(
        !text.contains("│ title"),
        "box should be collapsed:\n{text}"
    );
    // `p` toggles it back open.
    press(&mut app, 'p');
    let (lines2, _, _) = render(&mut app, 120, 36);
    assert!(
        frame_text(&lines2).contains("╭─ Properties"),
        "{}",
        lines2[0]
    );
    // Toggle via `p` again collapses.
    press(&mut app, 'p');
    let (lines3, _, _) = render(&mut app, 120, 36);
    assert!(frame_text(&lines3).contains("▸ Properties · 7"));
}

#[test]
fn finder_filters_selects_and_opens_note() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    press(&mut app, '/');
    assert!(matches!(app.modal, Some(Modal::Finder(_))));
    let (lines, res, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(text.contains("Find notes"), "{text}");
    assert!(text.contains("›"), "query prompt missing: {text}");
    assert!(res.cursor.is_some(), "finder must place the text cursor");
    // Recents first: Welcome is the most recent.
    let title_row = lines.iter().position(|l| l.contains("Find notes")).unwrap();
    let sep_row = (title_row + 1..lines.len())
        .find(|&i| lines[i].contains("───"))
        .unwrap();
    let first_item = &lines[sep_row + 1];
    assert!(
        first_item.contains("Welcome"),
        "recents should be listed first: {first_item:?}"
    );
    let link_item = lines
        .iter()
        .skip(sep_row + 1)
        .position(|l| l.contains("Linking"))
        .unwrap();
    assert!(link_item > 0, "other notes follow recents");

    type_str(&mut app, "link");
    let (lines2, _, _) = render(&mut app, 120, 36);
    let text2 = frame_text(&lines2);
    assert!(text2.contains("Linking"), "{text2}");
    assert!(text2.contains("› link"), "query not shown: {text2}");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    wait_for_note(&mut app, "Notes/Linking.md");
    assert!(app.modal.is_none());
    let (lines3, _, _) = render(&mut app, 120, 36);
    let text3 = frame_text(&lines3);
    assert!(text3.contains("Linking notes"), "{text3}");
    assert_eq!(
        app.recents.first().map(|s| s.as_str()),
        Some("Notes/Linking.md")
    );

    // Ctrl+P opens the finder too; Esc closes it.
    key(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
    assert!(matches!(app.modal, Some(Modal::Finder(_))));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.modal.is_none());
    assert!(!app.should_quit);

    // Backspace in an empty query does not panic and keeps the modal open.
    press(&mut app, '/');
    key(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
    assert!(matches!(app.modal, Some(Modal::Finder(_))));
    // Ctrl+C closes the finder without quitting the app.
    key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(app.modal.is_none());
    assert!(!app.should_quit);
}

#[test]
fn finder_tag_query_opens_tag_picker() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    press(&mut app, '/');
    type_str(&mut app, "#guide");
    let (lines, _, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(text.contains("#guide"), "{text}");
    assert!(text.contains("2 notes"), "tag count missing: {text}");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(matches!(app.modal, Some(Modal::Picker(_))));
    let (lines2, _, _) = render(&mut app, 120, 36);
    let text2 = frame_text(&lines2);
    assert!(text2.contains("Tag #guide"), "{text2}");
    assert!(text2.contains("Linking"), "{text2}");
    assert!(text2.contains("Welcome"), "{text2}");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    wait_for_note(&mut app, "Notes/Linking.md");
}

#[test]
fn paste_into_finder_strips_newlines() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    press(&mut app, '/');
    app.handle_paste("embed\nsandbox\n");
    if let Some(Modal::Finder(f)) = &app.modal {
        assert_eq!(f.query, "embed sandbox ");
        assert!(f.items.iter().any(|i| matches!(&i.kind, shiori_tui::app::FinderKind::Note(r) if r == "Notes/Embed sandbox.md")));
    } else {
        panic!("finder closed");
    }
}

#[test]
fn pickers_backlinks_outline_outgoing_links() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    // Backlinks of Welcome come from several notes.
    key(&mut app, KeyCode::Char('b'), KeyModifiers::CONTROL);
    let (lines, _, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(text.contains("Backlinks · Welcome"), "{text}");
    assert!(text.contains("Linking"), "{text}");
    assert!(
        text.contains("L3 · "),
        "snippet/line sub-label missing: {text}"
    );
    // Select the "Linking" entry and open it.
    let target_idx = match &app.modal {
        Some(Modal::Picker(p)) => p.items.iter().position(|it| it.label == "Linking").unwrap(),
        other => panic!("expected picker, got {other:?}"),
    };
    for _ in 0..target_idx {
        press(&mut app, 'j');
    }
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    wait_for_note(&mut app, "Notes/Linking.md");

    // Outline picker jumps to a heading.
    let (_, _, _) = render(&mut app, 120, 36);
    press(&mut app, 't');
    let (lines_o, _, _) = render(&mut app, 120, 36);
    let text_o = frame_text(&lines_o);
    assert!(text_o.contains("Outline · Linking"), "{text_o}");
    assert!(text_o.contains("Backlinks in practice"), "{text_o}");
    // Select "Backlinks in practice" (second outline entry) and jump.
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let anchor_row = app.rendered.as_ref().unwrap().anchors["backlinks-in-practice"];
    assert_eq!(app.cursor_row, anchor_row);

    // Outgoing links picker.
    press(&mut app, 'o');
    let (lines_l, _, _) = render(&mut app, 120, 36);
    let text_l = frame_text(&lines_l);
    assert!(text_l.contains("Outgoing links · Linking"), "{text_l}");
    assert!(text_l.contains("[[Welcome"), "{text_l}");
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.modal.is_none());
}

#[test]
fn enter_on_link_follows_and_enter_on_line_with_multiple_links_opens_picker() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let _ = render(&mut app, 120, 36);
    // Row with the single link to "Linking notes" + anchor alias? Use the wikilink row.
    // Find a row with exactly one link on it.
    let rd = app.rendered.as_ref().unwrap();
    let row = rd
        .rows
        .iter()
        .position(|r| r.link_indices().len() == 1 && r.text().contains("Linking notes"))
        .expect("row with single link");
    app.cursor_row = row;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    wait_for_note(&mut app, "Notes/Linking.md");

    // Row with several links opens the links picker.
    let row2 = row_with(&app, "Backlinks are collected");
    // That paragraph may only have no links; instead use "More links" list items individually.
    let _ = row2;
    // Craft a line with two tags (two link targets) in Linking/Embed? Use Welcome's tags row.
    press(&mut app, '/');
    type_str(&mut app, "welcome");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    wait_for_note(&mut app, "Welcome.md");
    let _ = render(&mut app, 120, 36);
    let row_tags = row_with(&app, "#guide #project/shiori");
    app.cursor_row = row_tags;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(
        matches!(app.modal, Some(Modal::Picker(_))),
        "multi-link row opens picker"
    );
    let (lines, _, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(text.contains("Links on this line"), "{text}");
    assert!(text.contains("project/shiori"), "{text}");
}

#[test]
fn unresolved_link_shows_persistent_error_until_esc() {
    let dir = temp_vault("unresolved");
    std::fs::write(
        dir.join("A.md"),
        "Only [[Missing Page]] here.\n\n# Real Heading\n\ntext\n",
    )
    .unwrap();
    let mut app = make_app(&dir, Some("A"), |_| {});
    let (_, _, _) = render(&mut app, 100, 24);
    app.cursor_row = 0;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let (lines, _, _) = render(&mut app, 100, 24);
    let status = &lines[23];
    assert!(status.contains("Unresolved link: Missing Page"), "{status}");
    assert!(
        status.contains("esc dismiss"),
        "error must be dismissible: {status}"
    );
    // Transient tick does not clear errors.
    let _ = app.tick(Instant::now() + Duration::from_secs(60));
    assert!(app.message.is_some());
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.message.is_none());
    assert!(!app.should_quit);
    // Esc again at the root does nothing.
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.should_quit);

    // Jumping to an unknown heading reports an error; a known one moves the cursor.
    app.jump_anchor("No Such Heading");
    let (lines2, _, _) = render(&mut app, 100, 24);
    assert!(
        lines2[23].contains("Heading not found: No Such Heading"),
        "{:?}",
        lines2[23]
    );
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.message.is_none());
    app.jump_anchor("Real Heading");
    assert_eq!(
        app.cursor_row,
        app.rendered.as_ref().unwrap().anchors["real-heading"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn help_modal_lists_all_bindings_and_closes_without_quitting() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    press(&mut app, '?');
    assert!(matches!(app.modal, Some(Modal::Help(_))));
    let (lines, _, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(text.contains("Help"), "{text}");
    assert!(text.contains("General"), "{text}");
    assert!(text.contains("Quit shiori"), "{text}");
    assert!(text.contains("Find a note or #tag"), "{text}");
    assert!(text.contains("Edit current file in $EDITOR"), "{text}");
    assert!(
        text.contains("config: /home/user/.config/shiori/config.toml"),
        "{text}"
    );
    assert!(text.contains("vault:"), "{text}");
    // 'q' closes help (does not quit).
    press(&mut app, 'q');
    assert!(app.modal.is_none());
    assert!(!app.should_quit);

    // Scroll to bottom and back.
    press(&mut app, '?');
    key(&mut app, KeyCode::PageDown, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('G'), KeyModifiers::SHIFT);
    let (lines2, _, _) = render(&mut app, 120, 36);
    let text2 = frame_text(&lines2);
    assert!(
        text2.contains("Move down / scroll down"),
        "help should scroll to the last category:\n{text2}"
    );
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.modal.is_none());
    assert!(!app.should_quit);
}

#[test]
fn history_back_and_forward_restore_note_and_cursor() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let _ = render(&mut app, 120, 36);
    // Follow the "Linking notes" link from its paragraph and remember the cursor row.
    let row = app
        .rendered
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .position(|r| r.link_indices().len() == 1 && r.text().contains("Linking notes"))
        .unwrap();
    app.cursor_row = row;
    let saved_row = row;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    wait_for_note(&mut app, "Notes/Linking.md");

    // Back via backspace.
    key(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
    wait_for_note(&mut app, "Welcome.md");
    let _ = render(&mut app, 120, 36);
    assert_eq!(
        app.cursor_row, saved_row,
        "cursor restored on back navigation"
    );

    // Forward via alt+right.
    key(&mut app, KeyCode::Right, KeyModifiers::ALT);
    wait_for_note(&mut app, "Notes/Linking.md");
    key(&mut app, KeyCode::Left, KeyModifiers::ALT);
    wait_for_note(&mut app, "Welcome.md");
}

#[test]
fn attachment_preview() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    app.open_rel("Archive/old-notes.txt".into(), None, true);
    wait_until(&mut app, |a| matches!(a.preview, Preview::Other { .. }));
    let (lines_o, _, _) = render(&mut app, 120, 36);
    let text_o = frame_text(&lines_o);
    assert!(text_o.contains("No preview for this file"), "{text_o}");
    assert!(
        text_o.contains("Press ctrl+e to open it in your editor."),
        "{text_o}"
    );
}

fn wait_until(app: &mut App, cond: impl Fn(&App) -> bool) {
    let start = Instant::now();
    loop {
        app.pump();
        app.ensure_layout();
        if cond(app) {
            return;
        }
        if start.elapsed() > Duration::from_secs(5) {
            panic!(
                "timeout waiting for condition; preview_loading={}",
                matches!(app.preview, Preview::Loading { .. })
            );
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[test]
fn edit_outcome_from_preview() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    key(&mut app, KeyCode::Char('e'), KeyModifiers::CONTROL);
    match app.take_outcome() {
        Some(AppOutcome::Edit(p)) => assert!(p.ends_with("Welcome.md")),
        other => panic!("expected edit outcome, got {other:?}"),
    }
    // After returning from the editor, vault + note reload and the cursor is preserved.
    let _ = render(&mut app, 120, 36);
    app.after_editor(Ok(exit_status(0)));
    wait_for_note(&mut app, "Welcome.md");
    assert!(app.message.as_ref().unwrap().text.contains("Reloaded"));
}

fn exit_status(code: i32) -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(code << 8)
}

#[test]
fn remapped_keys_drive_hints_help_and_actions() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |cfg| {
        cfg.keys.insert("find".into(), vec!["f".into()]);
        cfg.keys.insert("help".into(), vec!["h".into()]);
        cfg.keys.insert("edit".into(), vec!["E".into()]);
        cfg.keys.insert("backlinks".into(), vec![]);
        cfg.keys.insert("outline".into(), vec!["ctrl+o".into()]);
    });
    let (lines, _, _) = render(&mut app, 120, 36);
    let status = &lines[35];
    assert!(
        status.contains("E edit"),
        "remapped edit hint missing: {status}"
    );
    assert!(
        status.contains("f find"),
        "remapped find hint missing: {status}"
    );
    assert!(
        status.contains("h help"),
        "remapped help hint missing: {status}"
    );
    assert!(
        !status.contains("backlinks"),
        "unbound action must not be hinted: {status}"
    );
    // Old bindings no longer trigger their actions.
    press(&mut app, '?');
    assert!(app.modal.is_none());
    press(&mut app, 'e');
    assert!(app.take_outcome().is_none());
    // New bindings work.
    press(&mut app, 'h');
    let (lines_h, _, _) = render(&mut app, 120, 36);
    let text_h = frame_text(&lines_h);
    assert!(text_h.contains("Help"), "{text_h}");
    // Navigation can straddle pages as movement bindings are added.
    key(&mut app, KeyCode::PageDown, KeyModifiers::NONE);
    let (middle, _, _) = render(&mut app, 120, 36);
    key(&mut app, KeyCode::Char('G'), KeyModifiers::SHIFT);
    let (lines_h2, _, _) = render(&mut app, 120, 36);
    let text_h2 = [text_h, frame_text(&middle), frame_text(&lines_h2)].join("\n");
    assert!(
        text_h2.contains("ctrl+o"),
        "custom binding must show in help: {text_h2}"
    );
    assert!(
        text_h2.contains("(unbound)"),
        "unbound action should be shown as unbound: {text_h2}"
    );
    assert!(text_h2.contains("Show backlinks"), "{text_h2}");
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut app, 'f');
    assert!(matches!(app.modal, Some(Modal::Finder(_))));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
    assert!(matches!(app.modal, Some(Modal::Picker(_))));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('E'), KeyModifiers::SHIFT);
    match app.take_outcome() {
        Some(AppOutcome::Edit(p)) => assert!(p.ends_with("Welcome.md")),
        other => panic!("expected edit outcome, got {other:?}"),
    }
}

#[test]
fn code_frame_fills_wrapped_rows_and_respects_theme() {
    for (border, icons, top, side, bottom, bg) in [
        (
            Borders::Rounded,
            Icons::Unicode,
            "╭─ rust",
            '│',
            "╰─",
            Color::Indexed(235),
        ),
        (
            Borders::Double,
            Icons::Unicode,
            "╔═ rust",
            '║',
            "╚═",
            Color::Indexed(235),
        ),
        (
            Borders::Plain,
            Icons::Ascii,
            "+- rust",
            '|',
            "+-",
            Color::Reset,
        ),
    ] {
        let mut app = make_app(&example_vault(), Some("Welcome"), |cfg| {
            cfg.ui.borders = border;
            cfg.ui.icons = icons;
            cfg.theme.colors = bg != Color::Reset;
        });
        render(&mut app, 60, 24);
        app.cursor_row = row_with(&app, "fn main()");
        app.scroll_row = app.cursor_row.saturating_sub(4);
        app.ensure_cursor_visible();
        let (lines, _, buf) = render(&mut app, 60, 24);
        let start = lines.iter().position(|s| s.contains(top)).unwrap();
        assert!(lines[start].contains("copy [y]"));
        let end = (start + 1..lines.len())
            .find(|&y| lines[y].contains(bottom))
            .unwrap();
        assert!(end > start + 5, "long code line should wrap");
        for y in start..=end {
            if y > start && y < end {
                assert_eq!(buf[(3, y as u16)].symbol(), side.to_string());
                assert!(lines[y].ends_with(side));
            }
            for x in 3..59 {
                assert_eq!(buf[(x, y as u16)].bg, bg, "cell {x},{y}: {}", lines[y]);
            }
        }
    }
}

#[test]
fn paragraph_jumps_skip_wrapped_lines_and_extend_selection() {
    let vault = temp_vault("paragraphs");
    std::fs::write(
        vault.join("Jump.md"),
        format!(
            "First {}\n\nSecond paragraph\n\nThird paragraph\n",
            "wrapped ".repeat(70)
        ),
    )
    .unwrap();
    let mut app = make_app(&vault, Some("Jump"), |_| {});
    render(&mut app, 44, 10);
    let second = row_with(&app, "Second paragraph");
    let third = row_with(&app, "Third paragraph");
    type_str(&mut app, "l}");
    assert_eq!((app.cursor_row, app.cursor_col), (second, 0));
    assert!(app.scroll_row > 0);
    key(&mut app, KeyCode::Char(']'), KeyModifiers::SHIFT);
    press(&mut app, '}');
    assert_eq!(app.cursor_row, third);
    key(&mut app, KeyCode::Char('['), KeyModifiers::SHIFT);
    assert_eq!(app.cursor_row, second);
    type_str(&mut app, "v}y");
    assert_eq!(
        app.take_outcome(),
        Some(AppOutcome::Copy("Second paragraph\n\nT".into()))
    );
    type_str(&mut app, "{{");
    assert_eq!((app.cursor_row, app.cursor_col), (0, 0));
    std::fs::remove_dir_all(vault).unwrap();
}

#[test]
fn word_and_line_motions_in_both_modes() {
    let vault = temp_vault("words");
    std::fs::write(vault.join("Words.md"), "foo.bar baz_qux\n\nnext\n").unwrap();
    let mut app = make_app(&vault, Some("Words"), |_| {});
    render(&mut app, 80, 24);
    for (c, col) in [
        ('e', 2),
        ('e', 3),
        ('e', 6),
        ('b', 4),
        ('b', 3),
        ('B', 0),
        ('E', 14),
    ] {
        press(&mut app, c);
        assert_eq!(app.cursor_col, col, "{c}");
        assert!(app.modal.is_none() && app.take_outcome().is_none());
    }
    press(&mut app, 'e');
    assert_eq!(
        (app.cursor_row, app.cursor_col),
        (row_with(&app, "next"), 3)
    );
    type_str(&mut app, "bb");
    assert_eq!((app.cursor_row, app.cursor_col), (0, 8));
    key(&mut app, KeyCode::Char('b'), KeyModifiers::SHIFT);
    assert_eq!(app.cursor_col, 0);
    press(&mut app, 'v');
    key(&mut app, KeyCode::Char('e'), KeyModifiers::SHIFT);
    press(&mut app, 'y');
    assert_eq!(
        app.take_outcome(),
        Some(AppOutcome::Copy("foo.bar baz_qux".into()))
    );
    type_str(&mut app, "EvBy");
    assert_eq!(
        app.take_outcome(),
        Some(AppOutcome::Copy("foo.bar baz_qux".into()))
    );
    std::fs::remove_dir_all(vault).unwrap();
}

#[test]
fn cursor_moves_by_grapheme_and_starts_visual_at_current_column() {
    let vault = temp_vault("cursor");
    std::fs::write(vault.join("Cursor.md"), "界e\u{301}xyz\n\nsecond line\n").unwrap();
    let mut app = make_app(&vault, Some("Cursor"), |cfg| cfg.ui.animations = false);
    let (lines, res, _) = render(&mut app, 80, 24);
    assert_eq!(res.cursor, Some((3, 2)));
    assert_eq!(lines[1].trim(), "─".repeat(76));
    type_str(&mut app, "hllh");
    assert_eq!(render(&mut app, 80, 24).1.cursor, Some((5, 2)));
    type_str(&mut app, "jk");
    assert_eq!(render(&mut app, 80, 24).1.cursor, Some((5, 2)));
    type_str(&mut app, "vly");
    assert_eq!(
        app.take_outcome(),
        Some(AppOutcome::Copy("e\u{301}x".into()))
    );
    press(&mut app, 'G');
    assert_eq!(render(&mut app, 80, 24).0[1].trim(), "━".repeat(76));
    assert!(!app.animating());
    press(&mut app, '?');
    assert!(render(&mut app, 80, 24).1.cursor.is_none());
    std::fs::remove_dir_all(vault).unwrap();
}

#[test]
fn visual_preview_selects_rendered_text_and_code_copies_source() {
    for (width, height) in [(120, 36), (80, 24), (60, 24), (44, 10)] {
        let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
        render(&mut app, width, height);
        app.cursor_row = row_with(&app, "shiori is a");
        app.ensure_cursor_visible();
        type_str(&mut app, "ve");
        let (lines, _, buf) = render(&mut app, width, height);
        assert!(lines.last().unwrap().contains("VISUAL"));
        let y = lines
            .iter()
            .position(|s| s.contains("shiori is a"))
            .unwrap();
        let x = lines[y]
            .split("shiori is a")
            .next()
            .unwrap()
            .chars()
            .count();
        assert!(buf[(x as u16, y as u16)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED));
        press(&mut app, 'y');
        assert_eq!(app.take_outcome(), Some(AppOutcome::Copy("shiori".into())));
        type_str(&mut app, "Vj");
        let (lines, _, _) = render(&mut app, width, height);
        assert!(lines.last().unwrap().contains("VISUAL LINE 2"));
        press(&mut app, 'y');
        let Some(AppOutcome::Copy(text)) = app.take_outcome() else {
            panic!()
        };
        assert_eq!(text.lines().count(), 2);
        assert!(text.starts_with("shiori is a keyboard-first reader"));
        type_str(&mut app, "vl");
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(!render(&mut app, width, height)
            .0
            .last()
            .unwrap()
            .contains("VISUAL"));
        app.cursor_row = row_with(&app, "fn main()");
        app.ensure_cursor_visible();
        let screen = frame_text(&render(&mut app, width, height).0);
        assert!(
            screen.contains("rust") && screen.contains("⧉ copy [y]"),
            "{screen}"
        );
        press(&mut app, 'y');
        let Some(AppOutcome::Copy(code)) = app.take_outcome() else {
            panic!()
        };
        assert!(code.starts_with("fn main() {\n    let vault"));
        assert_eq!(code.lines().count(), 4);
    }
}

#[test]
fn no_color_mode_strips_colors_but_keeps_non_color_cues() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |cfg| {
        cfg.theme.colors = false;
    });
    let (lines, _, buf) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    // Every cell in the frame must be free of colors (Reset fg/bg).
    for y in 0..36u16 {
        for x in 0..120u16 {
            let style = buf[(x, y)].style();
            assert!(
                matches!(style.fg, None | Some(Color::Reset)),
                "colored fg at {x},{y}: {:?}",
                style.fg
            );
            assert!(
                matches!(style.bg, None | Some(Color::Reset)),
                "colored bg at {x},{y}: {:?}",
                style.bg
            );
        }
    }
    // Non-color cues still communicate structure: glyphs, underline, bold, reverse.
    assert!(text.contains("▾ Tip Quick start"));
    assert!(text.contains("╭─ Properties"));
    let title_cell = (0..120u16)
        .map(|x| buf[(x, 0)].clone())
        .find(|c| c.symbol() == "W")
        .unwrap();
    let _ = title_cell;
    // Assessment: finder selection uses reverse video + bold.
    press(&mut app, '/');
    let (_, _, buf2) = render(&mut app, 120, 36);
    let reversed = (0..36u16).any(|y| {
        (0..120u16).any(|x| {
            let c = &buf2[(x, y)];
            c.style().add_modifier.contains(Modifier::REVERSED) && c.symbol() != " "
        })
    });
    assert!(
        reversed,
        "selected finder row must use reverse video in NO_COLOR mode"
    );
    // Focused title is underlined.
    let underlined = (0..36u16).any(|y| {
        (0..120u16).any(|x| {
            buf2[(x, y)]
                .style()
                .add_modifier
                .contains(Modifier::UNDERLINED)
                && buf2[(x, y)].symbol() == "F"
        })
    });
    assert!(underlined, "focused modal title should be underlined");
}

#[test]
fn ascii_mode_has_no_unicode_chrome_glyphs() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |cfg| {
        cfg.ui.icons = Icons::Ascii;
    });
    press(&mut app, '/');
    let (lines, _, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    for bad in [
        '╭', '╮', '╰', '╯', '─', '│', '▾', '▸', '•', '☑', '☐', '↪', '⋅', '›', '▍', '×', '✓', '✗',
        '…',
    ] {
        assert!(
            !text.contains(bad),
            "unicode glyph {bad:?} leaked into ascii mode:\n{text}"
        );
    }
    assert!(text.contains("Find notes"), "{text}");
    assert!(
        lines[35].contains(" | "),
        "ascii hint separator: {:?}",
        lines[35]
    );
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    let (lines2, _, _) = render(&mut app, 120, 36);
    let text2 = frame_text(&lines2);
    assert!(
        text2.contains("+- Properties -"),
        "ascii properties box:\n{text2}"
    );
    let rows: String = app
        .rendered
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .map(|r| r.text())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rows.contains("[image] diagram.png - 640x360"), "{rows}");
    assert!(
        !rows.contains('·') && !rows.contains('×'),
        "ascii image placeholder leaked unicode: {rows}"
    );
}

#[test]
fn borders_none_still_renders_titles_and_modals() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |cfg| {
        cfg.ui.borders = Borders::None;
    });
    let (lines, _, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(text.contains("Welcome"));
    assert!(text.contains("Properties · 7"), "{text}");
    assert!(!text.contains("╭"), "{text}");
    press(&mut app, '?');
    let (lines2, _, _) = render(&mut app, 120, 36);
    let text2 = frame_text(&lines2);
    assert!(text2.contains("Help"), "{text2}");
    assert!(
        text2.contains("Quit shiori"),
        "help body must render inside modal even with borders=none:\n{text2}"
    );
}

#[test]
fn empty_vault_state_and_finder_empty_state() {
    let dir = temp_vault("empty");
    let mut app = make_app(&dir, None, |_| {});
    let (lines, _, _) = render(&mut app, 100, 28);
    let text = frame_text(&lines);
    assert!(text.contains("Vault is empty"), "{text}");
    assert!(text.contains("Create a Markdown note"), "{text}");
    press(&mut app, '/');
    let (lines2, _, _) = render(&mut app, 100, 28);
    assert!(
        frame_text(&lines2).contains("No notes in vault"),
        "{}\n",
        lines2.join("\n")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn vault_with_only_other_files_shows_no_notes_state() {
    let dir = temp_vault("nonotes");
    std::fs::write(dir.join("data.bin"), "123").unwrap();
    let mut app = make_app(&dir, None, |_| {});
    let (lines, _, _) = render(&mut app, 100, 28);
    let text = frame_text(&lines);
    assert!(
        text.contains("No notes yet") || text.contains("Vault is empty"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn image_files_open_in_preview_and_escape_placements_are_produced() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (_, _, _) = render(&mut app, 120, 36);
    // Open the image via the finder-like direct call.
    app.open_rel("assets/avatar.png".into(), None, true);
    wait_for_note(&mut app, "assets/avatar.png");
    let (lines, res, _) = render(&mut app, 120, 36);
    let text = frame_text(&lines);
    assert!(
        text.contains("avatar.png"),
        "image title/path missing:\n{text}"
    );
    assert!(
        text.contains("[image] avatar.png · 96×96"),
        "placeholder missing:\n{text}"
    );
    assert!(
        res.placements.is_empty(),
        "no placements when protocol is None"
    );

    // Enable image protocol: layout produces placements with reserved rows once the
    // image rows are scrolled into view.
    let mut app2 = make_app(&example_vault(), Some("Welcome"), |_| {});
    app2.protocol = Protocol::Kitty;
    app2.set_view(120, 36);
    app2.layout_dirty = true;
    let _ = render(&mut app2, 120, 36);
    let img_idx = app2
        .rendered
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .position(|r| r.image.is_some())
        .expect("diagram image row");
    let slot = app2.rendered.as_ref().unwrap().rows[img_idx]
        .image
        .clone()
        .unwrap();
    assert!(slot.abs.ends_with("assets/diagram.png"));
    assert!(slot.rows <= 20 && slot.rows >= 1 && slot.cols > 0);
    app2.cursor_row = img_idx;
    app2.scroll_row = img_idx;
    app2.ensure_cursor_visible();
    let (_, res2, _) = render(&mut app2, 120, 36);
    assert!(
        !res2.placements.is_empty(),
        "kitty protocol should place the diagram image when visible"
    );
    let p = &res2.placements[0];
    assert!(p.abs.ends_with("assets/diagram.png"));
    assert_eq!(p.rect.height, slot.rows);
    assert_eq!(p.rect.width, slot.cols);
    // Image is only placed when fully visible; scrolling far down drops it.
    app2.cursor_row = app2.rendered.as_ref().unwrap().rows.len() - 1;
    app2.ensure_cursor_visible();
    let (_, res3, _) = render(&mut app2, 120, 36);
    assert!(
        res3.placements.is_empty(),
        "offscreen images must not be placed"
    );
    // Partially visible image slot shows a textual hint instead of a clipped image.
    app2.scroll_row = img_idx;
    app2.cursor_row = img_idx;
    // Force a tiny viewport where the slot cannot fully fit (rows > content height).
    let _ = render(&mut app2, 80, 8);
}

#[test]
fn footer_keeps_shortcuts_fixed_while_context_changes() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    for width in [44, 60, 80, 120] {
        render(&mut app, width, 24);
        let mut fixed = None;
        for (needle, hint) in [
            ("shiori is a", ""),
            ("Linking notes", "enter follow link"),
            ("fn main()", "y copy code"),
            ("▾ Tip Quick start", "enter collapse"),
            ("▸ Warning", "enter expand"),
        ] {
            app.cursor_row = row_with(&app, needle);
            app.ensure_cursor_visible();
            let (lines, _, _) = render(&mut app, width, 24);
            let status = &lines[23];
            assert!(!status.contains("backlinks"));
            if !hint.is_empty() {
                assert_eq!(
                    shiori_tui::util::display_width(status),
                    width as usize,
                    "{status}"
                );
            }
            let left = status
                .strip_suffix(hint)
                .unwrap_or_else(|| panic!("{status}"))
                .trim_end();
            assert!(
                left.starts_with("ctrl+e edit") && left.ends_with("? help"),
                "{status}"
            );
            assert_eq!(fixed.get_or_insert_with(|| left.to_owned()), left);
        }
    }
}

#[test]
fn scroll_keeps_cursor_visible_without_footer_percentage() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (_, _, _) = render(&mut app, 100, 24);
    let n = app.rendered.as_ref().unwrap().rows.len();
    assert!(n > 30, "example note should be long enough ({n})");
    key(&mut app, KeyCode::Char('G'), KeyModifiers::SHIFT);
    let view_h = app.preview_view_height();
    assert_eq!(app.cursor_row, n - 1);
    assert!(app.scroll_row > 0);
    let (lines, _, _) = render(&mut app, 100, 24);
    assert!(!lines[23].contains("Preview") && !lines[23].contains('%'));
    // Visible window must contain the cursor row.
    let visible_rows = n - app.scroll_row;
    assert!(
        visible_rows >= 1 && visible_rows <= view_h,
        "scroll={} n={} view_h={}",
        app.scroll_row,
        n,
        view_h
    );
    // Page up moves a screenful up and keeps cursor on screen.
    key(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
    assert!(app.cursor_row < n - 1);
    assert!(app.cursor_row >= app.scroll_row);
    let scrolled = app.scroll_row;
    press(&mut app, 'g');
    assert_eq!(app.cursor_row, 0);
    assert_eq!(app.scroll_row, 0);
    let _ = scrolled;
}

#[test]
fn narrow_60_frame_and_resize_relayout() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (lines, _, _) = render(&mut app, 60, 24);
    assert_eq!(app.rendered.as_ref().unwrap().content_width, 56);
    assert!(!lines[0].contains("Explorer"));
    let (lines2, _, _) = render(&mut app, 120, 36);
    assert!(!lines2[0].contains("Explorer"));
    assert_eq!(app.rendered.as_ref().unwrap().content_width, 76);
    assert_eq!(lines2[0].find("Welcome"), Some(22));
    assert_eq!(lines2[1].trim().chars().count(), 76);
    app.cfg.ui.reading_width = 64;
    assert_eq!(render(&mut app, 120, 36).1.cursor, Some((28, 2)));
    app.cfg.ui.reading_width = 0;
    assert_eq!(render(&mut app, 120, 36).1.cursor, Some((3, 2)));
    assert_eq!(app.rendered.as_ref().unwrap().content_width, 116);
    // Resize back to minimum size still renders content.
    let (lines3, _, _) = render(&mut app, 44, 10);
    assert!(
        frame_text(&lines3).contains("Welcome to shiori"),
        "{}",
        frame_text(&lines3)
    );
}

#[test]
fn refresh_reloads_vault_and_preserves_cursor() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    let (_, _, _) = render(&mut app, 120, 36);
    app.cursor_row = row_with(&app, "Lists and tasks");
    let saved = app.cursor_row;
    press(&mut app, 'R');
    assert!(app.indexing.is_some(), "refresh should show indexing state");
    wait_for_note(&mut app, "Welcome.md");
    let _ = render(&mut app, 120, 36);
    assert_eq!(app.cursor_row, saved, "cursor preserved across refresh");
    assert_eq!(app.current_rel.as_deref(), Some("Welcome.md"));
}

#[test]
fn external_link_emits_open_url_outcome() {
    let dir = temp_vault("url");
    std::fs::write(
        dir.join("Links.md"),
        "Visit [example](https://example.com/page) now.\n",
    )
    .unwrap();
    let mut app = make_app(&dir, Some("Links"), |_| {});
    let _ = render(&mut app, 100, 24);
    app.cursor_row = 0;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    match app.take_outcome() {
        Some(AppOutcome::OpenUrl(u)) => assert_eq!(u, "https://example.com/page"),
        other => panic!("expected OpenUrl, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn modal_focus_is_trapped_and_only_one_modal_at_a_time() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    // Opening finder from help is impossible: ? types into finder? In finder '?' goes into the query.
    press(&mut app, '?');
    assert!(matches!(app.modal, Some(Modal::Help(_))));
    press(&mut app, '/');
    assert!(
        matches!(app.modal, Some(Modal::Help(_))),
        "keys don't leak behind help"
    );
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.modal.is_none());
    // Picker: j/k navigate, Enter selects, Esc closes.
    press(&mut app, 't');
    assert!(matches!(app.modal, Some(Modal::Picker(_))));
    // 'j' works as Down via keymap because picker is not a text field.
    press(&mut app, 'j');
    if let Some(Modal::Picker(p)) = &app.modal {
        assert_eq!(p.selected, 1);
    } else {
        panic!("picker closed");
    }
    press(&mut app, 'q');
    assert!(app.modal.is_none());
    assert!(!app.should_quit, "q closes the modal instead of quitting");
}

#[test]
fn suspend_emits_outcome_and_resume_marks_dirty() {
    let mut app = make_app(&example_vault(), Some("Welcome"), |_| {});
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.take_outcome(), Some(AppOutcome::Suspend));
    let _ = render(&mut app, 120, 36);
    app.on_resume();
    let (lines, _, _) = render(&mut app, 120, 36);
    assert!(frame_text(&lines).contains("Welcome to shiori"));
}
