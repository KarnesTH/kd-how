<!--suppress HtmlDeprecatedAttribute -->
<p align="center">
    <img src="assets/kd-how-logo.svg" alt="kd-how" width="320" />
</p>

<p align="center">
    <img src="https://img.shields.io/badge/version-0.1.0-b210f2" alt="Version 0.1.0" />
    <img src="https://img.shields.io/badge/Rust-2024-dea584?logo=rust&logoColor=white" alt="Rust 2024" />
    <img src="https://img.shields.io/badge/platform-Linux-8c869c?logo=linux&logoColor=white" alt="Platform: Linux" />
    <img src="https://img.shields.io/badge/languages-English_%7C_German-5e596e" alt="Languages: English | German" />
    <img src="https://img.shields.io/badge/license-MIT-5e596e" alt="License: MIT" />
</p>

`how` finds the Linux command for what you want to do. Describe the task in your own words, in English or German, and
pick from suggestions taken word for word from the man pages installed on your system. Nothing is made up: every command
line is built from a man page or one of your own examples, and commands that delete or overwrite data come with a
warning.

## Installation

```sh
curl -LsSf https://raw.githubusercontent.com/KarnesTH/kd-how/main/install.sh | sh
```

The script installs the release binary for Linux x86_64 or aarch64 to `~/.local/bin/how` after verifying its SHA-256
checksum. From source: `cargo install --path .`

`how` reads the man pages through `man`, so `man-db` and the man pages of your tools have to be installed. German pages
are used when present (`manpages-de` on Debian/Ubuntu, `man-pages-de` on Fedora).

## Usage

```sh
how                                  # interactive: ask, pick, learn
how dateien sortieren
how remove /tmp/old recursively      # paths and file names are put into the command
how -c tar exclude folders           # only entries of one command
how -n 8 sort files                  # number of suggestions
```

The first start reads all man pages once; later starts use the cache and only read again when man pages change
(`how --update` forces it).

Pick a suggestion and `how` remembers it for that question; after two picks it answers directly. **None of these** marks
the shown suggestions as wrong and offers the next ones.

### Own examples

```sh
how --add          # command, line, description, tags
how --list
how --remove 3
how --edit         # examples.txt in $VISUAL, $EDITOR or vi
```

Own examples are searched like man page entries and shown as they are.

### Options

| Option                 | Description                       |
|------------------------|-----------------------------------|
| `-n, --limit <n>`      | number of suggestions per choice  |
| `-c, --command <name>` | only entries of this command      |
| `-u, --update`         | read the man pages again          |
| `-a, --add`            | add an own example                |
| `-r, --remove <id>`    | remove an own example             |
| `-l, --list`           | list own examples                 |
| `-e, --edit`           | open `examples.txt` in the editor |
| `--forget`             | delete the learned choices        |
| `--color <mode>`       | `auto`, `always`, `never`         |
| `--lang <language>`    | `auto`, `en`, `de`                |

## Files

| Path                                  | Content                          |
|---------------------------------------|----------------------------------|
| `~/.config/kd-how/config`             | `limit`, `color`, `lang`         |
| `~/.local/share/kd-how/history.txt`   | learned choices (`how --forget`) |
| `~/.local/share/kd-how/examples.txt`  | own examples                     |
| `~/.local/share/kd-how/manual.*.json` | cached man pages                 |

`XDG_CONFIG_HOME` and `XDG_DATA_HOME` are respected. Everything stays on your machine; files are created with mode
`0600`.