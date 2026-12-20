//! An answer as it's written, turned into what's said aloud: a sentence at a
//! time, as soon as each is whole.
//!
//! Here it's told which lines are text and where its sentences end. Code,
//! tables and formulas aren't read out: it says they're on the screen.
//! [`crate::saying`] has how each sentence is said.

use crate::saying::{open_from, spoken};

/// The longest piece said at once, in letters: past it, what there is so far is
/// said, so an answer with no full stop isn't waited for to its end.
const LONGEST: usize = 300;
/// The most kept of a line, or of a piece that can't be cut where it is, as in
/// an address.
const MOST: usize = 1200;
/// A line at least this long that ends inside a sentence was cut to fit a
/// width, and the sentence goes on. A shorter one was ended on purpose.
const WIDE: usize = 50;
/// What's said in place of code, once for each piece of it.
const CODE: &str = "The code is on your screen.";
/// And in place of a table.
const TABLE: &str = "The table is on your screen.";
/// And in place of a formula on lines of its own.
const FORMULA: &str = "The formula is on your screen.";
/// Short forms whose full stop never ends a sentence.
const NEVER: [&str; 12] = [
    "dr", "mr", "mrs", "ms", "prof", "st", "vs", "e.g", "i.e", "approx", "fig", "cf",
];
/// And those whose full stop does if a new sentence follows: "No. It broke.",
/// but not "No. 5".
const PERHAPS: [&str; 22] = [
    "no", "jan", "feb", "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec",
    "etc", "inc", "ltd", "co", "corp", "al", "est", "dept", "ph.d",
];

/// What the lines being read are part of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Text,
    /// Code, closed by a line of at least as many of the mark that opened it.
    Code {
        mark: char,
        long: usize,
        quoted: bool,
    },
    Table,
    /// A formula, and what closes it.
    Formula(&'static str),
}

/// What a line turns out to be.
enum Line {
    /// Nothing to say, and the end of what was before it.
    Nothing,
    Code {
        mark: char,
        long: usize,
        quoted: bool,
    },
    /// The rule under a table's first row.
    Table,
    /// A formula, and what closes it if this line doesn't.
    Formula(Option<&'static str>),
    Text {
        text: String,
        /// Whether it starts something: an item, a heading.
        new: bool,
        heading: bool,
        quoted: bool,
    },
}

/// Whether what's waiting is a whole sentence.
#[derive(PartialEq, Eq)]
enum Whole {
    Yes,
    No,
    /// It is if what's next starts another.
    Perhaps,
}

/// Reads one answer.
pub struct Reader {
    /// The line so far, while it isn't known what it is.
    start: Option<String>,
    /// The text that has come and hasn't been said, and its length in letters.
    waiting: String,
    count: usize,
    /// Where in it this line starts, until some of the line is said.
    line: Option<usize>,
    /// How long this line is, or the last one.
    width: usize,
    /// Where in it a sentence ends, if what's next starts another.
    perhaps: Option<usize>,
    block: Block,
    heading: bool,
    quoted: bool,
    /// Whether what comes is the rest of an address too long to keep.
    skipping: bool,
}

impl Default for Reader {
    fn default() -> Self {
        Self {
            start: Some(String::new()),
            waiting: String::new(),
            count: 0,
            line: None,
            width: 0,
            perhaps: None,
            block: Block::Text,
            heading: false,
            quoted: false,
            skipping: false,
        }
    }
}

impl Reader {
    /// Takes the next of the answer, however it was cut, and gives what can be
    /// said now.
    pub fn push(&mut self, text: &str) -> Vec<String> {
        let mut said = Vec::new();
        for c in text.chars() {
            if self.skipping && !c.is_whitespace() {
                continue;
            }
            self.skipping = false;
            if c == '\n' {
                self.end_line(&mut said);
            } else if let Some(start) = &mut self.start {
                // A line may start with any amount of space.
                if start.len() < 8 || !start.trim().is_empty() || !c.is_whitespace() {
                    start.push(c);
                }
                let long = start.len() >= MOST;
                self.decide(long, &mut said);
            } else {
                self.text(c, &mut said);
            }
        }
        said
    }

    /// The answer is over: gives what's left of it.
    pub fn finish(&mut self) -> Vec<String> {
        let mut said = Vec::new();
        self.end_line(&mut said);
        self.say(&mut said);
        *self = Self::default();
        said
    }

