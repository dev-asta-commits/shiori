# Shiori

Read an Obsidian vault in the terminal. Shiori opens notes in a centered Markdown preview, follows wikilinks and backlinks, and hands the current file to your editor with **Ctrl+E**. It reads local files directly and leaves edits to your editor.

```text
   Welcome                                                            vault
   ────────────────────────────────────────────────────────────────────────
   ╭─ Properties ──────────────────── 7 ╮
   │ title    │ Welcome to shiori       │
   │ tags     │ guide, shiori           │
   │ status   │ evergreen               │
   │ priority │ 1                       │
   │ authors  │ Ada, Grace              │
   │ reviewed │ true                    │
   │ meta     │ area: demo, revision: 3 │
   ╰────────────────────────────────────╯

   Welcome to shiori

   shiori is a keyboard-first reader for your Obsidian vault. It renders
   notes in preview mode by default — press Ctrl+E to open the current file
   in $EDITOR whenever you want to change something.

   ▾ Tip Quick start
   │ Press / to search notes with the fuzzy finder. Type # first to search
   │ tags. Press ? to see every key binding.
ctrl+e edit ⋅ / find ⋅ v select ⋅ t outline ⋅ ? help          enter collapse
```

## Try it

From a checkout of this repository, open the [demo vault](examples/vault/Welcome.md) with either Cargo or Nix:

```sh
cargo run --locked -- examples/vault
# or
nix run .#shiori -- examples/vault
```

Press `p` to fold the properties, `/` to find **Linking**, then `Enter` to open it. `Backspace` returns to your previous position. Press `?` for help or `q` to quit.

## Install

Run one of these commands from the repository root:

| Method | Command |
| --- | --- |
| Rust (recent stable toolchain) | `cargo install --locked --path .` |
| Nix with flakes enabled | `nix profile add .#shiori` |

The [flake](flake.nix) exports `shiori` and `default` for `x86_64-linux` and `aarch64-linux`. With the flake available as an input named `shiori`, add `inputs.shiori.packages.${pkgs.stdenv.hostPlatform.system}.default` to `home.packages` or `environment.systemPackages`.

```sh
shiori ~/notes                       # open a vault
shiori --set-vault ~/notes           # remember it for future launches
shiori                               # open the saved vault
shiori --print --width 80 ~/notes/Welcome.md
```

An explicit path takes precedence over your saved vault. Without a saved path, `shiori` looks for `.obsidian` in the current directory. Use `shiori --help` for all flags.

## Reading and navigation

| Keys | Action |
| --- | --- |
| `/` or `Ctrl+P` | Find a note by title or path. Start with `#` to find tags. |
| `Ctrl+F` | Search note contents with a regular expression |
| `Enter` | Follow a link, choose between links, or toggle a fold |
| `p` | Toggle the YAML properties table |
| `t` · `o` · `Ctrl+B` | Open the outline, outgoing links, or backlinks |
| `Backspace` or `Alt+←` · `Alt+→` | Go back or forward in history |
| `h` `j` `k` `l` or arrows | Move the terminal cursor |
| `b` · `e` | Previous word start or next word end |
| `B` · `E` | Start or last nonblank character of a displayed line |
| `{` · `}` | Previous or next paragraph |
| `Ctrl+U` · `Ctrl+D` | Page up or down |
| `g` · `G` | Top or bottom |
| `v` · `V` · `y` | Select characters, select displayed lines, or copy |
| `Ctrl+E` | Edit the current file |
| `R` | Rescan the vault and reload the note |
| `Esc` · `?` · `q` | Cancel, show help, or quit |

### Search

`Ctrl+F` runs a case-insensitive search in the background. Try `TODO|FIXME`, `tag:^guide$`, or `alias:quick start`. Results show the first match per line, up to 500 results. Press `Enter` to open the note near the match. Markdown formatting can change where a source line appears in the preview.

Set `general.grep_properties = false` to exclude YAML tags and aliases from this search. Other properties and body text stay searchable. The `/` tag finder works independently.

