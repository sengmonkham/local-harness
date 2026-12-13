mod agent;
mod art;
mod browser;
mod log;
mod ollama;
mod state;
mod skills;
mod tools;
mod tui;
mod web;

use anyhow::{anyhow, Result};
use ollama::{Ollama, PlainSink};
use std::io::{BufRead, IsTerminal, Write};
use std::time::Instant;

pub fn system_prompt(root: &std::path::Path) -> String {
    let mut prompt = format!(
        "You are LocalHarness, a fast coding agent that runs fully on the user's machine.\n\
Working directory: {}\n\
You can use tools to look at files, change files, run commands and browse the web. \
Make one small step at a time and check the result before the next step.\n\
Rules:\n\
- Read a file before you edit it. Use exact text for edit_file.\n\
- Use search_files to find code, then read only the lines you need.\n\
- Use web_search or web_fetch when you need current information, and tell the user the source URL.\n\
- Keep answers short. Show code you changed. Do not invent file contents.\n\
- If a tool fails, fix the cause. Do not repeat the same failing call.\n\
- You have no chat history. The work log is your only memory. Keep it current with update_log.\n\
- For a web page that needs a click or a form, use browser_open, then browser_snapshot. \
Use the control ids from the snapshot for browser_click and browser_type, and read the \
page again after each step. Use browser_eval to scrape data.",
        root.display()
    );
    prompt.push_str(&log::section(root));
    prompt.push_str(&skills::system_section(root));
    prompt
}

fn help() {
    println!(
        "localharness (lh) - fast local agent for Ollama models

USAGE:
  lh                    start the TUI (picks a model from `ollama list`)
  lh -m <model>         start the TUI with a model
  lh \"<prompt>\"         one-shot request, then exit
  lh -m <model> \"<p>\"   one-shot with a model
  lh models             list local models
  lh skills add <src>   install skills from a git URL or folder
  lh skills list        show installed skills
  lh skills remove <n>  delete an installed skill
  lh -C <dir>           set the project root (default: current dir)

OPTIONS:
  -y, --yolo            do not ask before sensitive commands
      --plain           no TUI, plain text chat
  -h, --help            show this help

TUI KEYS:
  Enter send    Esc stop the model    PageUp/PageDown scroll    Ctrl+C quit
  /model <n|name>  /models  /skills  /skill <name>  /clear  /help  /exit

ENV:
  OLLAMA_HOST      default http://127.0.0.1:11434
  LH_NUM_CTX       context size; by default lh sends none and uses the model value
  LH_LOG_TOKENS    max log size in tokens, default 10000

MEMORY:
  lh keeps no context window. It sends only the system prompt, the work log
  (.lh/log.md) and your new request. The model updates the log with update_log.
  The last model you used is saved in ~/.localharness/model and used again.

BROWSER:
  lh runs Chrome with its own profile in ~/.localharness/chrome and controls it:
  browser_open, browser_snapshot, browser_click, browser_type, browser_eval.
  Set LH_CHROME to the Chrome program path if lh cannot find it."
    );
}

struct Args {
    model: Option<String>,
    prompt: Option<String>,
    list: bool,
    yolo: bool,
    plain: bool,
    root: std::path::PathBuf,
    help: bool,
}

fn parse_args() -> Result<Args> {
    let mut a = Args {
        model: None,
        prompt: None,
        list: false,
        yolo: false,
        plain: false,
        root: std::env::current_dir()?,
        help: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => a.help = true,
            "-y" | "--yolo" | "--yes" => a.yolo = true,
            "--plain" => a.plain = true,
            "-l" | "--list" | "models" => a.list = true,
            "-m" | "--model" => {
                a.model = Some(it.next().ok_or_else(|| anyhow!("-m needs a model name"))?)
            }
            "-C" | "--dir" => {
                let d = it.next().ok_or_else(|| anyhow!("-C needs a directory"))?;
                a.root = std::fs::canonicalize(&d).unwrap_or_else(|_| std::path::PathBuf::from(d));
            }
            s if s.starts_with('-') => return Err(anyhow!("unknown option {s}")),
            s => {
                a.prompt = Some(match a.prompt.take() {
                    Some(p) => format!("{p} {s}"),
                    None => s.to_string(),
                })
            }
        }
    }
    Ok(a)
}

fn show_models(models: &[String], current: &str) {
    println!("Local models from `ollama list`:");
    for (i, m) in models.iter().enumerate() {
        let mark = if m == current { "*" } else { " " };
        println!("  {mark} {:>2}. {m}", i + 1);
    }
}

fn pick_default(models: &[String]) -> Option<String> {
    if models.is_empty() {
        return None;
    }
    let first_coder = models.iter().find(|m| m.contains("coder"));
    Some(first_coder.cloned().unwrap_or_else(|| models[0].clone()))
}

async fn one_shot(
    o: &Ollama,
    model: &str,
    prompt: &str,
    root: &std::path::Path,
    yolo: bool,
) -> Result<()> {
    let sink = PlainSink::default();
    let start = Instant::now();
    let stats = agent::turn(o, model, prompt, root, yolo, &sink, None, None).await?;
    println!();
    print_stats(&stats, start.elapsed().as_secs_f64());
    Ok(())
}

fn print_stats(stats: &agent::Stats, secs: f64) {
    let tps = match stats.tokens_per_sec() {
        Some(t) => format!(" at {t:.1} tok/s"),
        None => String::new(),
    };
    println!(
        "\x1b[2m{:.1}s · {} gen + {} prompt tokens{}\x1b[0m",
        secs, stats.tokens, stats.prompt_tokens, tps
    );
}

fn read_line(prompt: &str) -> Option<String> {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_string()),
    }
}

