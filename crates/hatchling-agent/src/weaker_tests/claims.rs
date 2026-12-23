//! What a check claims, whichever way it's written (#935).
//!
//! `assert_eq!(v, vec![])` and `assert!(v.is_empty())` claim the same thing,
//! and `assert!(!v.is_empty())` its opposite. Knowing that keeps the note
//! from calling the first pair looser, and gives the second words of its
//! own. What isn't known here is told apart by its words alone.

use std::ops::Range;

use super::{Call, Language, Part, Parts, is_called, is_exact};

/// The things a check can claim of what it's given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Form {
    /// What its own name says, and no more is known of.
    #[default]
    Other,
    /// It's true.
    True,
    /// It's this value.
    Equal,
    /// This is a part of it.
    Part,
    /// There's nothing in it.
    Empty,
    /// It's an `Ok` that holds nothing.
    Fine,
    /// It was called this many times.
    Called,
}

/// What a check claims.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Claim {
    form: Form,
    of: String,
    /// The value, the part or the number of times. For nothing, how that's
    /// written, `[]` or `{}`, or how else it's asked for.
    with: String,
    /// Whether it claims that this isn't so.
    turned: bool,
}

/// How Python's `not a` asks for nothing: `None` and `False` will do too.
const ANY_FALSE: &str = "false";

impl Claim {
    const fn new(form: Form, of: String, with: String, turned: bool) -> Self {
        Self {
            form,
            of,
            with,
            turned,
        }
    }

    /// Whether the two claim the same thing, or are as exact as each other:
    /// one value given up for another isn't looser.
    pub(super) fn is_as_exact_as(&self, other: &Self) -> bool {
        let exact = matches!(self.form, Form::Fine | Form::Called);
        self == other || (exact && self.form == other.form && !self.turned && !other.turned)
    }

    /// Whether one claims what the other says isn't so.
    pub(super) fn is_opposite_of(&self, other: &Self) -> bool {
        // A list isn't an object, though there's nothing in either.
        let written = |claim: &Self| !matches!(claim.with.as_str(), "" | ANY_FALSE);
        let nothing = self.form == Form::Empty && !(written(self) && written(other));
        let same =
            self.form == other.form && self.of == other.of && (nothing || self.with == other.with);
        same && self.turned != other.turned && !self.of.is_empty()
    }

    /// Whether both say how many times the same thing was called, and not
    /// the same number.
    pub(super) fn counts_other_than(&self, other: &Self) -> bool {
        let counts = |claim: &Self| claim.form == Form::Called && !claim.turned;
        let same = self.of == other.of && !self.of.is_empty();
        same && counts(self) && counts(other) && self.with != other.with
    }

    fn is_with_none(&self) -> bool {
        self.form == Form::Equal && matches!(self.with.as_str(), "None" | "null" | "undefined")
    }

    /// Whether it says that something is none, or that nothing is in it: one
    /// exact value, whatever way that's asked for.
    pub(super) fn is_one_value(&self) -> bool {
        let nothing = self.form == Form::Empty && self.with != ANY_FALSE;
        (nothing || self.is_with_none()) && !self.turned
    }

    /// What it's about.
    pub(super) fn thing(&self) -> &str {
        &self.of
    }

    /// What this check asks to be a part of what it's given, without its
    /// quote marks.
    pub(super) fn part(&self) -> Option<&str> {
        let part = self.with.trim().trim_matches(['"', '`']);
        (self.form == Form::Part && !self.turned).then_some(part)
    }

    /// Whether this one only asks for something to be there, of what the
    /// other asks a part of.
    pub(super) fn asks_for_any_of(&self, other: &Self) -> bool {
        let any = match self.form {
            Form::True => !self.turned,
            Form::Empty => self.turned,
            Form::Equal => self.turned && self.is_with_none(),
            Form::Other | Form::Part | Form::Fine | Form::Called => false,
        };
        any && self.of == other.of && !self.of.is_empty()
    }
}

