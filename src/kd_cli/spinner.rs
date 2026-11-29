use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::style::{Mark, Style};
use super::terminal::Terminal;
use super::text::Text;
use super::theme::Theme;

pub const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const FRAME_TIME: Duration = Duration::from_millis(80);

pub struct Spinner {
    text: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    started: Instant,
    terminal: bool,
    running: bool,
}

impl Spinner {
    /// Starts a spinner line `⠋ text` that animates every 80 ms on a terminal. Without a terminal
    /// nothing is shown until the spinner ends. Dropping it without an end removes the line.
    pub fn new(text: &str) -> Self {
        let text = Arc::new(Mutex::new(text.to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let terminal = Terminal::is_terminal();
        let thread = terminal.then(|| {
            Terminal::hide_cursor();
            let (text, stop) = (Arc::clone(&text), Arc::clone(&stop));
            thread::spawn(move || {
                let mut frame = 0;
                while !stop.load(Ordering::Relaxed) {
                    if let Ok(current) = text.lock() {
                        let line = Style::paint(FRAMES[frame % FRAMES.len()], Theme::ACCENT, false)
                            + " "
                            + &Style::paint(&current, Theme::TEXT, false);
                        Terminal::write(
                            &("\r\x1b[2K".to_string()
                                + &Text::truncate(&line, Terminal::width().saturating_sub(1))),
                        );
                    }
                    frame += 1;
                    thread::sleep(FRAME_TIME);
                }
            })
        });
        Spinner {
            text,
            stop,
            thread,
            started: Instant::now(),
            terminal,
            running: true,
        }
    }

    /// Replaces the text of the running line.
    pub fn set_text(&self, text: &str) {
        if let Ok(mut current) = self.text.lock() {
            *current = text.to_string();
        }
    }

    /// Ends with the success mark and `text (seconds)`. An empty text keeps the spinner text.
    pub fn succeed(&mut self, text: &str) {
        self.finish(true, text);
    }

    /// Ends with the error mark and `text (seconds)`. An empty text keeps the spinner text.
    pub fn fail(&mut self, text: &str) {
        self.finish(false, text);
    }

    fn finish(&mut self, ok: bool, text: &str) {
        if !self.running {
            return;
        }
        self.halt();
        let current = self
            .text
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default();
        let shown = if text.is_empty() {
            current.as_str()
        } else {
            text
        };
        let mut line = if self.terminal {
            "\r\x1b[2K".to_string()
        } else {
            String::new()
        };
        line += &Style::mark(if ok { Mark::Success } else { Mark::Error });
        let seconds = Text::decimal(self.started.elapsed().as_secs_f64());
        line += &format!(
            " {} {}\n",
            Style::paint(shown, Theme::TEXT, false),
            Style::paint(&format!("({seconds} s)"), Theme::MUTED, false)
        );
        Terminal::write(&line);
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

impl Drop for Spinner {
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