    /// Sees what this line is, if that can be told. `whole` is whether no more
    /// of it is waited for.
    fn decide(&mut self, whole: bool, said: &mut Vec<String>) {
        let Some(start) = &self.start else {
            return;
        };
        let (quoted, inner) = without_quotes(start);
        match self.block {
            Block::Code {
                mark,
                long,
                quoted: inside,
            } => {
                // What's quoted ends with the quote.
                if !inside || quoted || inner.is_empty() {
                    let marks = inner.trim_end();
                    if whole && marks.chars().count() >= long && marks.chars().all(|c| c == mark) {
                        self.block = Block::Text;
                    }
                    self.drop_line(whole);
                    return;
                }
                self.block = Block::Text;
            }
            Block::Formula(close) => {
                if whole && inner.contains(close) {
                    self.block = Block::Text;
                }
                self.drop_line(whole);
                return;
            }
            Block::Table => {
                if !whole || inner.contains('|') {
                    self.drop_line(whole);
                    return;
                }
                self.block = Block::Text;
            }
            Block::Text => {}
        }
        let row = self
            .line
            .and_then(|at| self.waiting.get(at..))
            .is_some_and(|line| line.contains('|'));
        if let Some(line) = line(start, whole, row) {
            self.begin(line, said);
        }
    }

    /// Lets go of this line once it's whole.
    fn drop_line(&mut self, whole: bool) {
        if whole {
            self.start = Some(String::new());
        }
    }

    /// Starts on a line, now that it's known what it is.
    fn begin(&mut self, line: Line, said: &mut Vec<String>) {
        self.start = Some(String::new());
        match line {
            Line::Nothing => self.say(said),
            Line::Code { mark, long, quoted } => {
                self.say(said);
                said.push(String::from(CODE));
                self.block = Block::Code { mark, long, quoted };
            }
            Line::Table => {
                // The row above is its first, and not text.
                self.waiting.truncate(self.line.unwrap_or_default());
                self.say(said);
                said.push(String::from(TABLE));
                self.block = Block::Table;
            }
            Line::Formula(close) => {
                self.say(said);
                said.push(String::from(FORMULA));
                if let Some(close) = close {
                    self.block = Block::Formula(close);
                }
            }
            Line::Text {
                text,
                new,
                heading,
                quoted,
            } => {
                let goes_on = !new
                    && !self.waiting.is_empty()
                    && quoted == self.quoted
                    && (self.width >= WIDE
                        || text.starts_with(char::is_lowercase)
                        || open_from(&self.waiting).is_some());
                if goes_on {
                    self.put(' ');
                } else {
                    self.say(said);
                }
                self.start = None;
                self.line = Some(self.waiting.len());
                self.width = 0;
                self.heading = heading;
                self.quoted = quoted;
                for c in text.chars() {
                    self.text(c, said);
                }
            }
        }
    }

    /// Takes a letter of text.
    fn text(&mut self, c: char, said: &mut Vec<String>) {
        if !c.is_whitespace()
            && let Some(at) = self.perhaps.take()
            && !(c.is_lowercase() || c.is_ascii_digit() || c == '(')
        {
            self.say_to(at, said);
        }
        // A sentence is over once there's space after it: "3." may be "3.5".
        if c.is_whitespace() && !self.may_be_row() {
            match self.whole() {
                Whole::Yes => self.say(said),
                Whole::Perhaps => self.perhaps = Some(self.waiting.len()),
                Whole::No => {}
            }
        }
        self.put(c);
        self.width += 1;
        if self.count == LONGEST || self.count >= MOST || self.count > LONGEST && c.is_whitespace()
        {
            self.say_some(said);
        }
    }

    fn put(&mut self, c: char) {
        self.waiting.push(c);
        self.count += 1;
    }

    /// Whether this line starts as a table's row does.
    fn may_be_row(&self) -> bool {
        self.line
            .and_then(|at| self.waiting.get(at..))
            .is_some_and(|line| line.starts_with('|'))
    }

    fn end_line(&mut self, said: &mut Vec<String>) {
        if self.start.is_some() {
            self.decide(true, said);
            if self.start.is_some() {
                return;
            }
        }
        self.start = Some(String::new());
        let line = self.line.and_then(|at| self.waiting.get(at..));
        // Code opened at the end of a line of text, which no rule allows.
        if let Some((before, mark, long)) = line.and_then(opens_late) {
            let keep = self.line.unwrap_or_default() + before;
            self.waiting.truncate(keep);
            self.say(said);
            said.push(String::from(CODE));
            self.block = Block::Code {
                mark,
                long,
                quoted: self.quoted,
            };
            return;
        }
        // The next line tells whether this is a table's first row.
        let row = line.is_some_and(|line| line.contains('|'));
        let broken = self.waiting.ends_with("  ") || self.waiting.ends_with('\\');
        if !row && (self.heading || broken || self.whole() != Whole::No) {
            self.say(said);
        }
    }