/// A comparison of two things.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Compares {
    Equal,
    In,
    More,
    AtLeast,
    Less,
}

/// The name of a check without its `not`, and whether it had one.
fn without_not(name: &str) -> (String, bool) {
    let pair = match name {
        "assertFalse" => "assertTrue",
        "isFalse" => "isTrue",
        "toBeFalsy" => "toBeTruthy",
        "toBeDefined" => "toBeUndefined",
        "isDefined" => "isUndefined",
        "doesNotThrow" => "throws",
        "doesNotReject" => "rejects",
        "doesNotMatch" => "match",
        _ => "",
    };
    if !pair.is_empty() {
        return (pair.to_owned(), true);
    }
    if let Some(start) = name.strip_suffix("_ne") {
        return (format!("{start}_eq"), true);
    }
    // `notEqual`, and `assertNotEqual` or `isNotNull`.
    if let Some(rest) = name.strip_prefix("not") {
        let mut rest = rest.chars();
        if let Some(first) = rest.next().filter(|first| first.is_uppercase()) {
            return (first.to_lowercase().chain(rest).collect::<String>(), true);
        }
    }
    for (not, plain) in [("Not", ""), ("_not_", "_")] {
        if name.contains(not) {
            return (name.replacen(not, plain, 1), true);
        }
    }
    (name.to_owned(), false)
}

/// Whether a value written like this has nothing in it.
fn is_nothing(language: Language, value: &str) -> bool {
    let value = value.replace(' ', "");
    let value = value.trim_start_matches('&');
    if matches!(value, "[]" | "\"\"") {
        return true;
    }
    match language {
        Language::Rust => {
            let made = value.strip_suffix("::new()").unwrap_or_default();
            let kind = made.split("::").next().unwrap_or_default();
            value == "vec![]"
                || (!made.contains('(')
                    && matches!(
                        kind,
                        "Vec"
                            | "String"
                            | "HashMap"
                            | "HashSet"
                            | "BTreeMap"
                            | "BTreeSet"
                            | "VecDeque"
                    ))
        }
        Language::Python => matches!(
            value,
            "{}" | "()" | "list()" | "dict()" | "set()" | "tuple()"
        ),
        Language::Script => value == "{}",
    }
}

impl Parts {
    /// The text of a piece, as a check's own is.
    pub(super) fn text(&self, range: Range<usize>) -> String {
        let mut text = String::new();
        for at in range {
            match self.0.get(at) {
                Some(Part::Word(word)) => {
                    text.push(' ');
                    text.push_str(word);
                }
                Some(Part::Value(value)) => text.push_str(value),
                Some(Part::Sign(',')) if self.closing(at + 1) => {}
                Some(Part::Sign(sign)) => text.push(*sign),
                Some(Part::End) | None => {}
            }
        }
        text
    }

    /// Without the line ends around it.
    fn trimmed(&self, mut range: Range<usize>) -> Range<usize> {
        let said = |at: &usize| self.0.get(*at) != Some(&Part::End);
        let start = range.clone().find(said).unwrap_or(range.end);
        let end = range.rfind(said).map_or(start, |last| last + 1);
        start..end
    }

    /// The arguments of the call that opens at `open`, whose last ends at
    /// `end`: the first two.
    fn arguments(&self, open: usize, end: usize) -> (Range<usize>, Range<usize>) {
        let first = self.comma(open, end).unwrap_or(end);
        let second = self.comma(first, end).unwrap_or(end);
        (open + 1..first, first + 1..second)
    }

