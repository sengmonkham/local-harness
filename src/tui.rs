use crate::agent::{self, Stats};
use crate::art;
use crate::ollama::{Cancel, Ollama, Sink};
use crate::tools::ConfirmReq;
use anyhow::Result;
use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::{Frame, Terminal};
use std::io::Stdout;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, UnboundedSender};
use unicode_width::UnicodeWidthChar;

const DIM: Color = Color::Rgb(120, 120, 130);
const YOU: Color = Color::Rgb(96, 200, 255);
const MODEL: Color = Color::Rgb(150, 230, 150);
const ART: Color = Color::Rgb(200, 120, 255);
const ERRC: Color = Color::Rgb(255, 110, 110);

enum UiMsg {
    Delta(String),
    Think(String),
    Progress {
        chars: usize,
        secs: f64,
    },
    Note(String),
    Ask(ConfirmReq),
    Done {
        stats: Stats,
    },
    Failed(String),
}

struct TuiSink {
    tx: UnboundedSender<UiMsg>,
}

impl Sink for TuiSink {
    fn delta(&self, text: &str) {
        let _ = self.tx.send(UiMsg::Delta(text.to_string()));
    }
    fn progress(&self, chars: usize, secs: f64) {
        let _ = self.tx.send(UiMsg::Progress { chars, secs });
    }
    fn note(&self, text: &str) {
        let _ = self.tx.send(UiMsg::Note(text.to_string()));
    }
    fn thinking(&self, text: &str) {
        let _ = self.tx.send(UiMsg::Think(text.to_string()));
    }
}

struct App {
    model: String,
    models: Vec<String>,
    root: PathBuf,
    yolo: bool,
    lines: Vec<Line<'static>>,
    answer: String,
    thinking: String,
    input: String,
    busy: bool,
    live_tps: Option<f64>,
    last_tps: Option<f64>,
    last_tokens: u64,
    last_prompt_tokens: u64,
    last_secs: Option<f64>,
    turn_start: Option<Instant>,
    ask: Option<ConfirmReq>,
    cancel: Option<Cancel>,
    stopping: bool,
    /// Index in `models` while the model picker is open.
    picker: Option<usize>,
    scroll: u16,
    quit: bool,
}

fn line(text: impl Into<String>, color: Color) -> Line<'static> {
    Line::from(Span::styled(text.into(), Style::default().fg(color)))
}

impl App {
    fn new(model: String, models: Vec<String>, root: PathBuf, yolo: bool) -> Self {
        let mut app = App {
            model,
            models,
            root,
            yolo,
            lines: Vec::new(),
            answer: String::new(),
            thinking: String::new(),
            input: String::new(),
            busy: false,
            live_tps: None,
            last_tps: None,
            last_tokens: 0,
            last_prompt_tokens: 0,
            last_secs: None,
            turn_start: None,
            ask: None,
            cancel: None,
            stopping: false,
            picker: None,
            scroll: 0,
            quit: false,
        };
        app.banner();
        app
    }

    fn banner(&mut self) {
        for l in art::ART.lines() {
            self.lines.push(line(l.to_string(), ART));
        }
        self.lines.push(Line::from(""));
        self.lines.push(Line::from(Span::styled(
            "localharness",
            Style::default().fg(ART).add_modifier(Modifier::BOLD),
        )));
        self.lines.push(line(
            "/help for commands  ·  /model to pick a model  ·  Esc to stop  ·  Ctrl+C to quit",
            DIM,
        ));
        self.lines.push(Line::from(""));
    }

    fn info(&mut self, text: impl Into<String>) {
        self.lines.push(line(text, DIM));
    }

    fn submit(&mut self, ui_tx: &UnboundedSender<UiMsg>, o: &Ollama) {
        let text = self.input.trim().to_string();
        self.input.clear();
        if text.is_empty() {
            return;
        }
        if text.starts_with('/') {
            self.command(&text, ui_tx, o);
            return;
        }
        self.start_turn(&text, &text, ui_tx, o);
    }

