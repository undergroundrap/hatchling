//! An answer as it's written, turned into what's said aloud: a sentence at a
//! time, as soon as each is whole.
//!
//! Code, tables and links aren't read out: it says they're on the screen. A few
//! things the English voice misreads are written out for it ([`said_word`]);
//! the rest it reads well as they are.

/// The longest piece said at once, in letters: past it, what there is so far is
/// said, so an answer with no full stop isn't waited for to its end.
const LONGEST: usize = 300;
/// What's said in place of code, once for each piece of it.
const CODE: &str = "The code is on your screen.";
/// And in place of a table.
const TABLE: &str = "The table is on your screen.";
/// And in place of a link with no words of its own.
const LINK: &str = "the link on your screen";
/// Short forms with a full stop that doesn't end a sentence.
const SHORT: [&str; 24] = [
    "dr", "mr", "mrs", "ms", "prof", "st", "vs", "e.g", "i.e", "approx", "fig", "no", "jan", "feb",
    "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// What the line being read is part of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Text,
    Code,
    Table,
}

/// Reads one answer.
pub struct Reader {
    /// What has come and hasn't been said.
    waiting: String,
    /// Whether `waiting` starts a line.
    fresh: bool,
    part: Part,
}

impl Default for Reader {
    fn default() -> Self {
        Self {
            waiting: String::new(),
            fresh: true,
            part: Part::Text,
        }
    }
}

impl Reader {
    /// Takes the next of the answer, however it was cut, and gives what can be
    /// said now.
    pub fn push(&mut self, text: &str) -> Vec<String> {
        let mut said = Vec::new();
        for c in text.chars() {
            if c == '\n' {
                self.end_line(&mut said);
                continue;
            }
            // A sentence is over once there's space after it: "3." may be "3.5".
            if c.is_whitespace() && self.in_text() && self.is_whole() {
                self.say(&mut said);
            }
            self.waiting.push(c);
            if self.waiting.chars().count() >= LONGEST && self.in_text() {
                self.say_some(&mut said);
            }
        }
        said
    }

    /// The answer is over: gives what's left of it.
    pub fn finish(&mut self) -> Vec<String> {
        let mut said = Vec::new();
        self.end_line(&mut said);
        *self = Self::default();
        said
    }

    /// Whether what's waiting is known to be plain text, rather than the start
    /// of code or a table.
    fn in_text(&self) -> bool {
        let start = self.waiting.trim_start();
        self.part != Part::Code
            && !(self.fresh
                && (start.starts_with('|') || start.starts_with("```") || start.starts_with("~~~")))
    }

    fn end_line(&mut self, said: &mut Vec<String>) {
        let line = self.waiting.trim();
        let fence = self.fresh && (line.starts_with("```") || line.starts_with("~~~"));
        let was = self.part;
        if was == Part::Code {
            if fence {
                self.part = Part::Text;
            }
            self.waiting.clear();
        } else if fence {
            self.part = Part::Code;
            said.push(String::from(CODE));
            self.waiting.clear();
        } else if self.fresh && line.starts_with('|') {
            self.part = Part::Table;
            if was != Part::Table {
                said.push(String::from(TABLE));
            }
            self.waiting.clear();
        } else {
            self.part = Part::Text;
            self.say(said);
        }
        self.fresh = true;
    }

    /// Whether what's waiting is a whole sentence.
    fn is_whole(&self) -> bool {
        let text = self
            .waiting
            .trim_end_matches(['"', '\'', ')', '*', '_', '\u{201d}', '\u{2019}']);
        // Not inside code, or the words of a link.
        let count = |c: char| self.waiting.chars().filter(|one| *one == c).count();
        if count('`') % 2 == 1 || count('[') > count(']') {
            return false;
        }
        if text.ends_with(['!', '?', '\u{2026}']) {
            return true;
        }
        let Some(before) = text.strip_suffix('.') else {
            return false;
        };
        let last = before
            .rsplit(|c: char| c.is_whitespace() || "(\"*_".contains(c))
            .next()
            .unwrap_or_default();
        let initial = last.chars().count() == 1 && last.chars().all(char::is_uppercase);
        let item = self.fresh && before.trim().chars().all(|c| c.is_ascii_digit());
        !(initial || item || SHORT.contains(&last.to_lowercase().as_str()))
    }