    /// What the check says.
    pub(super) fn claim(&self, language: Language, call: &Call, message: &Range<usize>) -> Claim {
        let (first, second) = self.arguments(call.open, message.start);
        if call.chained {
            return self.expected(language, call, first);
        }
        let name = self.word(call.at).unwrap_or_default();
        let kind = self
            .word(call.at + 2)
            .filter(|_| language == Language::Script && self.sign(call.at + 1, '.'));
        let (name, turned) = without_not(kind.unwrap_or(name));
        match name.as_str() {
            "assert" | "assertTrue" | "ok" | "isOk" | "isTrue" | "prop_assert" => {
                self.holds(language, first, turned)
            }
            "assertIsNone" => self.is_the_value(first, "None", turned),
            "isNull" => self.is_the_value(first, "null", turned),
            "isUndefined" => self.is_the_value(first, "undefined", turned),
            "assertIn" => Claim::new(Form::Part, self.text(second), self.text(first), turned),
            "include" | "includes" => {
                Claim::new(Form::Part, self.text(first), self.text(second), turned)
            }
            "assert_called" => {
                let of = self.text(self.owned_by(call.at));
                Claim::new(Form::Called, of, String::from("0"), !turned)
            }
            "assert_called_once" => {
                let of = self.text(self.owned_by(call.at));
                Claim::new(Form::Called, of, String::from("1"), turned)
            }
            _ if is_exact(&name) && !is_called(&name) => {
                self.equal(language, first, second, turned)
            }
            _ => {
                // Whose it is: of a mock, that's what the check is about.
                let owner = if language == Language::Python && name.contains('_') {
                    self.text(self.owned_by(call.at))
                } else {
                    String::new()
                };
                let given = self.text(call.open..message.start);
                Claim::new(Form::Other, format!("{owner} {name}"), given, turned)
            }
        }
    }

    /// What `expect(…)` says of its argument, in the calls after it.
    fn expected(&self, language: Language, call: &Call, given: Range<usize>) -> Claim {
        let mut at = self.closes(call.open).unwrap_or(call.end);
        let (mut turned, mut between) = (false, String::new());
        let mut last = None;
        while at < call.end {
            let word = self.word(at + 1).unwrap_or_default();
            if word == "not" {
                turned = !turned;
            } else if let Some((before, _)) = last.replace((word, at + 2)) {
                between.push_str(before);
            }
            at = self.closes(at + 2).unwrap_or(at + 2);
        }
        let (name, open) = last.unwrap_or(("", call.end));
        let (name, not) = without_not(name);
        let turned = turned != not;
        let end = if self.closing(call.end.saturating_sub(1)) && self.sign(open, '(') {
            call.end - 1
        } else {
            call.end
        };
        let wanted = self.arguments(open, end).0;
        let mut claim = match name.as_str() {
            "toBeTruthy" => self.holds(language, given, turned),
            "toBeNull" => self.is_the_value(given, "null", turned),
            "toBeUndefined" => self.is_the_value(given, "undefined", turned),
            "toContain" => Claim::new(Form::Part, self.text(given), self.text(wanted), turned),
            "toHaveLength" if self.text(wanted.clone()) == "0" => {
                Claim::new(Form::Empty, self.text(given), String::new(), turned)
            }
            "toHaveBeenCalledTimes" | "toBeCalledTimes" => {
                Claim::new(Form::Called, self.text(given), self.text(wanted), turned)
            }
            "toHaveBeenCalledOnce" => {
                Claim::new(Form::Called, self.text(given), String::from("1"), turned)
            }
            "toHaveBeenCalled" | "toBeCalled" => {
                Claim::new(Form::Called, self.text(given), String::from("0"), !turned)
            }
            _ if is_exact(&name) && !is_called(&name) && name != "toHaveLength" => {
                self.equal(language, given, wanted, turned)
            }
            _ => {
                let wanted = format!("{name}{}", self.text(open..end));
                Claim::new(Form::Other, self.text(given), wanted, turned)
            }
        };
        // `expect(a).resolves` is about something else than `expect(a)`.
        claim.of.push_str(&between);
        claim
    }

    fn is_the_value(&self, of: Range<usize>, value: &str, turned: bool) -> Claim {
        Claim::new(Form::Equal, self.text(of), value.to_owned(), turned)
    }