    /// Send a message to the model. `shown` is what the chat shows, `send` is what the model gets.
    fn start_turn(&mut self, shown: &str, send: &str, ui_tx: &UnboundedSender<UiMsg>, o: &Ollama) {
        if self.busy {
            self.info("(wait for the current answer)");
            return;
        }
        self.lines.push(Line::from(""));
        self.lines.push(Line::from(Span::styled(
            "you",
            Style::default().fg(YOU).add_modifier(Modifier::BOLD),
        )));
        for l in shown.lines() {
            self.lines.push(line(l.to_string(), Color::White));
        }
        self.lines.push(Line::from(Span::styled(
            self.model.clone(),
            Style::default().fg(MODEL).add_modifier(Modifier::BOLD),
        )));

        self.answer.clear();
        self.thinking.clear();
        self.turn_start = Some(Instant::now());
        self.busy = true;
        self.stopping = false;
        self.scroll = 0;
        self.live_tps = None;
        let cancel = Cancel::new();
        self.cancel = Some(cancel.clone());

        let model = self.model.clone();
        let prompt = send.to_string();
        let root = self.root.clone();
        let yolo = self.yolo;
        let o = o.clone();
        let tx = ui_tx.clone();
        let (ask_tx, mut ask_rx) = mpsc::unbounded_channel::<ConfirmReq>();

        // Forward confirmation questions from the tools to the UI.
        let tx2 = ui_tx.clone();
        tokio::spawn(async move {
            while let Some(req) = ask_rx.recv().await {
                if tx2.send(UiMsg::Ask(req)).is_err() {
                    break;
                }
            }
        });

        tokio::spawn(async move {
            let sink = Arc::new(TuiSink { tx: tx.clone() });
            let result = agent::turn(
                &o,
                &model,
                &prompt,
                &root,
                yolo,
                sink.as_ref(),
                Some(&ask_tx),
                Some(&cancel),
            )
            .await;
            let msg = match result {
                Ok(stats) => UiMsg::Done { stats },
                Err(e) => UiMsg::Failed(e.to_string()),
            };
            let _ = tx.send(msg);
        });
    }

    fn command(&mut self, cmd: &str, ui_tx: &UnboundedSender<UiMsg>, o: &Ollama) {
        let (head, rest) = match cmd.split_once(' ') {
            Some((h, r)) => (h, r.trim()),
            None => (cmd, ""),
        };
        match head {
            "/exit" | "/quit" | "/q" => self.quit = true,
            "/help" => {
                self.info("/model  pick a model from a list (or /model <n|name>)");
                self.info("/models  list local models");
                self.info("/skills  list installed skills");
                self.info("/skill <name>  load a skill for this session");
                self.info("/log  show the work log (the only memory the model has)");
                self.info("/clear  clear the log and the screen");
                self.info("/exit  quit  (or press Esc while the model runs to stop it)");
            }
            "/skills" => {
                let list = crate::skills::discover(&self.root);
                if list.is_empty() {
                    self.info("No skills. Add one: lh skills add <git-url>");
                }
                for s in list {
                    self.info(format!(
                        "{} - {}",
                        s.name,
                        crate::skills::short(&s.description)
                    ));
                }
            }
            "/skill" => {
                if rest.is_empty() {
                    self.info("/skill <name>   (see /skills)");
                } else {
                    match crate::skills::find(&self.root, rest) {
                        Some(sk) => match sk.body() {
                            Ok(body) => {
                                let shown = format!("/{} (skill loaded)", sk.name);
                                let send = format!(
                                    "Use the `{}` skill for the rest of this session. Follow its rules exactly. Put a TODO line about it in the log so you remember it next turn. Its text follows.\n\n{}",
                                    sk.name, body
                                );
                                self.start_turn(&shown, &send, ui_tx, o);
                            }
                            Err(e) => self.info(format!("error: {e}")),
                        },
                        None => self.info(format!("no skill named {rest}. Try /skills")),
                    }
                }
            }
            "/models" => {
                let models = self.models.clone();
                for (i, m) in models.iter().enumerate() {
                    let mark = if *m == self.model { "*" } else { " " };
                    self.info(format!("{mark} {:>2}. {m}", i + 1));
                }
            }
            "/log" => match crate::log::load(&self.root) {
                text if text.trim().is_empty() => self.info("(the log is empty)"),
                text => {
                    self.info(format!(
                        "{}  [about {} tokens]",
                        crate::log::log_path(&self.root).display(),
                        crate::log::estimate_tokens(&text)
                    ));
                    for l in text.trim().lines() {
                        self.lines.push(line(l.to_string(), Color::White));
                    }
                    self.scroll = 0;
                }
            },
            "/clear" => {
                match crate::log::clear(&self.root) {
                    Ok(()) => self.info("(log cleared)"),
                    Err(e) => self.info(format!("error: {e}")),
                }
                self.answer.clear();
                self.lines.clear();
                self.banner();
            }
            "/model" => {
                if rest.is_empty() {
                    if self.models.is_empty() {
                        self.info("no local models. Run `ollama pull qwen2.5-coder:7b`");
                    } else {
                        let cur = self
                            .models
                            .iter()
                            .position(|m| *m == self.model)
                            .unwrap_or(0);
                        self.picker = Some(cur);
                    }
                } else if let Ok(n) = rest.parse::<usize>() {
                    match self.models.get(n.saturating_sub(1)) {
                        Some(m) => {
                            self.model = m.clone();
                            crate::state::save_model(&self.model);
                            self.info(format!("model: {}", self.model));
                        }
                        None => self.info(format!("no model at index {n}")),
                    }
                } else {
                    self.model = rest.to_string();
                    crate::state::save_model(&self.model);
                    self.info(format!("model: {}", self.model));
                }
            }
            other => self.info(format!("unknown command {other}")),
        }
    }

