# localharness (lh)

## Why I made this

Most agent harnesses do not work well with local models. They keep the full chat
history and send it again on every turn. A large context needs a lot of RAM.
Small models then slow down, lose the thread, or fail with out of memory errors.
Many of them also expect a big frontier model, so a 4B or 7B model gives poor
results.

So I made `lh`: a small agent harness in Rust that talks only to Ollama. It
does not keep a context window. The model writes its own work log, and the
harness sends only that log. This keeps memory use flat and small, so even a
small model on a laptop with limited RAM can work for many turns.

## The work log replaces the context window

`lh` keeps no chat history. Each turn sends only:

- the system prompt, with the work log inside it,
- your new request,
- the tool results of this turn.

The model must keep its own memory in the log. The harness tells it to write:

- `TODO:` what must be done,
- `DONE:` what is done.

When a task is finished, the model deletes its lines from the log. The tool to
do this is `update_log`. It is the first tool in the list, so small models see
it early.

Facts about the log:

- **File:** `.lh/log.md` in the project folder.
- **Size limit:** about 10k tokens by default. The harness removes the oldest
  lines when the file is too big. The limit is measured as characters / 4.
- **Change the limit:** set `LH_LOG_TOKENS`, for example `LH_LOG_TOKENS=3000`.
- **Safety net:** if a model does not update the log in a turn, the harness
  adds one line `TODO: <your request>`, so memory never stays empty.
- **See it:** type `/log` in the chat.
- **Erase it:** type `/clear`.

## Internet access

The agent can use the network:

- `web_search` finds pages for a query.
- `web_fetch` reads a page and returns its text.

## Browser control and scraping

The agent can drive your local Chrome browser. It starts Chrome with its own
profile in `~/.localharness/chrome`, so your normal browser data is not touched.
It speaks to Chrome through the DevTools protocol on port 9222.

The browser tools:

| Tool | What it does |
| --- | --- |
| `browser_open` | Open a URL and return the page text and its controls. |
| `browser_snapshot` | Read the current page again. |
| `browser_click` | Click a link, button or field. |
| `browser_type` | Type into a field. It can submit the form. |
| `browser_eval` | Run JavaScript in the page and get JSON back. |
| `browser_close` | Close the tab that `lh` uses. |

You can find form fields and buttons in two ways: by the number from the
snapshot, or by a CSS selector such as `input[name=email]`.

Typical uses: fill a job application, click through a site, or scrape a list
with `browser_eval`.

## Model memory

`lh` remembers the model you used last. It saves the name in
`~/.localharness/model`. When you start `lh` again, it picks that model if it is
still in `ollama list`. You can still choose another model with `-m` or
`/model`.

## Install

You need Rust and [Ollama](https://ollama.com) with at least one small model.

```bash
git clone <this repo>
cd harness
cargo build --release
ollama pull qwen2.5-coder:7b
```

## Use

```bash
lh                              # start the TUI
lh -m qwen2.5-coder:7b          # start the TUI with a model
lh "list the files here"        # one request, then exit
lh -m qwen2.5-coder:7b -y "..."  # no questions for sensitive commands
```

Options:

- `-y`, `--yolo` — do not ask before sensitive commands.
- `--plain` — no TUI, plain text chat.
- `-C <dir>` — set the project folder.
- `-m <model>` — use this model.
- `-h`, `--help` — show help.

Commands in the chat: `/model`, `/models`, `/log`, `/clear`, `/skills`,
`/skill <name>`, `/help`, `/exit`.

Keys in the TUI: `Enter` send, `Esc` stop the model, `PageUp` / `PageDown`
scroll, `Ctrl+C` quit.

## Environment variables

| Name | Default | Meaning |
| --- | --- | --- |
| `OLLAMA_HOST` | `http://127.0.0.1:11434` | Where Ollama runs. |
| `LH_NUM_CTX` | none | Context size. By default `lh` sends none, so Ollama uses the model value. |
| `LH_LOG_TOKENS` | `10000` | Log size limit. |
| `LH_CHROME` | finds Chrome itself | Path to the Chrome program. |

## License

MIT. See [LICENSE](LICENSE).