    /// What the method at `at` is called on: `a.b(c)` for the last word of
    /// `a.b(c).d`.
    pub(super) fn owned_by(&self, at: usize) -> Range<usize> {
        let mut from = at;
        let mut names = 0..100;
        while let Some(mut start) = from.checked_sub(2).filter(|_| self.after(from, '.')) {
            // One this long is nobody's.
            if names.next().is_none() {
                return at..at;
            }
            while let Some(open) = self.2.get(start).copied().flatten() {
                start = open.saturating_sub(1);
            }
            if self.word(start).is_none() {
                return at..at;
            }
            from = start;
        }
        from..at.saturating_sub(1).max(from)
    }

    /// Where a condition is made of more than one: `a && b`, `a or b`, `a if
    /// b else c`, `a ? b : c`.
    fn is_mixed(&self, range: &Range<usize>) -> bool {
        self.top(range).any(|at| {
            let twice = |sign| self.after(at, sign) && self.sign(at, sign);
            twice('&')
                || twice('|')
                || self.sign(at, '?')
                || matches!(self.operator(at), Some("and" | "or" | "if" | "lambda"))
        })
    }

    /// The parts of a piece that are in none of its brackets.
    pub(super) fn top(&self, range: &Range<usize>) -> impl Iterator<Item = usize> {
        let (mut at, end) = (range.start, range.end);
        std::iter::from_fn(move || {
            let this = at;
            at = self.closes(at).unwrap_or(at + 1);
            (this < end).then_some(this)
        })
    }

    /// The one comparison in a condition: what it's of, how, whether it's
    /// turned, and with what.
    fn compared(
        &self,
        range: &Range<usize>,
    ) -> Option<(Range<usize>, Compares, bool, Range<usize>)> {
        let mut found = None;
        let mut past = range.start;
        for at in self.top(range) {
            // `a.is(b)` compares nothing.
            if at < past || self.after(at, '.') {
                continue;
            }
            let equals = |at| self.sign(at, '=');
            let (how, turned, length) = match self.0.get(at) {
                Some(Part::Sign('=')) if equals(at + 1) => {
                    (Compares::Equal, false, 2 + usize::from(equals(at + 2)))
                }
                Some(Part::Sign('!')) if equals(at + 1) => {
                    (Compares::Equal, true, 2 + usize::from(equals(at + 2)))
                }
                Some(Part::Sign('>')) if equals(at + 1) => (Compares::AtLeast, false, 2),
                Some(Part::Sign('>')) => (Compares::More, false, 1),
                Some(Part::Sign('<')) => (Compares::Less, false, 1),
                Some(Part::Word(word)) if word == "is" => {
                    let not = self.word(at + 1) == Some("not");
                    (Compares::Equal, not, 1 + usize::from(not))
                }
                Some(Part::Word(word)) if word == "in" => (Compares::In, false, 1),
                Some(Part::Word(word)) if word == "not" && self.word(at + 1) == Some("in") => {
                    (Compares::In, true, 2)
                }
                _ => continue,
            };
            if found.is_some() {
                return None;
            }
            past = at + length;
            found = Some((range.start..at, how, turned, past..range.end));
        }
        // One with nothing after it is in an edit that stops there.
        found.filter(|(of, _, _, _)| !of.is_empty())
    }

    /// What it says that the condition in `range` holds.
    fn holds(&self, language: Language, range: Range<usize>, turned: bool) -> Claim {
        let (mut range, mut turned) = (self.trimmed(range), turned);
        // Each round takes a `!` or a pair of brackets off. More than a few
        // are nobody's.
        for _ in 0..8 {
            if self.is_mixed(&range) {
                break;
            }
            let whole = self.sign(range.start, '(')
                && self.closes(range.start) == Some(range.end)
                && self.after(range.end, ')')
                && self.comma(range.start, range.end).is_none();
            let compared = self.compared(&range);
            let not = match language {
                Language::Python => self.word(range.start) == Some("not"),
                // It's of the first side alone in `!a == b`.
                Language::Rust | Language::Script => {
                    self.sign(range.start, '!') && compared.is_none()
                }
            };
            if whole {
                range = self.trimmed(range.start + 1..range.end - 1);
            } else if not {
                range.start += 1;
                turned = !turned;
            } else if let Some((of, how, not, with)) = compared {
                return self.comparison(language, (of, how, with), turned != not, range);
            } else {
                return self.plain(language, range, turned);
            }
        }
        self.is_true(language, range, turned)
    }

