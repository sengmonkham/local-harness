# localharness

> A lightweight, fast, and feature‑rich coding harness that talks to Ollama, complete with a sleek TUI, intelligent toolset, and a plugin system.  

> **Why localharness?**  
> Most coding harnesses are built for large, remote models. On my M1 MacBook Air (8 GB RAM), the DeepSeek harness takes ~2 min to load a model and answer. Claude Code does the same. I wanted something small, quick, and local, so I built this: one tiny binary that talks to Ollama, starts in ~1 s, and gives you files, commands, web search, and more—all with a clean TUI.

---

## 📋 Table of Contents

1. [What you get](#what-you-get)  
2. [Install](#install)  
3. [Use](#use)  
4. [TUI & Keys](#tui--keys)  
5. [Skills (plugins)](#skills-plugins)  
6. [How it works](#how-it-works)  
7. [Settings](#settings)  
8. [Benchmarks](#benchmarks)  
9. [Contributing](#contributing)  
10. [License](#license)

---

## What you get <a name="what-you-get"></a>

| Feature | Description |
|---------|-------------|
| **TUI** | Three‑headed dragon on top, chat in the middle, input box at the bottom. |
| **Status line** | Tokens / sec on the left, model name on the right. |
| **Models** | Directly read from `ollama list`. |
| **Tools** | Read & edit files, search code, run commands, search the web, fetch web pages. |
| **Plain mode** | Text‑only chat when you don’t need the TUI. |

---

## Install <a name="install"></a>

```bash
# Install the localharness binary
cargo install --path . --force
```

The binary will be placed in `~/.cargo/bin/lh`.

> **Tip**: If you’re on macOS, you can also use `brew` to install `ollama` if you don’t have it yet:  
> ```bash
> brew install ollama
> ```

---

## Use <a name="use"></a>

| Command | What it does |
|---------|--------------|
| `lh` | Start the TUI, picks a coder model from `ollama list`. |
| `lh models` | Show local models. |
| `lh "fix the build"` | One‑shot request. |
| `lh -m qwen2.5-coder:7b "add tests to src/lib.rs"` | Use a specific model and prompt. |
| `lh -C ~/code/other` | Use another project folder. |
| `lh -y "..."` | Do not ask before file writes and commands. |
| `lh --plain` | No TUI, plain text chat. |

### TUI keys <a name="tui--keys"></a>

| Key | Action |
|-----|--------|
| **Enter** | Send the message |
| **PageUp / PageDown** | Scroll the chat |
| **Ctrl+C** | Quit |
| **y / n** | Answer a “run this command?” question |

### Chat commands <a name="chat-commands"></a>

| Prefix | Action |
|--------|--------|
| `/model <n\|name>` | Select a model |
| `/models` | List models |
| `/skills` | List skills |
| `/skill <name>` | Load a skill |
| `/clear` | Clear chat |
| `/help` | Show help |
| `/exit` | Exit the TUI |

---

## Skills (plugins) <a name="skills-plugins"></a>

`lh` reads Claude Code skills. A skill is a folder with a `SKILL.md` file. The file starts with front‑matter that has a `name` and a `description`. The rest of the file holds the rules.

```bash
# Install a skill from a git repo
lh skills add https://github.com/ayghri/i-have-adhd

# Install a skill from a local folder
lh skills add ~/my-skills

# List installed skills
lh skills list

# Remove a skill
lh skills remove i-have-adhd
```

New skills go to `~/.localharness/skills`. `lh` also reads `.lh/skills`, `.claude/skills` in the project folder, and `~/.claude/skills`. So skills you already have for Claude Code show up in `lh` too.

### How the model gets a skill

1. The skill name and description go into the system prompt.  
2. When a skill fits, the model calls the `use_skill` tool and gets the full text.  
3. The rules stay in scope for the rest of the session.

You can load a skill yourself with `/skill i-have-adhd`, or just ask: *“use the i-have-adhd skill”*.

---

## How it works <a name="how-it-works"></a>

1. `lh` starts the Ollama server if it is not running.  
2. It loads the model list from `ollama list`.  
3. Each turn sends the chat plus the tool list to `/api/chat` and streams the reply into the TUI.  
4. When the model asks for a tool, `lh` runs it and sends the result back. The loop stops after 16 rounds.  
5. Ollama reports the token count and the generation time. `lh` shows the real tokens per second when the answer ends, and a rough estimate while it streams.

### Tools <a name="tools"></a>

| Tool | What it does |
|------|--------------|
| `list_dir` | List a folder |
| `read_file` | Read a file with line numbers (offset and limit) |
| `write_file` | Create or replace a file |
| `edit_file` | Replace one exact text block in a file |
| `search_files` | Search file contents with `rg` |
| `run_command` | Run a shell command in the project root (120 s timeout) |
| `use_skill` | Load a skill’s rules (see Skills above) |
| `web_search` | Search the web with DuckDuckGo Lite |
| `web_fetch` | Download a page and turn it into plain text |

File writes, edits, and commands ask for `y` first. Use `-y` to skip the questions.

Some models send tool calls as JSON text instead of real tool calls. `lh` reads both forms.

---

## Settings <a name="settings"></a>

| Env var | Default | Description |
|---------|---------|-------------|
| `OLLAMA_HOST` | `http://127.0.0.1:11434` | Ollama API endpoint |
| `LH_NUM_CTX` | `8192` | Context size |

---

## Benchmarks <a name="benchmarks"></a>

| Harness | Load time | Answer time (simple question) |
|---------|-----------|--------------------------------|
| DeepSeek | ~2 min | — |
| Claude Code | ~2 min | — |
| Ollama app | ~5 s | — |
| **localharness** | ~1 s | 20–60 s (question: “fix the build”) |

---

## Contributing <a name="contributing"></a>

### Code style

- Use `cargo fmt` to format your code.  
- Run `cargo clippy` to check for clippy warnings.  
- Test locally with `cargo run --bin localharness`.

### Project structure

```
src/
  lib.rs      # Main library
  bin/
    lh.rs     # Binary entry point
  skills/
    i-have-adhd/SKILL.md
```

### Testing

- Add a new skill by creating a folder with a `SKILL.md` file.  
- Test the skill locally by running `lh skills add ~/my-skills`.

---

## License <a name="license"></a>

This project is licensed under the MIT license. See `LICENSE` for details.

---

<div align="center">
  <img src="https://github.com/ayghri/localharness/raw/main/screenshot.png" alt="localharness TUI screenshot">
</div>