    fn on_msg(&mut self, msg: UiMsg) {
        match msg {
            UiMsg::Delta(s) => {
                self.answer.push_str(&s);
                self.scroll = 0;
            }
            UiMsg::Think(s) => {
                self.thinking.push_str(&s);
                self.scroll = 0;
            }
            UiMsg::Progress { chars, secs } => {
                if secs > 0.3 {
                    // Rough estimate: about 4 characters per token.
                    self.live_tps = Some((chars as f64 / 4.0) / secs);
                }
            }
            UiMsg::Note(s) => {
                let color = if s.starts_with("[tool] ->") {
                    DIM
                } else {
                    Color::Rgb(180, 170, 120)
                };
                self.lines.push(line(s, color));
                self.scroll = 0;
            }
            UiMsg::Ask(req) => self.ask = Some(req),
            UiMsg::Done { stats } => {
                if !self.thinking.trim().is_empty() {
                    self.lines.push(line("thinking", DIM));
                    for l in std::mem::take(&mut self.thinking).lines() {
                        self.lines.push(Line::from(Span::styled(
                            l.to_string(),
                            Style::default().fg(DIM).add_modifier(Modifier::ITALIC),
                        )));
                    }
                    self.lines.push(Line::from(""));
                }
                self.thinking.clear();
                if !self.answer.trim().is_empty() {
                    for l in std::mem::take(&mut self.answer).lines() {
                        self.lines.push(line(l.to_string(), Color::White));
                    }
                }
                self.answer.clear();
                self.busy = false;
                self.stopping = false;
                self.cancel = None;
                self.live_tps = None;
                self.last_tps = stats.tokens_per_sec();
                self.last_tokens = stats.tokens;
                self.last_prompt_tokens = stats.prompt_tokens;
                self.last_secs = self
                    .turn_start
                    .take()
                    .map(|t| t.elapsed().as_secs_f64());
                self.lines.push(Line::from(""));
                self.scroll = 0;
            }
            UiMsg::Failed(e) => {
                self.answer.clear();
                self.thinking.clear();
                self.turn_start = None;
                self.last_secs = None;
                self.busy = false;
                self.stopping = false;
                self.cancel = None;
                self.live_tps = None;
                self.lines.push(line(format!("error: {e}"), ERRC));
                self.scroll = 0;
            }
        }
    }

    fn status(&self) -> (String, String) {
        let left = if self.picker.is_some() {
            "select a model  ·  ↑/↓ move  ·  Enter pick  ·  Esc cancel".to_string()
        } else if let Some(req) = &self.ask {
            format!("{} [y/N]", req.prompt)
        } else if self.busy {
            let secs = self
                .turn_start
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            if self.stopping {
                format!("stopping…  {secs:.1}s")
            } else {
                match self.live_tps {
                    Some(t) => format!("generating…  {secs:.1}s  ·  ~{t:.1} tok/s  ·  Esc to stop"),
                    None => format!("generating…  {secs:.1}s  ·  Esc to stop"),
                }
            }
        } else if self.last_secs.is_some() || self.last_tps.is_some() {
            let secs = self.last_secs.unwrap_or(0.0);
            let tps = self
                .last_tps
                .map(|t| format!("{t:.1} tok/s"))
                .unwrap_or_else(|| "–".to_string());
            format!(
                "{secs:.1}s  ·  {} gen + {} prompt tokens  ·  {tps}",
                self.last_tokens, self.last_prompt_tokens
            )
        } else {
            "no tokens yet".to_string()
        };
        (left, format!("model: {}", self.model))
    }

