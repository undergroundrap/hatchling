//! How a sentence of an answer, in Markdown, is said: its words without their
//! marks, and what the English voice misreads written out for it.
//!
//! The rule for what it isn't sure of is to say it all. A word said oddly is
//! heard as odd; one left out, or a minus, isn't missed.

/// What's said in place of a link with no words of its own.
const LINK: &str = "the link on your screen";
/// And in place of a formula that isn't plain.
const FORMULA: &str = "the formula on your screen";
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
/// The tags an answer may have. Anything else in angle brackets is a word.
const TAGS: [&str; 30] = [
    "a",
    "b",
    "blockquote",
    "br",
    "code",
    "del",
    "details",
    "div",
    "em",
    "h1",
    "h2",
    "h3",
    "hr",
    "i",
    "img",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "s",
    "small",
    "span",
    "strong",
    "sub",
    "summary",
    "sup",
    "u",
    "ul",
];
/// An unclosed bracket this far back is only a bracket.
const NEAR: usize = 200;

/// `text`, a sentence of an answer, as it's said; none if there's nothing in it
/// to say.
pub fn spoken(text: &str) -> Option<String> {
    let text = Marks::plain(text);
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut said = String::new();
    for (i, word) in words.iter().enumerate() {
        let before = i.checked_sub(1).and_then(|i| words.get(i)).copied();
        let after = words.get(i + 1).copied();
        let word = said_word(before.unwrap_or_default(), word, after.unwrap_or_default());
        // A full stop left by what was dropped belongs to the word before.
        let mark = word.chars().all(|c| ".,;:!?)".contains(c));
        if !said.is_empty() && !mark {
            said.push(' ');
        }
        if !(said.is_empty() && mark) {
            said.push_str(&word);
        }
    }
    said.contains(char::is_alphanumeric).then_some(said)
}

/// Where in `text` something starts that isn't over by its end: code, a link, a
/// formula. A sentence doesn't end inside one, nor is it cut there.
#[must_use]
pub fn open_from(text: &str) -> Option<usize> {
    let letters: Vec<char> = text.chars().collect();
    let mut at = 0;
    let open = loop {
        let c = *letters.get(at)?;
        let next = letters.get(at + 1).copied();
        at = match c {
            '`' => match code(&letters, at) {
                Some((_, end)) => end,
                None => break at,
            },
            '[' => match matching(&letters, at) {
                None if letters.len() - at < NEAR => break at,
                Some(close) if letters.get(close + 1) == Some(&'(') => {
                    if matching(&letters, close + 1).is_none() {
                        break at;
                    }
                    at + 1
                }
                _ => at + 1,
            },
            '\\' if next == Some('(') => match find(&letters, at, &['\\', ')']) {
                Some(close) => close + 2,
                None => break at,
            },
            '\\' => at + 2,
            _ => at + 1,
        };
    };
    Some(letters.iter().take(open).map(|c| c.len_utf8()).sum())
}

/// The code that starts with the mark at `at`: where its end mark is, and where
/// what's after it starts.
fn code(letters: &[char], at: usize) -> Option<(usize, usize)> {
    let long = run(letters, at);
    let mut end = at + long;
    loop {
        end += letters.get(end..)?.iter().position(|c| *c == '`')?;
        let this = run(letters, end);
        if this == long {
            return Some((end, end + long));
        }
        end += this;
    }
}

/// How many of the letter at `at` there are in a row.
fn run(letters: &[char], at: usize) -> usize {
    let Some(letter) = letters.get(at) else {
        return 0;
    };
    letters
        .iter()
        .skip(at)
        .take_while(|one| *one == letter)
        .count()
}