    /// Whether what's waiting is a whole sentence.
    fn whole(&self) -> Whole {
        let text = self.waiting.trim_end();
        let text = text.trim_end_matches([
            '"', '\'', ')', '*', '_', '\u{201c}', '\u{201d}', '\u{2019}', '\u{bb}',
        ]);
        let Some(end) = text
            .chars()
            .next_back()
            .filter(|c| matches!(c, '.' | '!' | '?' | '\u{2026}'))
        else {
            return Whole::No;
        };
        if open_from(&self.waiting).is_some() {
            return Whole::No;
        }
        let before = text.strip_suffix('.').unwrap_or_default();
        if end != '.' || before.ends_with('.') {
            return Whole::Perhaps;
        }
        let last = before
            .rsplit(|c: char| c.is_whitespace() || "([\"*_".contains(c))
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let initial = last.chars().count() == 1 && before.ends_with(char::is_uppercase);
        // An item's number, as in "**1. Install** it".
        let item = before
            .chars()
            .all(|c| c.is_ascii_digit() || " *_(".contains(c));
        // "a.m", "U.S".
        let letters = last.contains('.') && last.split('.').all(|part| part.chars().count() == 1);
        if initial || item || NEVER.contains(&last.as_str()) {
            Whole::No
        } else if letters || PERHAPS.contains(&last.as_str()) {
            Whole::Perhaps
        } else {
            Whole::Yes
        }
    }

    /// Says what's waiting.
    fn say(&mut self, said: &mut Vec<String>) {
        self.say_to(self.waiting.len(), said);
    }

    /// Says what's waiting up to `at`, and keeps the rest.
    fn say_to(&mut self, at: usize, said: &mut Vec<String>) {
        let rest = self.waiting.split_off(at);
        let text = std::mem::replace(&mut self.waiting, rest);
        self.count = self.waiting.chars().count();
        self.line = self.line.and_then(|line| line.checked_sub(at));
        self.perhaps = None;
        if let Some(piece) = spoken(&text) {
            in_parts(&piece, said);
        }
    }

    /// Says what's waiting up to its last comma, or space, and keeps the rest.
    /// An address, or code, isn't cut: it's waited for a while longer.
    fn say_some(&mut self, said: &mut Vec<String>) {
        let clear = open_from(&self.waiting).unwrap_or(self.waiting.len());
        let clear = self.waiting.get(..clear).unwrap_or_default();
        // The word being written may be an address, if it's the last.
        let clear = clear.trim_end_matches(|c: char| !c.is_whitespace());
        if let Some(at) = cut(clear) {
            self.say_to(at, said);
        } else if self.count >= MOST {
            self.skipping = self.waiting.contains("://");
            self.say(said);
        }
    }
}

/// Where to cut `text`: after its last comma if that's far enough in, or its
/// last space.
fn cut(text: &str) -> Option<usize> {
    let after = |mark: &str| text.rfind(mark).map(|at| at + mark.len());
    [after(", "), after("; ")]
        .into_iter()
        .flatten()
        .max()
        .filter(|at| *at > text.len() / 3)
        .or_else(|| after(" "))
        .filter(|at| !text.get(..*at).unwrap_or_default().trim().is_empty())
}

/// Adds `piece` to what's said, in parts if writing it out made it too long.
fn in_parts(piece: &str, said: &mut Vec<String>) {
    let mut rest = piece;
    while let Some((end, _)) = rest.char_indices().nth(LONGEST) {
        let start = rest.get(..end).unwrap_or_default();
        let (part, after) = rest.split_at(cut(start).unwrap_or(end));
        said.push(String::from(part.trim()));
        rest = after;
    }
    if !rest.trim().is_empty() {
        said.push(String::from(rest.trim()));
    }
}

/// `line` without the marks of a quote, and whether it had any.
fn without_quotes(line: &str) -> (bool, &str) {
    let inner = line.trim_start_matches(|c: char| c == '>' || c.is_whitespace());
    let marks = line.strip_suffix(inner).unwrap_or_default();
    (marks.contains('>'), inner)
}

/// What a line of text is, from its `start`; none if that can't be told yet.
/// `row` is whether the line above may be a table's first row.
fn line(start: &str, whole: bool, row: bool) -> Option<Line> {
    let (quoted, inner) = without_quotes(start);
    if row
        && inner
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':') || c.is_whitespace())
    {
        if !whole {
            return None;
        }
        if inner.contains('-') && inner.contains('|') {
            return Some(Line::Table);
        }
    }
    let Marked {
        number,
        rest,
        new,
        heading,
    } = without_markers(inner);
    if rest.is_empty() || rest.chars().all(|c| "-*_=+# ".contains(c)) {
        return whole.then_some(Line::Nothing);
    }
    if !whole && is_unsure(rest) {
        return None;
    }
    if let Some((mark, long)) = fence(rest) {
        return whole.then_some(Line::Code { mark, long, quoted });
    }
    for (open, close) in [("$$", "$$"), (r"\[", r"\]")] {
        if let Some(inside) = rest.strip_prefix(open) {
            match inside.split_once(close) {
                None if whole => return Some(Line::Formula(Some(close))),
                None => return None,
                Some((_, after)) if !after.contains(char::is_alphanumeric) => {
                    return whole.then_some(Line::Formula(None));
                }
                Some(_) => {}
            }
        }
    }
    let mut text = rest;
    if let Some((name, after)) = rest
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]:"))
    {
        if name.starts_with('^') {
            text = after.trim_start();
        } else if !name.contains(['[', ']']) {
            // Where a link leads, told apart from its words.
            if !whole {
                return None;
            }
            if after.contains("://") {
                return Some(Line::Nothing);
            }
        }
    }
    Some(Line::Text {
        text: format!("{number}{text}"),
        new: new || !number.is_empty(),
        heading,
        quoted,
    })
}