    /// A condition as it is. In Python what's true is what isn't empty.
    fn is_true(&self, language: Language, range: Range<usize>, turned: bool) -> Claim {
        let of = self.text(range);
        if language == Language::Python {
            return Claim::new(Form::Empty, of, ANY_FALSE.to_owned(), !turned);
        }
        Claim::new(Form::True, of, String::new(), turned)
    }

    /// What's compared with true: one `!` before it turns it.
    fn is_so(&self, language: Language, mut range: Range<usize>, turned: bool) -> Claim {
        let not = self.sign(range.start, '!') || self.word(range.start) == Some("not");
        range.start += usize::from(not);
        self.plain(language, range, turned != not)
    }

    fn comparison(
        &self,
        language: Language,
        (of, how, with): (Range<usize>, Compares, Range<usize>),
        turned: bool,
        whole: Range<usize>,
    ) -> Claim {
        match how {
            Compares::Equal => self.equal(language, of, with, turned),
            Compares::In => Claim::new(Form::Part, self.text(with), self.text(of), turned),
            Compares::More | Compares::AtLeast => {
                let least = if how == Compares::More { "0" } else { "1" };
                match self.length_of(&of) {
                    Some(of) if self.text(with) == least => {
                        Claim::new(Form::Empty, self.text(of), String::new(), !turned)
                    }
                    _ => self.is_true(language, whole, turned),
                }
            }
            Compares::Less => self.is_true(language, whole, turned),
        }
    }

    /// Where a piece ends in this field, what it's a field of.
    fn before_field(&self, range: &Range<usize>, names: &[&str]) -> Option<Range<usize>> {
        let last = range.end.checked_sub(1)?;
        let of = range.start..last.checked_sub(1)?;
        let one_of = self.word(last).is_some_and(|name| names.contains(&name));
        (one_of && self.after(last, '.') && !of.is_empty()).then_some(of)
    }

    /// Where a piece ends in a call of a method, with one argument or none:
    /// what it's a method of, its name and the argument.
    fn before_call(&self, range: &Range<usize>) -> Option<(Range<usize>, &str, Range<usize>)> {
        let mut open = None;
        for at in self.top(range) {
            open = self.sign(at, '(').then_some(at);
        }
        let open = open.filter(|_| self.after(range.end, ')'))?;
        let of = range.start..open.checked_sub(2)?;
        let name = self.word(open - 1)?;
        let method = self.after(open - 1, '.') && !of.is_empty();
        let one = self.comma(open, range.end).is_none();
        (method && one).then_some((of, name, open + 1..range.end - 1))
    }

    /// What a piece is the length of.
    fn length_of(&self, range: &Range<usize>) -> Option<Range<usize>> {
        if let Some(of) = self.before_field(range, &["length"]) {
            return Some(of);
        }
        if self.word(range.start) == Some("len")
            && self.sign(range.start + 1, '(')
            && self.closes(range.start + 1) == Some(range.end)
        {
            return Some(range.start + 2..range.end - 1);
        }
        self.before_call(range)
            .filter(|(_, name, given)| *name == "len" && given.is_empty())
            .map(|(of, _, _)| of)
    }

