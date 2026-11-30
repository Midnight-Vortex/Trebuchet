//! The text of one log tab (port of `ConsoleWriter` and `LogTabViewModel` in `ConsoleTabs.cs`): the newest lines,
//! about [`MAX_CHAR`] characters at most.
//!
//! The original kept one growing string per tab and trimmed its start when it passed the limit by a quarter. Here a
//! tab keeps whole lines (shared between the tabs that show them) and drops the oldest ones the same way.

use std::collections::VecDeque;
use std::sync::Arc;

/// Characters a log tab keeps (`MixedConsoleViewModel.MAX_CHAR`).
pub const MAX_CHAR: usize = 500_000;

/// Where a line comes from; the Console tab filters by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineSource {
    /// A line of the server log (`ConsoleLogSource.ServerLog`).
    Server,
    /// An answer of the server to an RCon command (`ConsoleLogSource.RCon`, always shown).
    Rcon,
    /// A command typed in the send box (`> command`, always shown).
    Input,
    /// A line of Trebuchet's own log (`ConsoleLogSource.Trebuchet`).
    Trebuchet,
}

/// How a line is coloured (the rules of `LogHightlighting.xshd`, in the colour tokens of the design).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineStyle {
    Normal,
    Warning,
    Error,
    Chat,
    Rcon,
    Input,
    Trebuchet,
}

/// One line of a log tab: time, a category column (Unreal category, `RCon`, the context of a Trebuchet event) and
/// the text, which may span several lines (an exception, an RCon table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// `HH:mm:ss`, local time.
    pub time: String,
    pub source: LineSource,
    pub style: LineStyle,
    pub category: String,
    pub text: String,
}

impl LogLine {
    /// Characters the line counts toward [`MAX_CHAR`] (time, category, text and two separators).
    pub fn chars(&self) -> usize {
        self.time.chars().count() + self.category.chars().count() + self.text.chars().count() + 2
    }

    /// The line as plain text, as it is copied.
    #[cfg(test)]
    pub fn plain(&self) -> String {
        format!("{} {:<15} {}", self.time, self.category, self.text)
    }
}

/// The lines of one log tab with their laid out heights (for the view, which only lays out what is visible).
#[derive(Debug, Default)]
pub struct LogBuffer {
    lines: VecDeque<Arc<LogLine>>,
    chars: usize,
    /// Changes with every added or removed line (the view scrolls to the end when it changed).
    generation: u64,
    /// Height of each line at [`Self::heights_width`]; an estimate until the line was laid out.
    heights: VecDeque<f32>,
    heights_width: f32,
}

impl LogBuffer {
    /// Adds a line; past the limit and a quarter the oldest lines go until the limit is kept (`ConsoleWriter.Flush`).
    pub fn push(&mut self, line: Arc<LogLine>) {
        self.chars += line.chars();
        self.lines.push_back(line);
        self.heights.push_back(f32::NAN);
        self.generation = self.generation.wrapping_add(1);
        if self.chars > MAX_CHAR + MAX_CHAR / 4 {
            while self.chars > MAX_CHAR {
                let Some(old) = self.lines.pop_front() else { break };
                self.heights.pop_front();
                self.chars = self.chars.saturating_sub(old.chars());
            }
        }
    }

    /// Empties the tab (`LogTabViewModel.Clear`).
    pub fn clear(&mut self) {
        self.lines.clear();
        self.heights.clear();
        self.chars = 0;
        self.generation = self.generation.wrapping_add(1);
    }

    #[cfg(test)]
    pub fn lines(&self) -> &VecDeque<Arc<LogLine>> {
        &self.lines
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub fn chars(&self) -> usize {
        self.chars
    }

    /// The lines and their heights at `width`. A new width forgets every height; `estimate` fills the unknown ones.
    pub fn layout(&mut self, width: f32, estimate: impl Fn(&LogLine) -> f32) -> (&VecDeque<Arc<LogLine>>, &mut [f32]) {
        if (self.heights_width - width).abs() > 0.5 {
            self.heights_width = width;
            self.heights.iter_mut().for_each(|h| *h = f32::NAN);
        }
        for (height, line) in self.heights.iter_mut().zip(&self.lines) {
            if height.is_nan() {
                *height = estimate(line);
            }
        }
        (&self.lines, self.heights.make_contiguous())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Arc<LogLine> {
        Arc::new(LogLine {
            time: "12:00:00".into(),
            source: LineSource::Server,
            style: LineStyle::Normal,
            category: "LogNet".into(),
            text: text.into(),
        })
    }

    #[test]
    fn keeps_the_newest_lines_within_the_limit() {
        let mut buffer = LogBuffer::default();
        let text = "x".repeat(984);
        let per_line = line(&text).chars();
        assert_eq!(per_line, 1000);
        for _ in 0..625 {
            buffer.push(line(&text));
        }
        assert_eq!(buffer.lines().len(), 625, "trimmed only past the limit and a quarter");
        buffer.push(line("last"));
        assert!(buffer.chars() <= MAX_CHAR, "{}", buffer.chars());
        assert_eq!(buffer.lines().back().map(|l| l.text.as_str()), Some("last"));
        assert_eq!(buffer.lines().len(), 500);
        let generation = buffer.generation();
        buffer.clear();
        assert!(buffer.lines().is_empty() && buffer.chars() == 0);
        assert_ne!(buffer.generation(), generation);
    }

    #[test]
    fn heights_are_estimated_then_kept_until_the_width_changes() {
        let mut buffer = LogBuffer::default();
        buffer.push(line("a"));
        buffer.push(line("b"));
        let (_, heights) = buffer.layout(300.0, |_| 10.0);
        assert_eq!(heights, [10.0, 10.0]);
        heights[0] = 25.0;
        let (_, heights) = buffer.layout(300.0, |_| 10.0);
        assert_eq!(heights, [25.0, 10.0], "a measured height stays");
        let (_, heights) = buffer.layout(500.0, |_| 12.0);
        assert_eq!(heights, [12.0, 12.0], "another width lays out again");
        assert_eq!(line("Join").plain(), "12:00:00 LogNet          Join");
    }
}