async fn plain_chat(
    o: &Ollama,
    model: String,
    models: Vec<String>,
    root: &std::path::Path,
    yolo: bool,
) -> Result<()> {
    let mut model = model;
    let sink = PlainSink::default();
    println!("localharness  model: {model}  dir: {}", root.display());
    println!("Type /help for commands, /exit to quit.\n");
    while let Some(line) = read_line("you> ") {
        if line.is_empty() {
            continue;
        }
        if line.starts_with('/') {
            let (cmd, rest) = match line.split_once(' ') {
                Some((c, r)) => (c, r.trim()),
                None => (line.as_str(), ""),
            };
            match cmd {
                "/exit" | "/quit" | "/q" => break,
                "/models" => show_models(&models, &model),
                "/clear" => match log::clear(root) {
                    Ok(()) => println!("(log cleared)"),
                    Err(e) => println!("error: {e}"),
                },
                "/log" => {
                    let text = log::load(root);
                    if text.trim().is_empty() {
                        println!("(the log is empty)");
                    } else {
                        println!("{}  [about {} tokens]", log::log_path(root).display(), log::estimate_tokens(&text));
                        println!("{}", text.trim());
                    }
                }
                "/model" => {
                    if rest.is_empty() {
                        println!("model: {model}");
                    } else if let Ok(n) = rest.parse::<usize>() {
                        match models.get(n.saturating_sub(1)) {
                            Some(m) => {
                                model = m.clone();
                                state::save_model(&model);
                                println!("model: {model}");
                            }
                            None => println!("no model at index {n}"),
                        }
                    } else {
                        model = rest.to_string();
                        state::save_model(&model);
                        println!("model: {model}");
                    }
                }
                "/skills" => {
                    let list = skills::discover(root);
                    if list.is_empty() {
                        println!("No skills. Add one: lh skills add https://github.com/ayghri/i-have-adhd");
                    }
                    for s in list {
                        println!("  {} - {}", s.name, skills::short(&s.description));
                    }
                }
                "/skill" => match skills::find(root, rest) {
                    Some(sk) => match sk.body() {
                        Ok(body) => {
                            let prompt = format!(
                                    "Use the `{}` skill for the rest of this session. Follow its rules exactly. Put a TODO line about it in the log so you remember it next turn. Its text follows.\n\n{}",
                                    sk.name, body
                                );
                            if let Err(e) = agent::turn(
                                o,
                                &model,
                                &prompt,
                                root,
                                yolo,
                                &sink,
                                None,
                                None,
                            )
                            .await
                            {
                                eprintln!("\nerror: {e}");
                            }
                            println!();
                        }
                        Err(e) => println!("error: {e}"),
                    },
                    None => println!("no skill named {rest}. Try /skills"),
                },
                "/help" => {
                    println!("/model <n|name>  /models  /skills  /skill <name>  /log  /clear  /exit")
                }
                other => println!("unknown command {other}"),
            }
            continue;
        }
        let start = Instant::now();
        match agent::turn(o, &model, &line, root, yolo, &sink, None, None).await {
            Ok(stats) => {
                println!();
                print_stats(&stats, start.elapsed().as_secs_f64());
            }
            Err(e) => {
                eprintln!("\nerror: {e}");
            }
        }
    }
    Ok(())
}

async fn skills_cli(args: &[String]) -> Result<()> {
    let root = std::env::current_dir()?;
    match args.first().map(|s| s.as_str()) {
        Some("add") => {
            let src = args
                .get(1)
                .ok_or_else(|| anyhow!("usage: lh skills add <git-url | folder>"))?;
            println!("Installing skills from {src} ...");
            let names = skills::install(src)?;
            for n in &names {
                println!("  installed {n}");
            }
            println!(
                "{} skill(s) in {}",
                names.len(),
                skills::install_dir().display()
            );
        }
        Some("remove") | Some("rm") => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow!("usage: lh skills remove <name>"))?;
            if skills::remove(name)? {
                println!("removed {name}");
            } else {
                println!("no installed skill named {name}");
            }
        }
        Some("list") | None => {
            let list = skills::discover(&root);
            if list.is_empty() {
                println!("No skills. Add one: lh skills add https://github.com/ayghri/i-have-adhd");
            }
            for s in list {
                println!(
                    "  {}\n    {}\n    {}",
                    s.name,
                    skills::short(&s.description),
                    s.path.display()
                );
            }
        }
        Some(other) => {
            println!(
                "unknown skills command {other}\n\n  lh skills add <git-url | folder>\n  lh skills list\n  lh skills remove <name>"
            );
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(|s| s.as_str()) == Some("skills") {
        return skills_cli(&argv[2..]).await;
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}\n");
            help();
            std::process::exit(2);
        }
    };
    if args.help {
        help();
        return Ok(());
    }

    let o = Ollama::new();
    let models = o.models().await.unwrap_or_default();

    if args.list {
        if models.is_empty() {
            println!("No local models. Add one with: ollama pull qwen2.5-coder:7b");
        } else {
            show_models(&models, "");
        }
        return Ok(());
    }

    // Start with the model from the last run, if it still exists.
    let last = state::last_model().filter(|m| models.iter().any(|x| x == m));
    let model = match args.model.clone().or(last).or_else(|| pick_default(&models)) {
        Some(m) => m,
        None => {
            return Err(anyhow!(
                "no model found. Add one with `ollama pull qwen2.5-coder:7b`"
            ))
        }
    };
    state::save_model(&model);

    o.ensure_running().await?;
    let root = args.root.clone();

    if let Some(prompt) = args.prompt.clone() {
        return one_shot(&o, &model, &prompt, &root, args.yolo).await;
    }

    let tty = std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
    if tty && !args.plain {
        tui::run(o, models, model, root, args.yolo).await
    } else {
        plain_chat(&o, model, models, &root, args.yolo).await
    }
}
