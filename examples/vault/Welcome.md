---
title: Welcome to shiori
tags: [guide, shiori]
status: evergreen
priority: 1
authors:
  - Ada
  - Grace
reviewed: true
meta:
  area: demo
  revision: 3
---
# Welcome to shiori

shiori is a **keyboard-first reader** for your Obsidian vault. It renders notes in
*preview mode* by default — press `Ctrl+E` to open the current file in `$EDITOR`
whenever you want to change something.

> [!tip] Quick start
> Press `/` to search notes with the fuzzy finder. Type `#` first to search tags.
> Press `?` to see every key binding.

## Callouts at a glance

> [!note] Properties and folds
> Callouts can be folded. Put the cursor on a callout header and press `Enter`
> to collapse or expand it. Callouts marked with `-` start collapsed and `+`
> start expanded.

> [!warning]- This one starts collapsed
> Hidden details appear when you press `Enter` on the header above.

> [!example] Nested callouts
> Outer body text stays readable while folded.
> > [!question] Did you know?
> > You can toggle the inner callout independently with `Enter`.
> > Backlinks (`Ctrl+B`), the outline (`t`) and outgoing links (`o`) each open a picker.

> [!success] Done
> Everything is rendered with a single semantic theme you can override in your
> config file.

## Wikilinks, tags and embeds

Open [[Notes/Linking|Linking notes]] with `Enter`.

Jump straight to a heading: [[Notes/Linking#Backlinks in practice]]. An unresolved link such as
[[Notes/Missing page]] is underlined and flagged with `?`.

Tags work inline too: #guide #project/shiori #tui.

Embed another note inline:

![[Notes/Embed sandbox]]

And show images right in the preview (kitty / Ghostty / WezTerm / iTerm2):

![[assets/diagram.png|Diagram of the shiori pipeline|40x14]]

![shiori avatar](assets/avatar.png)

## Lists and tasks

- Preview mode is the default; editing is always one key away.
- Task lists keep their checkboxes:
- [x] Browse notes with `/` and `Enter`
- [ ] Move with `h j k l`, then press `v` to select text and `y` to copy
  - Nested items cycle through bullet styles
  - [ ] Nested task items are indented under their parent

1. First ordered step
2. Second ordered step
3. Third ordered step

## Tables

| Feature | Shortcut | Notes |
|:--------|:--------:|------:|
| Fuzzy finder | `/` or `Ctrl+P` | Start with `#` to search tags |
| Backlinks | `Ctrl+B` | Shows context snippets |
| Outline | `t` | Jump to any heading |
| Edit file | `Ctrl+E` | Uses `$EDITOR` / `$VISUAL` |

## Code and math

```rust
fn main() {
    let vault = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    println!("reading {vault}");
}
```

Inline math like $e^{i\pi} + 1 = 0$ stays inline, and display math gets its own block:

$$
\int_0^1 x^2 \, dx = \frac{1}{3}
$$

## Quotes, rules and footnotes

> The best note-taking system is the one you actually use.
> — Anonymous

---

Footnotes are supported too[^why]. Obsidian highlights like ==this phrase== are
styled as marks, and block ids are stripped from the end of paragraphs. ^welcome-block

[^why]: Because plain text outlives every app.
