use super::*;

/// Each sentence with how it's said.
fn all_said(cases: &[(&str, &str)]) {
    for (written, wanted) in cases {
        assert_eq!(spoken(written).unwrap_or_default(), *wanted, "{written:?}");
    }
}

#[test]
fn what_the_voice_misreads_is_written_out() {
    all_said(&[
        ("It's on Dec 23.", "It's on December 23."),
        ("It's on Dec. 23, at noon", "It's on December 23, at noon"),
        ("the 5 Jan meeting", "the 5 January meeting"),
        ("Jan met Mar", "Jan met Mar"),
        ("due in Nov.", "due in November."),
        ("May 5 is fine", "May 5 is fine"),
        (
            "from 2026-12-23 at 14:05",
            "from December 23, 2026 at 2:05 PM",
        ),
        (
            "not 2026-13-23 or 2026-12-40",
            "not 2026-13-23 or 2026-12-40",
        ),
        (
            "new, e.g. a flag (i.e. one)",
            "new, for example a flag (that is one)",
        ),
        ("1/2 or 3/4", "one half or 3/4"),
        (
            "2 1/2 cups, or 2\u{bd}",
            "2 and a half cups, or 2 and a half",
        ),
        ("step 1/2, part 2/5", "step 1 of 2, part 2 of 5"),
        ("about ~5 of ~them, ~$3", "about about 5 of ~them, about $3"),
        ("w/ it", "with it"),
        ("PR #12 and (#13)", "PR 12 and (number 13)"),
        ("C# #tag", "C# #tag"),
    ]);
}

#[test]
fn a_time_is_said_on_the_12_hour_clock() {
    all_said(&[
        ("00:15 and 23:59", "12:15 AM and 11:59 PM"),
        ("9:30 or 10:30 or 12:00", "9:30 or 10:30 or 12:00"),
        // It may be a time, or how far into a film.
        ("from 02:15 on", "from 2:15 on"),
        ("at 09:30 AM or 02:15 p.m.", "at 9:30 AM or 2:15 p.m."),
        ("14:05 pm. and 14:05 among", "14:05 pm. and 2:05 PM among"),
        ("24:00, 14:60 and 1:234", "24:00, 14:60 and 1:234"),
        (
            "a ratio 16:10, a 16:10 screen",
            "a ratio 16:10, a 16:10 screen",
        ),
        (
            "9:00\u{2013}9:30 and 9:00 - 9:30",
            "9:00 to 9:30 and 9:00 to 9:30",
        ),
        ("9:00 \u{2013} 9:30", "9:00 to 9:30"),
    ]);
}

/// A sign left out changes what's meant, and nobody hears that it was there.
#[test]
fn no_sign_is_lost() {
    all_said(&[
        (
            "It's \u{2212}5 or -5 (-3)",
            "It's minus 5 or minus 5 (minus 3)",
        ),
        ("9 \u{2212} 8, 3-5, -v", "9 minus 8, 3-5, -v"),
        (
            "x \u{2265} 5, y \u{2264} 3, a \u{2260} b",
            "x at least 5, y at most 3, a not equal to b",
        ),
        ("x >= 5, y <= 3", "x at least 5, y at most 3"),
        (
            "a > b, c < 5, >80%",
            "a more than b, c less than 5, more than 80%",
        ),
        ("a &lt; b &amp; c&nbsp;d", "a less than b & c d"),
        ("\u{2248}5 \u{b1} 2", "about 5 plus or minus 2"),
        ("2 \u{d7} 3 \u{f7} 4", "2 times 3 divided by 4"),
        ("1280\u{d7}720 is 2\u{d7} it", "1280 by 720 is 2 times it"),
        ("3\u{221a}2 \u{221e}", "3 the square root of 2 infinity"),
        ("5 m\u{b2} or cm\u{b3}", "5 m squared or cm cubed"),
        (
            "5*4, 2**10, 3 * 4, x * y.",
            "5 times 4, 2 to the power of 10, 3 times 4, x times y.",
        ),
        ("A\u{2192}B -> C => D", "A to B to C to D"),
        ("Settings > Audio", "Settings to Audio"),
        ("10\u{2013}20 \u{2013} yes", "10 to 20 \u{2013} yes"),
        ("Tests: \u{2705}, lint: \u{274c}", "Tests: yes, lint: no"),
        ("\u{2705} Tests pass \u{1f389}.", "Tests pass."),
        ("a\u{1f389}b", "a b"),
        ("\u{4f60}\u{597d}\u{3002}", "\u{4f60}\u{597d}."),
    ]);
}

