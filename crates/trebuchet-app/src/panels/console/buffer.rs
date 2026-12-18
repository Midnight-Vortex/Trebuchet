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

    /// RCon replies and commands are always visible.
    pub fn shown(&self, (server, trebuchet): (bool, bool)) -> bool {
        match self.source {
            LineSource::Server => server,
            LineSource::Trebuchet => trebuchet,
            LineSource::Rcon | LineSource::Input => true,
        }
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
    filter: (bool, bool),
    indexed: usize,
    visible: Vec<usize>,
    /// Fenwick tree of visible heights. Each entry ends a power-of-two block.
    sums: Vec<f64>,
}

impl LogBuffer {
    /// Adds a line; past the limit and a quarter the oldest lines go until the limit is kept (`ConsoleWriter.Flush`).
    pub fn push(&mut self, line: Arc<LogLine>) {
        self.chars += line.chars();
        self.lines.push_back(line);
        self.heights.push_back(f32::NAN);
        self.generation = self.generation.wrapping_add(1);
        if self.chars > MAX_CHAR + MAX_CHAR / 4 {
            self.reset_index();
            while self.chars > MAX_CHAR {
                let Some(old) = self.lines.pop_front() else { break };
                self.heights.pop_front();
                self.chars = self.chars.saturating_sub(old.chars());
            }
        }
    }

    /// Empties the tab (`LogTabViewModel.Clear`).
    pub fn clear(&mut self) {
        self.reset_index();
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

    fn reset_index(&mut self) {
        self.indexed = 0;
        self.visible.clear();
        self.sums.clear();
    }

    /// Extend the index lazily, so tabs that are not shown do no layout work.
    pub fn layout(&mut self, width: f32, filter: (bool, bool), estimate: impl Fn(&LogLine) -> f32) {
        if (self.heights_width - width).abs() > 0.5 {
            self.heights_width = width;
            self.heights.iter_mut().for_each(|h| *h = f32::NAN);
            self.reset_index();
        }
        if self.filter != filter {
            self.filter = filter;
            self.reset_index();
        }
        for i in self.indexed..self.lines.len() {
            let line = &self.lines[i];
            if !line.shown(filter) {
                continue;
            }
            if self.heights[i].is_nan() {
                self.heights[i] = estimate(line);
            }
            self.visible.push(i);
            // Join the preceding complete blocks covered by this new entry (one-based).
            let n = self.visible.len();
            let start = n & (n - 1);
            let mut height = f64::from(self.heights[i]);
            let mut end = n - 1;
            while end > start {
                height += self.sums[end - 1];
                end &= end - 1;
            }
            self.sums.push(height);
        }
        self.indexed = self.lines.len();
    }

    pub fn visible_line(&self, row: usize) -> Option<&LogLine> {
        self.visible.get(row).map(|&i| self.lines[i].as_ref())
    }

    pub fn measure(&mut self, row: usize, height: f32) {
        let old = &mut self.heights[self.visible[row]];
        if *old == height {
            return;
        }
        let delta = f64::from(height) - f64::from(*old);
        *old = height;
        let mut i = row;
        while i < self.sums.len() {
            self.sums[i] += delta;
            i |= i + 1;
        }
    }

    /// Binary search for the first row whose bottom is below y, and its top.
    pub fn first_at(&self, y: f32) -> (usize, f32) {
        let mut row = 0;
        let mut top = 0.0;
        let mut step = self.sums.len().next_power_of_two();
        while step > 0 {
            let end = row + step;
            if end <= self.sums.len() && top + self.sums[end - 1] <= f64::from(y) {
                top += self.sums[end - 1];
                row = end;
            }
            step /= 2;
        }
        (row, top as f32)
    }

    pub fn total_height(&self) -> f32 {
        let mut n = self.sums.len();
        let mut height = 0.0;
        while n > 0 {
            height += self.sums[n - 1];
            n &= n - 1;
        }
        height as f32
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
        buffer.layout(300.0, (true, true), |_| 10.0);
        assert_eq!(buffer.total_height(), 20.0);
        buffer.measure(0, 25.0);
        buffer.layout(300.0, (true, true), |_| panic!("already indexed"));
        assert_eq!(buffer.first_at(24.0), (0, 0.0));
        assert_eq!(buffer.first_at(25.0), (1, 25.0));
        buffer.layout(500.0, (true, true), |_| 12.0);
        assert_eq!(buffer.total_height(), 24.0, "another width lays out again");
        assert_eq!(line("Join").plain(), "12:00:00 LogNet          Join");
    }

    #[test]
    fn filter_changes_keep_measurements_and_append_only_new_rows() {
        let mut buffer = LogBuffer::default();
        buffer.push(line("server"));
        let mut input = line("command");
        Arc::make_mut(&mut input).source = LineSource::Input;
        buffer.push(input);
        buffer.layout(300.0, (true, true), |_| 10.0);
        buffer.measure(1, 15.0);
        buffer.layout(300.0, (false, false), |_| panic!("height lost"));
        assert_eq!(buffer.visible_line(0).unwrap().text, "command");
        assert_eq!(buffer.total_height(), 15.0);
        buffer.push(line("new"));
        buffer.layout(300.0, (false, false), |_| panic!("hidden"));
        assert_eq!(buffer.first_at(15.0), (1, 15.0));
        buffer.layout(300.0, (true, true), |line| {
            assert_eq!(line.text, "new");
            5.0
        });
        assert_eq!(buffer.first_at(25.0), (2, 25.0));
        assert_eq!(buffer.total_height(), 30.0);
    }

    #[test]
    fn height_search_tracks_appends_measurements_eviction_and_clear() {
        let mut buffer = LogBuffer::default();
        let text = "x".repeat(984);
        for i in 0..625 {
            buffer.push(line(&text));
            buffer.layout(300.0, (true, true), |_| 10.0);
            buffer.measure(i, (i % 7 + 1) as f32);
        }
        buffer.push(line("last"));
        buffer.layout(300.0, (true, true), |_| 3.0);
        let mut top = 0.0;
        for row in 0..499 {
            assert_eq!(buffer.first_at(top), (row, top));
            top += ((row + 126) % 7 + 1) as f32;
        }
        assert_eq!(buffer.first_at(top), (499, top));
        assert_eq!(buffer.visible_line(499).unwrap().text, "last");
        assert_eq!(buffer.total_height(), top + 3.0);
        buffer.clear();
        assert_eq!(buffer.total_height(), 0.0);
        assert!(buffer.visible_line(0).is_none());
    }
}
