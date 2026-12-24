//! `gecis --tui`: the connection, the edge and the link's latency on one screen. Colours are the terminal's own.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Sparkline};

use crate::compositor::Edge;
use crate::phone::Phone;

const LOG_LINES: usize = 200;

/// The screen is up: messages go to its log instead of stdout.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
/// What the main loop is doing: where the phone is, and whether input is on it.
static NOW: Mutex<(Edge, bool)> = Mutex::new((Edge::Right, false));

/// println!, or a line in the TUI's log while that is up.
macro_rules! say {
    ($($t:tt)*) => { $crate::tui::log(format!($($t)*)) };
}

pub fn log(line: String) {
    if !ACTIVE.load(Ordering::SeqCst) {
        println!("{line}");
        return;
    }
    let mut log = LOG.lock().unwrap();
    if log.len() == LOG_LINES {
        log.pop_front();
    }
    log.push_back(line);
}

pub fn set_edge(edge: Edge) {
    NOW.lock().unwrap().0 = edge;
}

pub fn set_on_phone(on: bool) {
    NOW.lock().unwrap().1 = on;
}

struct View {
    serial: Option<String>,
    up: bool,
    answering: bool,
    edge: Edge,
    on_phone: bool,
    latency: Vec<u64>, // ms, oldest first
    log: Vec<String>,
}

/// Shows the screen until `quitting`; `quit` asks the main loop to stop.
pub fn start(
    phone: Arc<Phone>,
    quitting: impl Fn() -> bool + Send + 'static,
    quit: impl Fn() + Send + 'static,
) -> Result<thread::JoinHandle<()>> {
    let mut terminal = ratatui::try_init()?;
    ACTIVE.store(true, Ordering::SeqCst);
    Ok(thread::spawn(move || {
        while !quitting() {
            let (edge, on_phone) = *NOW.lock().unwrap();
            let view = View {
                serial: phone.serial(),
                up: phone.is_up(),
                answering: phone.has_control(),
                edge,
                on_phone,
                latency: phone.latency(),
                log: LOG.lock().unwrap().iter().cloned().collect(),
            };
            if terminal.draw(|f| draw(f, &view)).is_err() {
                quit(); // the terminal is gone
                break;
            }
            match event::poll(Duration::from_millis(200)) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => {
                    quit();
                    break;
                }
            }
            let Ok(Event::Key(key)) = event::read() else { continue };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => quit(),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => quit(),
                KeyCode::Char('r') => {
                    let p = phone.clone();
                    thread::spawn(move || p.restart_service());
                }
                KeyCode::Left => move_to(&phone, Edge::Left),
                KeyCode::Right => move_to(&phone, Edge::Right),
                KeyCode::Up => move_to(&phone, Edge::Top),
                KeyCode::Down => move_to(&phone, Edge::Bottom),
                _ => {}
            }
        }
        ACTIVE.store(false, Ordering::SeqCst);
        ratatui::restore();
    }))
}

fn move_to(phone: &Arc<Phone>, side: Edge) {
    let p = phone.clone();
    thread::spawn(move || p.move_to(side));
}

fn state(on: bool, yes: &str, no: &str) -> Vec<Span<'static>> {
    if on {
        vec!["● ".green(), yes.to_string().into()]
    } else {
        vec!["○ ".red(), no.to_string().into()]
    }
}

fn row(label: &'static str, mut value: Vec<Span<'static>>) -> Line<'static> {
    value.insert(0, format!(" {label:<9}").dim());
    Line::from(value)
}

fn latency_color(ms: u64) -> Color {
    match ms {
        0..40 => Color::Green,
        40..100 => Color::Yellow,
        _ => Color::Red,
    }
}

fn draw(f: &mut Frame, v: &View) {
    let [status, graph, log, keys] = Layout::vertical([
        Constraint::Length(6),
        Constraint::Length(5),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(f.area());

    let mut phone = state(v.up, "connected", "waiting for the phone");
    if let Some(s) = &v.serial {
        let link = if s.contains(':') || s.contains("._adb") {
            "Wi-Fi"
        } else {
            "USB"
        };
        phone.push(format!("  {link}, {s}").dim());
    }
    let mut edges = vec![];
    for (arrow, side) in [
        ("←", Edge::Left),
        ("↑", Edge::Top),
        ("→", Edge::Right),
        ("↓", Edge::Bottom),
    ] {
        let s = format!(" {arrow} ");
        edges.push(if side == v.edge { s.bold().reversed() } else { s.dim() });
    }
    edges.push(format!("  {}", v.edge.name()).into());
    let rows = vec![
        row("phone", phone),
        row(
            "app",
            state(v.answering, "answering", "not answering: the pointer can't cross"),
        ),
        row(
            "input",
            vec![if v.on_phone {
                "on the phone".bold()
            } else {
                "on the laptop".into()
            }],
        ),
        row("edge", edges),
    ];
    f.render_widget(
        Paragraph::new(rows).block(Block::bordered().title(" gecis ".bold())),
        status,
    );

    let title = match v.latency.last() {
        Some(&ms) => Line::from(vec![
            " latency ".into(),
            Span::styled(format!("{ms} ms"), Style::new().fg(latency_color(ms)).bold()),
            format!(", worst {} ms ", v.latency.iter().max().unwrap()).into(),
        ]),
        None => " latency ".into(),
    };
    let block = Block::bordered().title(title);
    let width = block.inner(graph).width as usize;
    let recent = &v.latency[v.latency.len().saturating_sub(width)..];
    let bars = recent.iter().map(|&ms| {
        // a fast link still shows a bar
        ratatui::widgets::SparklineBar::from(ms.max(1)).style(Style::new().fg(latency_color(ms)))
    });
    let top = recent.iter().copied().max().unwrap_or(0).max(100);
    f.render_widget(Sparkline::default().data(bars).max(top).block(block), graph);

    let block = Block::bordered().title(" log ");
    let height = block.inner(log).height as usize;
    let lines: Vec<Line> = v.log[v.log.len().saturating_sub(height)..]
        .iter()
        .map(|l| Line::from(format!(" {l}")))
        .collect();
    f.render_widget(Paragraph::new(lines).block(block), log);

    f.render_widget(
        Line::from(" ←↑→↓ edge   r restart the phone's service   Right Ctrl switch   q quit").dim(),
        keys,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(w: u16, h: u16, v: &View) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, v)).unwrap();
        t.backend().to_string()
    }

    fn view() -> View {
        View {
            serial: None,
            up: false,
            answering: false,
            edge: Edge::Right,
            on_phone: false,
            latency: vec![],
            log: vec![],
        }
    }

    #[test]
    fn shows_the_state() {
        let s = screen(80, 20, &view());
        assert!(s.contains("waiting for the phone") && s.contains("not answering"));
        let v = View {
            serial: Some("adb-x._adb-tls-connect._tcp".into()),
            up: true,
            answering: true,
            edge: Edge::Top,
            on_phone: true,
            latency: (0..300).collect(),
            log: (0..50).map(|i| format!("line {i}")).collect(),
        };
        let s = screen(80, 20, &v);
        println!("{s}");
        for want in ["connected  Wi-Fi", "on the phone", "299 ms", "line 49"] {
            assert!(s.contains(want), "{want}");
        }
        assert!(!s.contains("line 0 "));
    }

    #[test]
    fn fits_any_size() {
        for (w, h) in [(1, 1), (10, 4), (30, 10), (300, 80)] {
            screen(w, h, &view());
        }
    }
}