/// A line without what marks it as an item or a heading.
struct Marked<'a> {
    /// The item's number, which is said.
    number: String,
    rest: &'a str,
    new: bool,
    heading: bool,
}

fn without_markers(line: &str) -> Marked<'_> {
    let mut marked = Marked {
        number: String::new(),
        rest: line,
        new: false,
        heading: false,
    };
    loop {
        let text = marked.rest.trim_start();
        marked.rest = text;
        let bullet = [
            "- ", "* ", "+ ", "> ", "\u{2022}", "[ ] ", "[x] ", "[X] ", "-\t", "*\t",
        ]
        .iter()
        .find_map(|marker| text.strip_prefix(marker));
        let under = text.trim_start_matches('#');
        let after = text.trim_start_matches(|c: char| c.is_ascii_digit());
        let number = text.strip_suffix(after).unwrap_or_default();
        if let Some(rest) = bullet {
            marked.rest = rest;
        } else if let Some(rest) = under.strip_prefix(' ').filter(|_| under != text) {
            marked.rest = rest;
            marked.heading = true;
        } else if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
            .filter(|_| marked.number.is_empty() && (1..=9).contains(&number.len()))
        {
            marked.number = format!("{number}. ");
            marked.rest = rest;
        } else {
            return marked;
        }
        marked.new = true;
    }
}

/// Whether `rest`, the start of a line, may yet be marked as something.
fn is_unsure(rest: &str) -> bool {
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let number = after != rest && matches!(after, "" | "." | ")");
    let bracket = rest.starts_with('[')
        && rest
            .split_once(']')
            .is_none_or(|(inside, after)| after.is_empty() || inside.len() <= 2 && after == " ");
    number
        || bracket && rest.len() < LONGEST
        || matches!(rest, "`" | "``" | "~" | "~~" | "$" | "\\")
}

/// The mark and length of the fence `line` opens code with, if it does.
fn fence(line: &str) -> Option<(char, usize)> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let after = line.trim_start_matches(mark);
    let long = line.len() - after.len();
    (long >= 3 && !(mark == '`' && after.contains('`'))).then_some((mark, long))
}

/// Where `line`, a line of text, ends by opening code: before its fence, which
/// is followed by a language at most.
fn opens_late(line: &str) -> Option<(usize, char, usize)> {
    let at = line.rfind("```")?;
    let language = line.get(at + 3..)?.trim_end();
    let before = line.get(..at)?.trim_end_matches('`');
    let long = at + 3 - before.len();
    let is_language = language
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "+#-_.".contains(c));
    (is_language && !before.contains("```")).then_some((before.len(), '`', long))
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