    /// Says what's waiting.
    fn say(&mut self, said: &mut Vec<String>) {
        let text = std::mem::take(&mut self.waiting);
        said.extend(spoken(&text, self.fresh));
        self.fresh = false;
    }

    /// Says what's waiting up to its last comma, or space, and keeps the rest.
    fn say_some(&mut self, said: &mut Vec<String>) {
        let at = [", ", "; ", " "]
            .iter()
            .find_map(|mark| self.waiting.rfind(mark).map(|at| at + mark.len()))
            .unwrap_or(self.waiting.len());
        let rest = self.waiting.split_off(at);
        self.say(said);
        self.waiting = rest;
    }
}

/// `text`, a sentence of an answer and whether it starts a line, as it's said;
/// none if there's nothing in it to say.
fn spoken(text: &str, fresh: bool) -> Option<String> {
    let text = if fresh { without_marker(text) } else { text };
    let text = without_links(text);
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut said: Vec<String> = Vec::new();
    for (i, word) in words.iter().enumerate() {
        let before = i.checked_sub(1).and_then(|i| words.get(i)).copied();
        let after = words.get(i + 1).copied();
        let word = said_word(before.unwrap_or_default(), word, after.unwrap_or_default());
        if !word.is_empty() {
            said.push(word);
        }
    }
    let said = said.join(" ");
    said.contains(char::is_alphanumeric).then_some(said)
}

/// `text` without what marks it as a heading, a quote or an item of a list.
fn without_marker(text: &str) -> &str {
    let mut text = text.trim_start();
    loop {
        let rest = ["- ", "* ", "+ ", "> ", "[ ] ", "[x] "]
            .iter()
            .find_map(|marker| text.strip_prefix(marker))
            .or_else(|| text.trim_start_matches('#').strip_prefix(' '));
        match rest {
            Some(rest) => text = rest.trim_start(),
            None => return text,
        }
    }
}