    fn render(&self, f: &mut Frame) {
        let chunks = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(3),
        ])
        .split(f.area());

        // Chat log.
        let mut src = self.lines.clone();
        if !self.thinking.is_empty() {
            src.push(line("thinking", DIM));
            for l in self.thinking.split('\n') {
                src.push(Line::from(Span::styled(
                    l.to_string(),
                    Style::default().fg(DIM).add_modifier(Modifier::ITALIC),
                )));
            }
        }
        if !self.answer.is_empty() {
            let mut first = true;
            for l in self.answer.split('\n') {
                let mut sp = Vec::new();
                if first {
                    sp.push(Span::styled("  ", Style::default()));
                    first = false;
                }
                sp.push(Span::styled(
                    l.to_string(),
                    Style::default().fg(Color::White),
                ));
                src.push(Line::from(sp));
            }
        }
        let width = chunks[0].width.max(1) as usize;
        let mut wrapped: Vec<Line<'static>> = Vec::new();
        for l in src {
            wrapped.extend(wrap_line(l, width));
        }
        let height = chunks[0].height as usize;
        let max_scroll = wrapped.len().saturating_sub(height);
        let scroll = max_scroll.saturating_sub(self.scroll as usize);
        f.render_widget(
            Paragraph::new(wrapped).scroll((scroll.min(u16::MAX as usize) as u16, 0)),
            chunks[0],
        );

        // Status line: tok/s on the left, model on the right.
        let (left, right) = self.status();
        let cols = Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(chunks[1]);
        let left_color = if self.ask.is_some() { ERRC } else { DIM };
        f.render_widget(
            Paragraph::new(Span::styled(left, Style::default().fg(left_color))),
            cols[0],
        );
        f.render_widget(
            Paragraph::new(Span::styled(
                right,
                Style::default().fg(MODEL).add_modifier(Modifier::BOLD),
            ))
            .alignment(ratatui::layout::Alignment::Right),
            cols[1],
        );

        // Input box.
        let title = if self.ask.is_some() {
            " answer y or n "
        } else {
            " message "
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if self.ask.is_some() { ERRC } else { DIM }))
            .title(Span::styled(title, Style::default().fg(DIM)));
        let inner = block.inner(chunks[2]);
        f.render_widget(block, chunks[2]);
        let shown = truncate_left(&self.input, inner.width.saturating_sub(2) as usize);
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("› ", Style::default().fg(YOU)),
                Span::styled(shown.1, Style::default().fg(Color::White)),
            ])),
            inner,
        );
        let cx = inner.x + 2 + shown.0 as u16;
        let cy = inner.y;
        f.set_cursor_position((cx.min(inner.x + inner.width.saturating_sub(1)), cy));

        // Model picker, drawn over the middle of the screen.
        if let Some(sel) = self.picker {
            let area = f.area();
            let h = (self.models.len() as u16 + 2)
                .min(area.height.saturating_sub(2))
                .max(3);
            let w = area.width.saturating_sub(4).min(64).max(20);
            let rect = Rect {
                x: area.x + (area.width.saturating_sub(w)) / 2,
                y: area.y + (area.height.saturating_sub(h)) / 2,
                width: w,
                height: h,
            };
            f.render_widget(Clear, rect);
            let rows = h.saturating_sub(2) as usize;
            let start = if self.models.len() > rows && rows > 0 {
                sel.saturating_sub(rows - 1)
            } else {
                0
            };
            let mut lines: Vec<Line<'static>> = Vec::new();
            for (i, m) in self.models.iter().enumerate().skip(start).take(rows) {
                let chosen = i == sel;
                let mark = if chosen { "›" } else { " " };
                let star = if *m == self.model { "*" } else { " " };
                let style = if chosen {
                    Style::default().fg(YOU).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::White)
                };
                lines.push(Line::from(Span::styled(
                    format!("{mark}{star} {:>2}. {m}", i + 1),
                    style,
                )));
            }
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(YOU))
                .title(Span::styled(" select model ", Style::default().fg(DIM)));
            f.render_widget(Paragraph::new(lines).block(block), rect);
        }
    }
}

/// Show the end of a long input line so the cursor stays visible.
fn truncate_left(s: &str, width: usize) -> (usize, String) {
    let w: usize = s.chars().map(|c| c.width().unwrap_or(0)).sum();
    if w <= width {
        return (w, s.to_string());
    }
    let mut out: Vec<char> = Vec::new();
    let mut taken = 0;
    for c in s.chars().rev() {
        let cw = c.width().unwrap_or(0);
        if taken + cw > width {
            break;
        }
        out.push(c);
        taken += cw;
    }
    out.reverse();
    (taken, out.into_iter().collect())
}

fn tokenize(s: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut buf = String::new();
    let mut in_space = false;
    for c in s.chars() {
        if c == ' ' {
            buf.push(c);
            in_space = true;
        } else {
            if in_space {
                v.push(std::mem::take(&mut buf));
                in_space = false;
            }
            buf.push(c);
        }
    }
    if !buf.is_empty() {
        v.push(buf);
    }
    v
}