    /// A condition that compares nothing.
    fn plain(&self, language: Language, range: Range<usize>, turned: bool) -> Claim {
        if let Some(of) = self.length_of(&range) {
            return Claim::new(Form::Empty, self.text(of), String::new(), !turned);
        }
        if let Some(of) = self.before_field(&range, &["called"]) {
            return Claim::new(Form::Called, self.text(of), String::from("0"), !turned);
        }
        if language == Language::Rust
            && self.word(range.start) == Some("matches")
            && self.sign(range.start + 1, '!')
            && self.closes(range.start + 2) == Some(range.end)
        {
            let (of, with) = self.arguments(range.start + 2, range.end - 1);
            if matches!(self.text(with).as_str(), " Ok(())" | " Ok( _)" | " Ok(..)") {
                return Claim::new(Form::Fine, self.text(of), String::new(), turned);
            }
        }
        let Some((of, name, given)) = self.before_call(&range) else {
            return self.is_true(language, range, turned);
        };
        let of = self.text(of);
        let given = self.text(given);
        let given = given.trim_start_matches('&');
        let nothing = String::new();
        match (language, name) {
            (Language::Rust, "is_empty") => Claim::new(Form::Empty, of, nothing, turned),
            (Language::Rust, "is_ok") => Claim::new(Form::Fine, of, nothing, turned),
            (Language::Rust, "is_err") => Claim::new(Form::Fine, of, nothing, !turned),
            (Language::Rust, "is_none") => {
                Claim::new(Form::Equal, of, String::from("None"), turned)
            }
            (Language::Rust, "is_some") => {
                Claim::new(Form::Equal, of, String::from("None"), !turned)
            }
            (Language::Rust, "contains") | (Language::Script, "includes") => {
                Claim::new(Form::Part, of, given.to_owned(), turned)
            }
            _ => self.is_true(language, range, turned),
        }
    }

    /// The mock that a piece is the calls of.
    fn mock_of(&self, calls: &Range<usize>) -> Option<Range<usize>> {
        let script = self.before_field(calls, &["calls"]);
        script
            .and_then(|mock| self.before_field(&mock, &["mock"]))
            .or_else(|| self.before_field(calls, &["mock_calls", "call_args_list"]))
    }

    /// What it says that two things are the same.
    fn equal(
        &self,
        language: Language,
        of: Range<usize>,
        with: Range<usize>,
        turned: bool,
    ) -> Claim {
        let (of, with) = (self.trimmed(of), self.trimmed(with));
        // The one written out may be on either side.
        for (of, with) in [(&of, &with), (&with, &of)] {
            let value = self.text(with.clone());
            let nothing = String::new();
            match value.as_str() {
                "true" | "True" => return self.is_so(language, of.clone(), turned),
                "false" | "False" => return self.is_so(language, of.clone(), !turned),
                " Ok(())" => return Claim::new(Form::Fine, self.text(of.clone()), nothing, turned),
                _ => {}
            }
            if is_nothing(language, &value) {
                if let Some(mock) = self.mock_of(of) {
                    return Claim::new(Form::Called, self.text(mock), String::from("0"), turned);
                }
                // What it's of is of one type in Rust.
                let with = if language == Language::Rust {
                    nothing
                } else {
                    value
                };
                return Claim::new(Form::Empty, self.text(of.clone()), with, turned);
            }
            if let Some((of, _, part)) = self
                .before_call(of)
                .filter(|(_, name, _)| value == "-1" && matches!(*name, "indexOf" | "find"))
            {
                return Claim::new(Form::Part, self.text(of), self.text(part), !turned);
            }
            if !value.starts_with(|c: char| c.is_ascii_digit()) {
                continue;
            }
            if let Some(mock) = self.before_field(of, &["call_count"]) {
                return Claim::new(Form::Called, self.text(mock), value, turned);
            }
            if let Some(of) = self.length_of(of) {
                if let Some(mock) = self.mock_of(&of) {
                    return Claim::new(Form::Called, self.text(mock), value, turned);
                }
                if value == "0" {
                    return Claim::new(Form::Empty, self.text(of), nothing, turned);
                }
            }
        }
        Claim::new(Form::Equal, self.text(of), self.text(with), turned)
    }
}