#[test]
fn marks_of_style_arent_said() {
    all_said(&[
        (
            "**a** *b* __c__ _d_, (_e_) snake_case",
            "a b c d, (e) snake_case",
        ),
        ("~~wrong~~ right ~~open", "right open"),
        ("a<br>b <b>c</b> <!-- no -->d", "a b c d"),
        ("<name> and <ab c", "name and ab c"),
        (r"\*a\* \# b C:\x", r"a # b x"),
        ("a\u{200b}b\u{7}", "ab"),
        ("so * it", "so it"),
    ]);
}

#[test]
fn code_in_a_sentence_is_said_plainly() {
    all_said(&[
        ("`SELECT * FROM t`", "SELECT star FROM t"),
        (
            "`2 * 3` and `2*3` and `2**3`",
            "2 times 3 and 2 times 3 and 2 to the power of 3",
        ),
        ("`arr[0]`.", "arr 0."),
        ("`__init__` ``a`b``", "__init__ a`b"),
        ("`**kwargs` `a\u{2212}b`", "star kwargs a minus b"),
        (r"`C:\Program Files\App\run.exe`", "run.exe"),
        ("`/usr/bin/a -v /etc/b`", "a -v b"),
        ("a ` b", "a b"),
    ]);
}

#[test]
fn a_formula_in_a_sentence_is_said_if_its_plain() {
    all_said(&[
        (
            "so $x^2 + y^3 = z^n$.",
            "so x squared + y cubed = z to the power of n.",
        ),
        (
            r"so \(x_1 - 2\) and \(\frac{a}{b}\)",
            "so x 1 - 2 and the formula on your screen",
        ),
        ("it's $50 or $60, $5/month", "it's $50 or $60, $5/month"),
    ]);
}

#[test]
fn a_path_is_said_by_its_last_name() {
    all_said(&[
        ("in src/main.rs.", "in main.rs."),
        ("in /etc/hosts or /help", "in hosts or /help"),
        ("in ~/notes ./a ../b", "in notes a b"),
        (r"in C:\Users\me\a.txt", "in a.txt"),
        ("in app/src/", "in src"),
        ("a .env in app/.env", "a .env in .env"),
        ("report_final.pdf", "report_final.pdf"),
        ("https://example.com/x?y=1", LINK),
        ("<https://example.com>.", "the link on your screen."),
        ("www.example.com, ok", "the link on your screen, ok"),
    ]);
}

#[test]
fn words_with_a_slash_between_are_all_said() {
    for words in [
        "red/green/blue or yes/no/maybe",
        "and/or 5 km/h at $50/month/user",
        "on 12/23/2026 or YYYY/MM/DD",
        "Python 3.11/3.12 and Express/Node.js",
        "4.5/5.0",
        ".png/.wav and index.ts/index.tsx",
        "github.com/a/b.md",
    ] {
        assert_eq!(spoken(words).as_deref(), Some(words));
    }
}

#[test]
fn links_and_pictures_are_said_by_their_words() {
    all_said(&[
        ("See [this](a) and [that](b).", "See this and that."),
        ("![A cat](cat.png) sat", "A cat sat"),
        (
            "The [Rust](https://e.com/Rust_(language)_(x)) page",
            "The Rust page",
        ),
        ("[a](https://e.com \"A title :)\") b", "a b"),
        ("[**a** `b`](c) d", "a b d"),
        ("[the docs][ref] and [it][]", "the docs and it"),
        ("the capital[1][2, 3].", "the capital."),
        ("a note[^1] and [^2]", "a note and"),
        ("as [1] says", "as 1 says"),
        ("[1](https://e.com) says [so", "1 says so"),
    ]);
}

#[test]
fn what_is_open_starts_where_it_starts() {
    for (text, open) in [
        ("a `b` [c](d) c", None),
        ("a `b. c", Some(2)),
        ("\u{e9} ``b` c", Some(3)),
        ("a [b. c", Some(2)),
        ("a [b](c. d", Some(2)),
        (r"a \(b. c", Some(2)),
        (r"a \[b \` c", None),
        ("a [b] (c", None),
    ] {
        assert_eq!(open_from(text), open, "{text:?}");
    }
    assert_eq!(open_from(&format!("[{}", "a".repeat(NEAR))), None);
}