/// Where the bracket at `at` is closed, with those between it closed too.
fn matching(letters: &[char], at: usize) -> Option<usize> {
    let open = *letters.get(at)?;
    let close = if open == '(' { ')' } else { ']' };
    let mut deep = 0_usize;
    let mut quoted = false;
    for (i, c) in letters.iter().enumerate().skip(at) {
        // A link's title may hold a bracket.
        if *c == '"' && open == '(' {
            quoted = !quoted;
        } else if quoted {
        } else if *c == open {
            deep += 1;
        } else if *c == close {
            deep -= 1;
            if deep == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// Where `what` is in `letters`, from `at`.
fn find(letters: &[char], at: usize, what: &[char]) -> Option<usize> {
    let found = letters
        .get(at..)?
        .windows(what.len())
        .position(|part| part == what)?;
    Some(at + found)
}

/// A sentence's marks, being taken out of it.
struct Marks {
    letters: Vec<char>,
    at: usize,
    /// Where each link's words end, and where what's after its address starts.
    links: Vec<(usize, usize)>,
    out: String,
}

impl Marks {
    /// `text` without its marks, and with its signs as words.
    fn plain(text: &str) -> String {
        let mut marks = Self {
            letters: text.chars().collect(),
            at: 0,
            links: Vec::new(),
            out: String::new(),
        };
        while let Some(c) = marks.peek(0) {
            if let Some((_, after)) = marks.links.pop_if(|(end, _)| *end == marks.at) {
                marks.at = after;
            } else {
                marks.next(c);
            }
        }
        marks.out
    }

    fn peek(&self, by: usize) -> Option<char> {
        self.letters.get(self.at + by).copied()
    }

    fn before(&self) -> Option<char> {
        self.letters.get(self.at.checked_sub(1)?).copied()
    }

    /// The letters from `from` to `to`.
    fn part(&self, from: usize, to: usize) -> String {
        self.letters
            .get(from..to)
            .unwrap_or_default()
            .iter()
            .collect()
    }

    /// Takes `c`, the next letter, with what it starts.
    fn next(&mut self, c: char) {
        match c {
            '`' => self.code(),
            '[' => self.bracket(),
            '!' if self.peek(1) == Some('[') => self.at += 1,
            ']' => self.put(" ", 1),
            '*' => self.star(),
            '_' => self.underscore(),
            '~' if self.peek(1) == Some('~') => self.struck(),
            '<' => self.tag(),
            '&' => self.entity(),
            '$' | '\\' => self.formula(c),
            '-' => self.hyphen(),
            _ => self.sign(c),
        }
    }

    /// Adds `text` in place of the next `long` letters.
    fn put(&mut self, text: &str, long: usize) {
        self.out.push_str(text);
        self.at += long;
    }

    fn code(&mut self) {
        let long = run(&self.letters, self.at);
        let Some((close, end)) = code(&self.letters, self.at) else {
            self.at += long;
            return;
        };
        let inside = self.part(self.at + long, close);
        self.out.push_str(&said_code(inside.trim()));
        self.at = end;
    }

    /// A link is said by its words, and a note's number isn't said.
    fn bracket(&mut self) {
        let Some(close) = matching(&self.letters, self.at) else {
            self.put(" ", 1);
            return;
        };
        let words = self.part(self.at + 1, close);
        let note = words.starts_with('^')
            || !words.is_empty()
                && words
                    .chars()
                    .all(|c| c.is_ascii_digit() || ", -".contains(c));
        let next = self.letters.get(close + 1);
        let address = matches!(next, Some('(' | '['))
            .then(|| matching(&self.letters, close + 1))
            .flatten();
        if note && next != Some(&'(') {
            let attached = self.before().is_some_and(|c| !c.is_whitespace());
            if attached || words.starts_with('^') {
                self.at = close + 1;
            } else {
                self.put(" ", 1);
            }
        } else {
            if let Some(end) = address {
                self.links.push((close, end + 1));
            }
            self.put(if address.is_some() { "" } else { " " }, 1);
        }
    }

    /// Stars are for style, but for a sum's.
    fn star(&mut self) {
        let long = run(&self.letters, self.at);
        let before = self.before();
        let after = self.peek(long);
        let digits =
            before.is_some_and(|c| c.is_ascii_digit()) && after.is_some_and(|c| c.is_ascii_digit());
        let alone = before.is_none_or(char::is_whitespace) && after.is_none_or(char::is_whitespace);
        let said = match long {
            1 if digits => " times ",
            2 if digits => " to the power of ",
            // Between two words, which tell if it's a sum.
            1 if alone => "*",
            _ => "",
        };
        self.put(said, long);
    }

    /// A line under is a mark at a word's edge, and a letter inside it.
    fn underscore(&mut self) {
        let long = run(&self.letters, self.at);
        let inside = self.before().is_some_and(char::is_alphanumeric)
            && self.peek(long).is_some_and(char::is_alphanumeric);
        self.put(if inside { "_" } else { "" }, long);
    }

    /// What's struck out isn't said.
    fn struck(&mut self) {
        self.at =
            find(&self.letters, self.at + 2, &['~', '~']).map_or(self.at + 2, |close| close + 2);
    }

    fn tag(&mut self) {
        let close = find(&self.letters, self.at, &['>']);
        let inside = close.map(|close| self.part(self.at + 1, close));
        let name = inside.as_deref().map(|inside| {
            let inside = inside.trim_start_matches('/').trim_end_matches('/').trim();
            inside
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_lowercase()
        });
        match (close, inside, name) {
            (Some(close), Some(inside), Some(name))
                if TAGS.contains(&name.as_str()) || inside.starts_with("!--") =>
            {
                self.put(" ", close + 1 - self.at);
            }
            // An address, or a name to fill in.
            (Some(close), Some(inside), _)
                if !inside.is_empty() && !inside.contains(char::is_whitespace) =>
            {
                self.put(&format!(" {inside} "), close + 1 - self.at);
            }
            _ => {
                let next = self.peek(1);
                match next {
                    Some('=') => self.put(" at most ", 2),
                    Some('-') => self.put(" from ", 2),
                    _ if self.compares() => self.put(" less than ", 1),
                    _ => self.put(" ", 1),
                }
            }
        }
    }

    /// Whether the sign here is between numbers, or the letters for them.
    fn compares(&self) -> bool {
        let mut after = self.letters.iter().skip(self.at + 1);
        let mut next = after.by_ref().skip_while(|c| c.is_whitespace());
        let first = next.next();
        let letter = next.next().is_none_or(|c| !c.is_alphanumeric());
        first.is_some_and(|c| {
            c.is_ascii_digit() || "$~-.".contains(*c) || c.is_alphabetic() && letter
        })
    }

    fn entity(&mut self) {
        let end = (self.at + 8).min(self.letters.len());
        let text = self.part(self.at, end);
        let (said, long) = [
            ("&nbsp;", " "),
            ("&amp;", "&"),
            ("&lt;", " less than "),
            ("&gt;", " more than "),
            ("&quot;", "\""),
            ("&#39;", "'"),
        ]
        .into_iter()
        .find(|(entity, _)| text.starts_with(entity))
        .map_or(("&", 1), |(entity, said)| (said, entity.len()));
        self.put(said, long);
    }

    /// A formula, or a price, or a letter marked as only itself.
    fn formula(&mut self, c: char) {
        let next = self.peek(1);
        if c == '\\' {
            match next {
                Some(open @ ('(' | '[')) => {
                    let end = if open == '(' { ')' } else { ']' };
                    if let Some(close) = find(&self.letters, self.at, &['\\', end]) {
                        let inside = self.part(self.at + 2, close);
                        self.put(&said_formula(&inside), close + 2 - self.at);
                        return;
                    }
                    self.put(" ", 2);
                }
                Some(next) if next.is_ascii_punctuation() && next != '\\' => {
                    let mark = matches!(next, '*' | '_' | '`' | '[' | ']' | '~');
                    self.put(if mark { " " } else { "" }, 1);
                    self.at += usize::from(mark);
                }
                _ => self.put("\\", 1),
            }
            return;
        }
        // Closed by one with no space before it, nor a number after: not the
        // next price.
        let close = find(&self.letters, self.at + 1, &['$']).filter(|close| {
            let last = self.letters.get(close - 1);
            let after = self.letters.get(close + 1);
            next.is_some_and(|c| !c.is_whitespace())
                && close - self.at > 1
                && last.is_some_and(|c| !c.is_whitespace())
                && !after.is_some_and(char::is_ascii_digit)
        });
        if let Some(close) = close {
            let inside = self.part(self.at + 1, close);
            self.put(&said_formula(&inside), close + 1 - self.at);
        } else {
            self.put("$", 1);
        }
    }

    /// A hyphen before a number, and after no word, is a minus; and one that's
    /// part of an arrow is dropped with it.
    fn hyphen(&mut self) {
        let starts = self
            .before()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '=' | '*'));
        match self.peek(1) {
            Some('>') => self.put(" to ", 2),
            Some(c) if starts && c.is_ascii_digit() => self.put("minus ", 1),
            _ => self.put("-", 1),
        }
    }

    /// Any other letter: as it is, as a word, or as a space if it's a picture.
    fn sign(&mut self, c: char) {
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        let word = match c {
            '=' if self.peek(1) == Some('>') => {
                self.put(" to ", 2);
                return;
            }
            '>' if self.peek(1) == Some('=') => {
                self.put(" at least ", 2);
                return;
            }
            '#' if digit(self.peek(1)) && self.before().is_none_or(|c| " (".contains(c)) => {
                let named = ["pr", "issue", "request"];
                let last = self.out.split_whitespace().next_back().unwrap_or_default();
                if named.contains(&last.to_lowercase().as_str()) {
                    ""
                } else {
                    "number "
                }
            }
            '>' if self.compares() => " more than ",
            '\u{d7}' if digit(self.before()) && digit(self.peek(1)) => " by ",
            '\u{2013}' if digit(self.before()) && digit(self.peek(1)) => " to ",
            '\u{2212}' => " minus ",
            '\u{d7}' => " times ",
            '\u{f7}' => " divided by ",
            '\u{b1}' => " plus or minus ",
            '\u{2264}' => " at most ",
            '\u{2265}' => " at least ",
            '\u{2260}' => " not equal to ",
            '\u{2248}' => " about ",
            '\u{221a}' => " the square root of ",
            '\u{221e}' => " infinity ",
            // `>` is a way through menus, when it's not between numbers.
            '>' | '\u{2192}' | '\u{21d2}' | '\u{27a1}' => " to ",
            '\u{2190}' => " from ",
            '\u{b2}' => " squared",
            '\u{b3}' => " cubed",
            '\u{bd}' if digit(self.before()) => " and a half",
            '\u{bd}' => "one half",
            '\u{3002}' => ". ",
            '\u{ff01}' => "! ",
            '\u{ff1f}' => "? ",
            '\u{3001}' | '\u{ff0c}' => ", ",
            // After a name, they're its answer. Elsewhere they're for looks.
            '\u{2705}' | '\u{2713}' | '\u{2714}' if self.out.trim_end().ends_with([':', '=']) => {
                " yes "
            }
            '\u{274c}' | '\u{2717}' | '\u{2718}' if self.out.trim_end().ends_with([':', '=']) => {
                " no "
            }
            '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{fe0e}' | '\u{fe0f}' | '\u{feff}' => "",
            _ if c.is_control() || c >= '\u{2190}' && !c.is_alphanumeric() => " ",
            _ => {
                self.out.push(c);
                self.at += 1;
                return;
            }
        };
        self.put(word, 1);
    }
}

/// What's said of `code` in a sentence.
fn said_code(code: &str) -> String {
    let starts = code.starts_with(['/', '~']) || code.get(1..3) == Some(":\\");
    let alone = starts && !code.contains(" -") && !code.contains(" /");
    if let Some(name) = alone.then(|| file(code)).flatten() {
        return name;
    }
    let letters: Vec<char> = code.chars().collect();
    let mut said = String::new();
    for (i, c) in letters.iter().enumerate() {
        let near = |at: Option<usize>| at.and_then(|at| letters.get(at)).copied();
        let before = near(i.checked_sub(1));
        let after = near(i.checked_add(1));
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        match c {
            '*' if before == Some('*') => {}
            '*' if digit(before) && digit(after) => said.push_str(" times "),
            '*' if digit(before) && after == Some('*') => said.push_str(" to the power of "),
            '*' if before.is_none_or(char::is_whitespace)
                && after.is_none_or(char::is_whitespace)
                && digit(near(i.checked_sub(2)))
                && digit(near(i.checked_add(2))) =>
            {
                said.push_str("times");
            }
            '*' => said.push_str(" star "),
            '[' | ']' => said.push(' '),
            '\u{2212}' => said.push_str(" minus "),
            _ if c.is_control() || *c >= '\u{2190}' && !c.is_alphanumeric() => said.push(' '),
            _ => said.push(*c),
        }
    }
    said
}

/// What's said of a formula in a sentence, if it's one of plain signs.
fn said_formula(formula: &str) -> String {
    if formula.contains(['\\', '{', '&']) {
        return String::from(FORMULA);
    }
    let mut said = String::new();
    let mut rest = formula;
    while let Some((before, after)) = rest.split_once('^') {
        said.push_str(before);
        let (power, long) = match after.chars().next() {
            Some('2') => (" squared ", 1),
            Some('3') => (" cubed ", 1),
            _ => (" to the power of ", 0),
        };
        said.push_str(power);
        rest = after.get(long..).unwrap_or_default();
    }
    said.push_str(rest);
    Marks::plain(&said.replace('_', " "))
}

/// `word` as it's said, between the words `before` and `after` it.
fn said_word(before: &str, word: &str, after: &str) -> String {
    let sum = |word: &str| {
        starts_number(word) || word.trim_end_matches(['.', ',', ')', '?', '!']).len() == 1
    };
    if word == "*" {
        let times = sum(before) && sum(after);
        return String::from(if times { "times" } else { "" });
    }
    let clock = |word: &str| word.contains(':') && starts_number(word);
    if word == "\u{2013}" && starts_number(before) && starts_number(after)
        || word == "-" && clock(before) && clock(after)
    {
        return String::from("to");
    }
    // What's round it stays: a bracket, a comma, the full stop.
    let inner = word.trim_start_matches(['(', '"', '\'', '\u{201c}', '\u{2018}']);
    let core = inner.trim_end_matches([
        ')', '"', '\'', ',', ';', ':', '!', '?', '.', '\u{201d}', '\u{2019}',
    ]);
    let open = word.strip_suffix(inner).unwrap_or_default();
    let close = inner.strip_prefix(core).unwrap_or_default();
    let dated = starts_number(before) || starts_number(after);
    if let Some(long) = long_form(before, core, dated) {
        // The full stop was the short form's own, unless it ends the sentence.
        let close = match close.strip_prefix('.') {
            Some(rest) if !after.is_empty() => rest,
            _ => close,
        };
        return format!("{open}{long}{close}");
    }
    let said = if core.contains("://") || core.starts_with("www.") {
        Some(String::from(LINK))
    } else {
        day(core)
            .or_else(|| part_of(before, core))
            .or_else(|| time(before, core, after))
            .or_else(|| file(core))
            .or_else(|| {
                core.strip_prefix('~')
                    .filter(|number| starts_number(number.trim_start_matches('$')))
                    .map(|number| format!("about {number}"))
            })
    };
    said.map_or_else(|| String::from(word), |said| format!("{open}{said}{close}"))
}

/// Whether `word` starts with a number, bracketed or not.
fn starts_number(word: &str) -> bool {
    word.trim_start_matches('(')
        .starts_with(|c: char| c.is_ascii_digit())
}

/// The whole words for a short form the voice misreads. `dated` is whether
/// there's a number beside it, which tells the month from the name Jan, and
/// from Mar.
fn long_form(before: &str, word: &str, dated: bool) -> Option<&'static str> {
    Some(match word {
        "e.g" | "eg" => "for example",
        "i.e" => "that is",
        "w/" => "with",
        "w/o" => "without",
        "1/2" if before.chars().all(|c| c.is_ascii_digit()) && !before.is_empty() => "and a half",
        "1/2" if !is_counted(before) => "one half",
        "Sept" => "September",
        "Jan" | "Mar" if !dated => return None,
        _ if word.len() == 3 => MONTHS
            .into_iter()
            .find(|month| *month != word && month.starts_with(word))?,
        _ => return None,
    })
}

