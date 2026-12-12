# localharness

I hate that most coding harnesses are not made for local models. On my M1 MacBook Air with 8 GB of RAM, the DeepSeek harness takes 2 minutes to load the model and answer. Claude Code does the same. So I built this harness: one small binary that talks to Ollama, starts fast, and gives the model tools for files, commands, and the web.

The command is `lh`.

## What you get

- A TUI with the three-headed dragon on top, the chat in the middle, and an input box at the bottom.
- A status line above the box: tokens per second on the left, the model name on the right.
- Models read straight from `ollama list`.
- Tools: read and edit files, search code, run commands, search the web, fetch web pages.
- A plain mode when you do not want the TUI.

## Install

```bash
cargo install --path . --force
```

The binary goes to `~/.cargo/bin/lh`.

## Use

```bash
lh                       # start the TUI, picks a coder model from `ollama list`
lh models                # show local models
lh "fix the build"       # one-shot request
lh -m qwen2.5-coder:7b "add tests to src/lib.rs"
lh -C ~/code/other       # use another project folder
lh -y "..."              # do not ask before file writes and commands
lh --plain               # no TUI, plain text chat
```

TUI keys:

| Key | Does |
| --- | --- |
| Enter | send the message |
| PageUp / PageDown | scroll the chat |
| Ctrl+C | quit |
| y / n | answer a "run this command?" question |

Chat commands: `/model <n|name>`, `/models`, `/skills`, `/skill <name>`, `/clear`, `/help`, `/exit`.

## Skills (plugins)

`lh` reads Claude Code skills. A skill is a folder with a `SKILL.md` file. The file starts with frontmatter that has a `name` and a `description`. The rest of the file holds the rules.

```bash
lh skills add https://github.com/ayghri/i-have-adhd   # install from git
lh skills add ~/my-skills                             # install from a folder
lh skills list                                        # show what is installed
lh skills remove i-have-adhd                          # delete one
```

New skills go to `~/.localharness/skills`. `lh` also reads `.lh/skills`, `.claude/skills` in the project folder, and `~/.claude/skills`. So skills you already have for Claude Code show up in `lh` too.

How the model gets a skill:

1. The skill names and descriptions go into the system prompt.
2. When a skill fits, the model calls the `use_skill` tool and gets the full text.
3. The rules stay on for the rest of the session.

You can load a skill yourself with `/skill i-have-adhd`, or just ask: "use the i-have-adhd skill".

## How it works

1. `lh` starts the Ollama server if it is not running.
2. It loads the model list from `ollama list`.
3. Each turn sends the chat plus the tool list to `/api/chat` and streams the reply into the TUI.
4. When the model asks for a tool, `lh` runs it and sends the result back. The loop stops after 16 rounds.
5. Ollama reports the token count and the generation time. `lh` shows the real tokens per second when the answer ends, and a rough estimate while it streams.

Tools:

| Tool | What it does |
| --- | --- |
| `list_dir` | list a folder |
| `read_file` | read a file with line numbers (offset and limit) |
| `write_file` | create or replace a file |
| `edit_file` | replace one exact text block in a file |
| `search_files` | search file contents with `rg` |
| `run_command` | run a shell command in the project root (120 s timeout) |
| `use_skill` | load a skill's rules (see Skills below) |
| `web_search` | search the web with DuckDuckGo Lite |
| `web_fetch` | download a page and turn it into plain text |

File writes, edits, and commands ask for `y` first. Use `-y` to skip the questions.

Some models send tool calls as JSON text instead of real tool calls. `lh` reads both forms.

## Settings

- `OLLAMA_HOST` – default `http://127.0.0.1:11434`
- `LH_NUM_CTX` – context size, default `8192`

## Speed

The release build uses LTO, one codegen unit, and stripped symbols. The binary is about 3 MB and starts in a few milliseconds. The model load time is Ollama's job; the harness adds no waiting of its own.
