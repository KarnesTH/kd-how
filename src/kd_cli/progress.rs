use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::bar::{Bar, BarStyle};
use super::style::{Mark, Style};
use super::terminal::Terminal;
use super::text::{Align, Text};
use super::texts::Texts;
use super::theme::Theme;

const TICK_TIME: Duration = Duration::from_millis(100);
const MAX_BAR: usize = 40;
const MIN_BAR: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressUnit {
    Count,
    Bytes,
}

struct State {
    label: String,
    total: u64,
    value: u64,
    unit: ProgressUnit,
    style: BarStyle,
    started: Instant,
}

pub struct Progress {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    terminal: bool,
    running: bool,
}

impl Progress {
    /// Starts a progress line `label  ████░░░  60 % · 10/16`. With `ProgressUnit::Bytes` the detail
    /// shows size, speed and remaining time. A total of 0 draws a bouncing bar with the elapsed time.
    /// On a terminal the line is redrawn every 100 ms, without one only the final line is printed.
    /// Dropping it without an end removes the line.
    pub fn new(label: &str, total: u64, unit: ProgressUnit, style: BarStyle) -> Self {
        let state = Arc::new(Mutex::new(State {
            label: label.into(),
            total,
            value: 0,
            unit,
            style,
            started: Instant::now(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let terminal = Terminal::is_terminal();
        let thread = terminal.then(|| {
            Terminal::hide_cursor();
            let (state, stop) = (Arc::clone(&state), Arc::clone(&stop));
            thread::spawn(move || {
                let mut tick = 0;
                while !stop.load(Ordering::Relaxed) {
                    if let Ok(state) = state.lock() {
                        let line = state.line(tick);
                        Terminal::write(
                            &("\r\x1b[2K".to_string()
                                + &Text::truncate(&line, Terminal::width().saturating_sub(1))),
                        );
                    }
                    tick += 1;
                    thread::sleep(TICK_TIME);
                }
            })
        });
        Progress {
            state,
            stop,
            thread,
            terminal,
            running: true,
        }
    }

    /// Adds `amount` to the current value.
    pub fn advance(&self, amount: u64) {
        if let Ok(mut state) = self.state.lock() {
            state.value += amount;
        }
    }

    /// Sets the current value.
    pub fn set(&self, value: u64) {
        if let Ok(mut state) = self.state.lock() {
            state.value = value;
        }
    }

    /// Ends with the success mark and `text (seconds)`. An empty text keeps the label.
    pub fn finish(&mut self, text: &str) {
        self.end(true, text);
    }

    /// Ends with the error mark and the text. An empty text keeps the label.
    pub fn fail(&mut self, text: &str) {
        self.end(false, text);
    }

    fn end(&mut self, ok: bool, text: &str) {
        if !self.running {
            return;
        }
        self.halt();
        let (label, seconds) = self
            .state
            .lock()
            .map(|state| (state.label.clone(), state.started.elapsed().as_secs_f64()))
            .unwrap_or_default();
        let mut out = if self.terminal {
            "\r\x1b[2K".to_string()
        } else {
            String::new()
        };
        out += &Style::mark(if ok { Mark::Success } else { Mark::Error });
        out += &format!(
            " {}",
            Style::paint(
                if text.is_empty() { &label } else { text },
                Theme::TEXT,
                false
            )
        );
        if ok {
            out += &format!(
                " {}",
                Style::paint(
                    &format!("({} s)", Text::decimal(seconds)),
                    Theme::MUTED,
                    false
                )
            );
        }
        Terminal::write(&(out + "\n"));
        Terminal::show_cursor();
    }

    fn halt(&mut self) {
        self.running = false;
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl State {
    fn line(&self, tick: usize) -> String {
        let texts = Texts::get();
        let seconds = self.started.elapsed().as_secs_f64();
        let head = Style::paint(&self.label, Theme::TEXT, false) + "  ";
        let mut fraction = 0.0;
        let tail = if self.total == 0 {
            format!(
                "  {}",
                Style::paint(&Text::duration(seconds as u64), Theme::MUTED, false)
            )
        } else {
            fraction = (self.value as f64 / self.total as f64).min(1.0);
            let percent = (fraction * 100.0).floor() as u64;
            let mut tail = format!(
                "  {}",
                Style::paint(
                    &Text::pad(&format!("{percent} %"), 5, Align::Right),
                    Theme::TEXT,
                    true
                )
            );
            if self.unit == ProgressUnit::Bytes {
                tail += &Style::paint(
                    &format!(
                        " · {} / {}",
                        Text::bytes(self.value),
                        Text::bytes(self.total)
                    ),
                    Theme::MUTED,
                    false,
                );
                if seconds > 0.5 && self.value > 0 {
                    let speed = self.value as f64 / seconds;
                    let left = (self.total.saturating_sub(self.value) as f64 / speed) as u64;
                    tail += &Style::paint(
                        &format!(
                            " · {}/s · {} {}",
                            Text::bytes(speed as u64),
                            texts.remaining,
                            Text::duration(left)
                        ),
                        Theme::MUTED,
                        false,
                    );
                }
            } else {
                tail += &Style::paint(
                    &format!(
                        " · {}/{}",
                        Text::grouped(self.value),
                        Text::grouped(self.total)
                    ),
                    Theme::MUTED,
                    false,
                );
            }
            tail
        };
        let width = Terminal::width().saturating_sub(1);
        let used = Text::width(&head)
            + Text::width(&tail)
            + if self.style == BarStyle::Ascii { 2 } else { 0 };
        let bar = (if width > used { width - used } else { MIN_BAR }).clamp(MIN_BAR, MAX_BAR);
        let drawn = if self.total == 0 {
            Bar::bouncing(tick, bar, self.style, Theme::ACCENT)
        } else {
            Bar::filled(fraction, bar, self.style, Theme::ACCENT)
        };
        head + &drawn + &tail
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if self.running {
            self.halt();
            if self.terminal {
                Terminal::write("\r\x1b[2K");
            }
        }
        Terminal::show_cursor();
    }
}