### Select text and copy code

In Visual mode, move to extend the selection, press `o` to swap ends, then `y` to copy or `Esc` to cancel. Selections follow the displayed line breaks. Resizing clears the selection.

Fenced code blocks show their language and a copy shortcut. Press `y` anywhere inside a block outside Visual mode to copy the original code without the fences, preserving indentation and line breaks. Recognized languages get syntax highlighting.

Shiori uses `wl-copy` on Wayland, `xclip` on X11, or `pbcopy` on macOS. Over SSH or when a helper fails, it uses OSC 52 for up to 75,000 bytes. Your terminal must allow clipboard writes.

### Markdown and embeds

- Properties, nested callouts, tables, tasks, footnotes, tags and `==highlights==` render in the preview. `> [!tip]-` starts folded; `> [!tip]+` starts expanded.
- Follow `[[Note|label]]` and `[[Note#Heading]]`. Put `![[Note]]` or `![[Note#Heading]]` on its own line to embed content. Shiori stops recursive cycles.
- Local images such as `![[diagram.png|300]]` and `![Diagram](diagram.png)` use Kitty graphics or iTerm2 where supported. Other terminals show placeholders. Remote images are never downloaded.
- Math is displayed as text. Use `--print` for linear output without terminal control sequences, or `--ascii` for simpler interface glyphs.

## Configuration

`shiori --init-config` writes a commented template to `$XDG_CONFIG_HOME/shiori/config.toml` (usually `~/.config/shiori/config.toml`). It preserves existing files unless you pass `--force`. Use `--config PATH` to select another file.

```toml
[general]
vault = "~/notes"
grep_properties = true
max_embed_depth = 2
ignore = ["templates"]

[ui]
reading_width = 76     # 0 uses the full terminal width
animations = true
borders = "rounded"    # rounded, plain, double, none
show_properties = true
image_protocol = "auto" # auto, kitty, iterm, none

[theme]
colors = true
# accent = "#ff8080"

[keys]
edit = ["ctrl+e"]
find = ["/", "ctrl+p"]
grep = ["ctrl+f"]
```

`Ctrl+E` uses `general.editor`, then `$EDITOR`, then `$VISUAL`. For a graphical editor, use a command that waits, such as `editor = "code --wait"` under `[general]`. Shiori reloads the vault when the editor exits. Press `R` for changes made elsewhere.

### Live themes and Noctalia

Shiori reads `theme.toml` beside `config.toml` once a second. Use the color keys from `[theme]` without the section header. Explicit colors in `config.toml` take priority. `NO_COLOR` disables colors.

For Noctalia, save this sample as `~/.config/noctalia/templates/shiori.toml`:

```toml
accent = "{{colors.primary_fixed_dim.default.hex}}"
heading1 = "{{colors.primary_fixed_dim.default.hex}}"
text = "{{colors.on_surface.default.hex}}"
muted = "{{colors.on_surface_variant.default.hex}}"
border = "{{colors.outline.default.hex}}"
code_bg = "{{colors.surface_container.default.hex}}"
```

Register it in Noctalia's `config.toml`:

```toml
[theme.templates.user.noctalia-shiori]
input_path = "$XDG_CONFIG_HOME/noctalia/templates/shiori.toml"
output_path = "$XDG_CONFIG_HOME/shiori/theme.toml"
```

Run `noctalia msg config-reload` and `noctalia msg templates-apply`. Future palette changes apply while Shiori is open.

## Development

Use stable Rust with `rustfmt` and Python 3 for the pseudo-terminal tests.

```sh
cargo fmt --all -- --check
cargo test --locked
cargo build --release --locked
nix flake check       # optional: validate the flake
```

The [test suite](tests/) covers CLI behavior, rendered frames, keyboard navigation and terminal restoration. For rendering bugs, include your terminal, dimensions, and a small Markdown example with private content removed.

## License

[MIT](LICENSE)