/// Whether `word` is one of so many: step 1/2 isn't a half.
fn is_counted(word: &str) -> bool {
    let word = word.to_lowercase();
    ["step", "part", "page", "phase", "day", "chunk"].contains(&word.as_str())
}

/// `2/5` after what's counted: "step 2 of 5".
fn part_of(before: &str, word: &str) -> Option<String> {
    let (this, all) = word.split_once('/')?;
    let number = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    (is_counted(before) && number(this) && number(all)).then(|| format!("{this} of {all}"))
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

/// A time on the 24-hour clock, on the 12-hour one. One before one in the
/// afternoon keeps its numbers: `9:30` may be either, or how far into a film.
fn time(before: &str, word: &str, after: &str) -> Option<String> {
    let (hour, minute) = word.split_once(':')?;
    let digits = |part: &str| part.len() == 2 && part.chars().all(|c| c.is_ascii_digit());
    let shape = |word: &str| {
        let word = word.to_lowercase();
        ["ratio", "aspect", "screen", "display", "monitor"].contains(&word.as_str())
    };
    if !digits(hour) || !digits(minute) || minute >= "60" || shape(before) || shape(after) {
        return None;
    }
    let after = after.to_lowercase().replace('.', "");
    let told = ["am", "pm"].contains(&after.trim_end_matches([',', ')', ';', '?', '!']));
    match hour.parse::<u8>().ok()? {
        0 if !told => Some(format!("12:{minute} AM")),
        hour @ 1..=9 => Some(format!("{hour}:{minute}")),
        hour @ 13..=23 if !told => Some(format!("{}:{minute} PM", hour - 12)),
        _ => None,
    }
}

/// The last name in a file's path, which is what a person would say. Only what
/// can't be words with a slash between them, as `yes/no/maybe` or `km/h`, nor
/// names, as `Express/Node.js`.
fn file(word: &str) -> Option<String> {
    let parts: Vec<&str> = word
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let (first, last) = (parts.first()?, parts.last()?);
    if !word.contains(['/', '\\']) || !last.contains(char::is_alphanumeric) {
        return None;
    }
    let rooted = ["~/", "./", "../"]
        .iter()
        .any(|root| word.starts_with(root))
        || word.get(1..3) == Some(":\\")
        || word.starts_with('/') && parts.len() > 1;
    let ending = last
        .rsplit_once('.')
        .is_some_and(|(_, ending)| ending.starts_with(|c: char| c.is_ascii_alphabetic()));
    let name = |part: &str| part.starts_with(char::is_uppercase);
    // `.png/.wav`, `index.ts/index.tsx`.
    let names = first.contains('.') || parts.len() == 2 && name(first) && name(last);
    (rooted || !names && (ending || word.ends_with('/') && parts.len() > 1))
        .then(|| String::from(*last))
}

#[cfg(test)]
#[path = "saying_tests.rs"]
mod tests;
