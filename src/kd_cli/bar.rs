use super::style::Style;
use super::theme::{Rgb, Theme};

const EIGHTHS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarStyle {
    Block,
    Fine,
    Line,
    Ascii,
}

pub struct Bar;

impl Bar {
    /// Draws a bar of `width` columns filled to `fraction` (0 to 1) in `color`, the rest faint.
    /// `Fine` adds an eighth block for the partial cell, `Ascii` draws `[###---]`.
    pub fn filled(fraction: f64, width: usize, style: BarStyle, color: Rgb) -> String {
        let (full, empty) = Self::glyphs(style);
        let cells = fraction.clamp(0.0, 1.0) * width as f64;
        let done = cells as usize;
        let partial = if style == BarStyle::Fine && done < width {
            EIGHTHS[((cells - cells.floor()) * 8.0) as usize]
        } else {
            ""
        };
        let rest = width - done - usize::from(!partial.is_empty());
        let remaining = if style == BarStyle::Fine {
            " ".repeat(rest)
        } else {
            empty.repeat(rest)
        };
        Self::frame(
            style,
            Style::paint(&(full.repeat(done) + partial), color, false)
                + &Style::paint(&remaining, Theme::FAINT, false),
        )
    }

    /// Draws an empty bar of `width` columns with a block of a quarter of the width that moves back
    /// and forth with `tick`.
    pub fn bouncing(tick: usize, width: usize, style: BarStyle, color: Rgb) -> String {
        let (full, empty) = Self::glyphs(style);
        let empty = if style == BarStyle::Fine { " " } else { empty };
        let block = (width / 4).max(1);
        let span = width - block;
        let step = if span == 0 { 0 } else { tick % (2 * span) };
        let start = if step <= span { step } else { 2 * span - step };
        Self::frame(
            style,
            Style::paint(&empty.repeat(start), Theme::FAINT, false)
                + &Style::paint(&full.repeat(block), color, false)
                + &Style::paint(&empty.repeat(width - start - block), Theme::FAINT, false),
        )
    }

    fn glyphs(style: BarStyle) -> (&'static str, &'static str) {
        match style {
            BarStyle::Line => ("━", "━"),
            BarStyle::Ascii => ("#", "-"),
            BarStyle::Block | BarStyle::Fine => ("█", "░"),
        }
    }

    fn frame(style: BarStyle, inner: String) -> String {
        if style == BarStyle::Ascii {
            format!("[{inner}]")
        } else {
            inner
        }
    }
}
