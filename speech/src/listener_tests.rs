use super::*;

#[test]
fn pieces_hold_all_of_it_and_none_is_too_long() {
    for length in [0, 1, FRAMES * HOP, FRAMES * HOP + 1, 5 * FRAMES * HOP + 77] {
        let sound = vec![0.0; length];
        let pieces: Vec<usize> = pieces(&sound).map(<[f32]>::len).collect();
        assert_eq!(pieces.iter().sum::<usize>(), length);
        assert!(
            pieces
                .iter()
                .all(|piece| (1..=FRAMES * HOP).contains(piece)),
            "{pieces:?}"
        );
    }
    assert_eq!(pieces(&vec![0.0; FRAMES * HOP]).count(), 1);
}

#[test]
fn what_is_heard_is_the_likeliest_at_each_moment() {
    // Moment 0 has part 5, then nothing; 2 is skipped to; 4 ends it.
    let script = [
        (0, (5, 0)),
        (0, (9, 0)),
        (1, (7, 2)),
        (3, (9, 1)),
        (4, (8, 3)),
    ];
    let mut asked = script.iter();
    let heard = greedy(5, 9, |moment| {
        let (at, answer) = asked.next().unwrap();
        assert_eq!(moment, *at);
        Ok(*answer)
    });
    assert_eq!(heard.unwrap(), [5, 7, 8]);
    assert!(asked.next().is_none());
}

#[test]
fn a_decoder_that_never_goes_on_is_made_to() {
    let mut asked = 0;
    let heard = greedy(3, 9, |_| {
        asked += 1;
        Ok((1, 0))
    });
    assert_eq!(heard.unwrap().len(), 30);
    assert_eq!(asked, 30);
    assert_eq!(greedy(3, 9, |_| Ok((9, 0))).unwrap(), Vec::<usize>::new());
}

#[test]
fn the_count_at_one_moment_starts_again_at_the_next() {
    let mut asked = 0;
    let heard = greedy(2, 9, |_| {
        asked += 1;
        Ok((1, usize::from(asked % 9 == 0)))
    });
    assert_eq!(heard.unwrap().len(), 18);
}

#[test]
fn a_step_that_fails_ends_it() {
    assert!(greedy(3, 9, |_| bail!("no")).is_err());
}

#[test]
fn the_best_is_the_first_of_the_highest() {
    assert_eq!(best(&[0.1, 3.0, -1.0, 3.0]).unwrap(), 1);
    for wrong in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(best(&[0.5, wrong]).is_err(), "{wrong}");
    }
}

#[test]
fn scores_are_for_the_parts_then_how_far_to_go_on() {
    // Two parts, "nothing", and five ways to go on.
    let scores = [0.1, 0.9, 0.5, 0.0, 0.0, 7.0, 0.0, 0.0];
    assert_eq!(chosen(&scores, 2).unwrap(), (1, 2));
    assert!(chosen(&scores, 1).is_err());
    assert!(chosen(&scores, 3).is_err());
}

#[test]
fn a_long_sound_is_cut_where_its_quiet() {
    let most = FRAMES * HOP;
    let mut sound = vec![0.5; most + 10];
    let quiet = most - 6000;
    sound
        .iter_mut()
        .skip(quiet)
        .take(3200)
        .for_each(|s| *s = 0.0);
    let first = pieces(&sound).next().unwrap().len();
    assert!((quiet..quiet + 3200).contains(&first), "{first}");
}

#[test]
fn the_list_of_parts_is_read_whole() {
    let list = "<unk> 0\n\u{2581}he 1\nllo 2\n<blk> 3\n";
    assert_eq!(parts(list).unwrap(), ["<unk>", "\u{2581}he", "llo"]);
    for wrong in [
        "",
        "a 0\n",
        "a 0\nb 2\n<blk> 3\n",
        "a\n<blk> 1\n",
        "a 0\n<blk> one\n",
    ] {
        assert!(parts(wrong).is_err(), "{wrong:?}");
    }
}

#[test]
fn parts_are_joined_as_words_and_marks_left_out() {
    let parts: Vec<String> = [
        "<unk>",
        "\u{2581}he",
        "llo",
        "\u{2581}you",
        ".",
        "<|en|>",
        "<",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(joined(&parts, &[5, 1, 2, 3, 0, 4]), "hello you.");
    assert_eq!(joined(&parts, &[1, 6]), "he<");
    assert_eq!(joined(&parts, &[99]), "");
}