fn width_of(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Word wrap that keeps the span styles.
fn wrap_line(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![line];
    }
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut cur: Vec<Span<'static>> = Vec::new();
    let mut cur_w = 0usize;

    macro_rules! flush {
        () => {{
            out.push(Line::from(std::mem::take(&mut cur)));
            cur_w = 0;
        }};
    }

    for span in line.spans {
        let style = span.style;
        let text = span.content.replace('\t', "    ");
        for mut tok in tokenize(&text) {
            if cur_w == 0 {
                tok = tok.trim_start().to_string();
                if tok.is_empty() {
                    continue;
                }
            }
            let tw = width_of(&tok);
            if cur_w > 0 && cur_w + tw > width {
                flush!();
            }
            let mut buf = String::new();
            for ch in tok.chars() {
                let cw = ch.width().unwrap_or(0);
                if cur_w > 0 && cur_w + cw > width {
                    if !buf.is_empty() {
                        cur.push(Span::styled(std::mem::take(&mut buf), style));
                    }
                    flush!();
                    if ch == ' ' {
                        continue;
                    }
                }
                buf.push(ch);
                cur_w += cw;
            }
            if !buf.is_empty() {
                cur.push(Span::styled(buf, style));
            }
        }
    }
    out.push(Line::from(cur));
    out
}

fn handle_key(app: &mut App, key: KeyEvent, ui_tx: &UnboundedSender<UiMsg>, o: &Ollama) {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        app.quit = true;
        return;
    }
    if let Some(sel) = app.picker {
        let n = app.models.len();
        match key.code {
            KeyCode::Up => {
                app.picker = Some(if sel == 0 { n.saturating_sub(1) } else { sel - 1 })
            }
            KeyCode::Down => app.picker = Some(if n == 0 { 0 } else { (sel + 1) % n }),
            KeyCode::Enter => {
                if let Some(m) = app.models.get(sel).cloned() {
                    app.model = m;
                    crate::state::save_model(&app.model);
                    let now = app.model.clone();
                    app.info(format!("model: {now}"));
                }
                app.picker = None;
            }
            KeyCode::Esc => app.picker = None,
            _ => {}
        }
        return;
    }
    if key.code == KeyCode::Esc && app.busy {
        if let Some(c) = &app.cancel {
            c.stop();
            app.stopping = true;
        }
        return;
    }
    // Answer a pending y/N question.
    if let Some(req) = app.ask.take() {
        let answer = match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => Some(true),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => Some(false),
            KeyCode::Enter => Some(false),
            _ => None,
        };
        match answer {
            Some(ok) => {
                let _ = req.reply.send(ok);
            }
            None => app.ask = Some(req),
        }
        return;
    }
    match key.code {
        KeyCode::Enter => app.submit(ui_tx, o),
        KeyCode::Backspace => {
            app.input.pop();
        }
        KeyCode::PageUp => app.scroll = app.scroll.saturating_add(8),
        KeyCode::PageDown => app.scroll = app.scroll.saturating_sub(8),
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => app.input.push(c),
        _ => {}
    }
}

pub async fn run(
    o: Ollama,
    models: Vec<String>,
    model: String,
    root: PathBuf,
    yolo: bool,
) -> Result<()> {
    let mut terminal = start()?;
    let res = event_loop(&mut terminal, o, models, model, root, yolo).await;
    stop(&mut terminal)?;
    res
}

fn start() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut out = std::io::stdout();
    execute!(out, EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(out))?;
    terminal.clear()?;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(std::io::stdout(), LeaveAlternateScreen);
        hook(info);
    }));
    Ok(terminal)
}

fn stop(terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    o: Ollama,
    models: Vec<String>,
    model: String,
    root: PathBuf,
    yolo: bool,
) -> Result<()> {
    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiMsg>();
    let mut app = App::new(model, models, root, yolo);
    let mut keys = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(50));

    loop {
        terminal.draw(|f| app.render(f))?;
        if app.quit {
            break;
        }
        tokio::select! {
            Some(Ok(ev)) = keys.next() => {
                if let Event::Key(key) = ev {
                    if key.kind != crossterm::event::KeyEventKind::Release {
                        handle_key(&mut app, key, &ui_tx, &o);
                    }
                }
            }
            Some(msg) = ui_rx.recv() => app.on_msg(msg),
            _ = tick.tick() => {}
        }
    }
    Ok(())
}