/// `text` with each `[words](address)` as its words alone.
fn without_links(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('[') {
        let link = after
            .split_once("](")
            .filter(|(words, _)| !words.contains('['))
            .and_then(|(words, after)| Some((words, after.split_once(')')?.1)));
        if let Some((words, after)) = link {
            out.push_str(before.strip_suffix('!').unwrap_or(before));
            out.push_str(words);
            rest = after;
        } else {
            out.push_str(before);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// `word` as it's said, between the words `before` and `after` it.
fn said_word(before: &str, word: &str, after: &str) -> String {
    match word {
        "\u{2192}" | "->" | "=>" => return String::from("to"),
        "*" if starts_number(before) && starts_number(after) => return String::from("times"),
        _ => {}
    }
    let word = word.replace("~~", "");
    let word: String = word.chars().filter(|c| is_said(*c)).collect();
    let word = word.trim_matches('_');
    // What's round it stays: a bracket, a comma, the full stop.
    let inner = word.trim_start_matches(['(', '"', '\'', '<', '\u{201c}', '\u{2018}']);
    let core = inner.trim_end_matches([
        ')', '"', '\'', '>', ',', ';', ':', '!', '?', '.', '\u{201d}', '\u{2019}',
    ]);
    let open = word
        .strip_suffix(inner)
        .unwrap_or_default()
        .replace('<', "");
    let close = inner
        .strip_prefix(core)
        .unwrap_or_default()
        .replace('>', "");
    let dated = starts_number(before) || starts_number(after);
    if let Some(long) = long_form(core, dated) {
        // The full stop was the short form's own, unless it ends the sentence.
        let close = match close.strip_prefix('.') {
            Some(rest) if !after.is_empty() => rest,
            _ => &close,
        };
        return format!("{open}{long}{close}");
    }
    let said = if core.contains("://") || core.starts_with("www.") {
        Some(String::from(LINK))
    } else {
        day(core)
            .or_else(|| time(core, after))
            .or_else(|| file(core))
            .or_else(|| {
                core.strip_prefix('~')
                    .filter(|number| starts_number(number))
                    .map(|number| format!("about {number}"))
            })
    };
    said.map_or_else(|| String::from(word), |said| format!("{open}{said}{close}"))
}

/// Whether `c` is said, or tells the voice how: not a mark of the text's
/// style, nor a picture.
fn is_said(c: char) -> bool {
    !matches!(c, '*' | '`' | '[' | ']' | '\u{200d}')
        && (c < '\u{2190}' || c.is_alphanumeric())
        && !c.is_control()
}

/// Whether `word` starts with a number, bracketed or not.
fn starts_number(word: &str) -> bool {
    word.trim_start_matches('(')
        .starts_with(|c: char| c.is_ascii_digit())
}

/// The whole words for a short form the voice misreads. `dated` is whether
/// there's a number beside it, which tells the month from the name Jan, and
/// from Mar.
fn long_form(word: &str, dated: bool) -> Option<&'static str> {
    Some(match word {
        "e.g" | "eg" => "for example",
        "i.e" => "that is",
        "1/2" => "one half",
        "Sept" => "September",
        "Jan" | "Mar" if !dated => return None,
        _ if word.len() == 3 => MONTHS
            .into_iter()
            .find(|month| *month != word && month.starts_with(word))?,
        _ => return None,
    })
}

/// A day written `2026-12-23`, as it's said.
fn day(word: &str) -> Option<String> {
    let mut parts = word.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    let digits =
        |part: &str, long: usize| part.len() == long && part.chars().all(|c| c.is_ascii_digit());
    if parts.next().is_some() || !digits(year, 4) || !digits(month, 2) || !digits(day, 2) {
        return None;
    }
    let month = MONTHS.get(month.parse::<usize>().ok()?.checked_sub(1)?)?;
    let day = day
        .parse::<u8>()
        .ok()
        .filter(|day| (1..=31).contains(day))?;
    Some(format!("{month} {day}, {year}"))
}

/// A time on the 24-hour clock, on the 12-hour one. `9:30` is left as it is:
/// it may be either.
fn time(word: &str, after: &str) -> Option<String> {
    let (hour, minute) = word.split_once(':')?;
    let digits = |part: &str| part.len() == 2 && part.chars().all(|c| c.is_ascii_digit());
    if !digits(hour)
        || !digits(minute)
        || after.to_lowercase().starts_with(['a', 'p']) && {
            let after = after.to_lowercase().replace('.', "");
            after.starts_with("am") || after.starts_with("pm")
        }
    {
        return None;
    }
    let hour = hour.parse::<u8>().ok()?;
    match hour {
        0 => Some(format!("12:{minute} AM")),
        1..=9 => Some(format!("{hour}:{minute} AM")),
        13..=23 => Some(format!("{}:{minute} PM", hour - 12)),
        _ => None,
    }
}

/// The last name in a file's path, which is what a person would say. Not a
/// word with a slash, as `and/or` or `km/h`, nor a date or a fraction.
fn file(word: &str) -> Option<String> {
    let parts: Vec<&str> = word
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let last = parts.last()?;
    let slashes = word.chars().filter(|c| matches!(c, '/' | '\\')).count();
    let named = last.trim_start_matches('.').contains('.') || last.starts_with('.');
    let numbers = parts
        .iter()
        .all(|part| part.chars().all(|c| c.is_ascii_digit()));
    (!numbers && (slashes > 1 || slashes == 1 && (named || word.starts_with(['/', '~', '.']))))
        .then(|| String::from(*last))
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
