use super::*;

/// A tone of `hertz`, `samples` long.
fn tone(hertz: f64, samples: usize) -> Vec<f32> {
    (0..samples)
        .map(|i| narrow(0.5 * (2.0 * PI * hertz * real(i) / real(RATE)).sin()))
        .collect()
}

#[test]
fn a_transform_finds_the_pitch_it_was_given() {
    let bands = Bands::default();
    // Step 10 of 512, at 16 kHz: 312.5 Hz, which fits the span exactly.
    let line: Vec<(f64, f64)> = (0..SPAN)
        .map(|i| ((2.0 * PI * 10.0 * real(i) / real(SPAN)).cos(), 0.0))
        .collect();
    let found = transform(&line, &bands.turns);
    assert_eq!(found.len(), SPAN);
    for (i, (a, b)) in found.iter().enumerate() {
        let size = a.hypot(*b);
        let wanted = if i == 10 || i == SPAN - 10 {
            real(SPAN) / 2.0
        } else {
            0.0
        };
        assert!((size - wanted).abs() < 1e-9, "step {i}: {size}");
    }
}

#[test]
fn a_transform_tells_where_in_its_turn_a_pitch_started() {
    // A step of 1 at sample 1 turns once round, backwards.
    let bands = Bands::default();
    let mut line = vec![(0.0, 0.0); SPAN];
    *line.get_mut(1).unwrap() = (1.0, 0.0);
    let found = transform(&line, &bands.turns);
    let quarter = found.get(SPAN / 4).unwrap();
    assert!(
        quarter.0.abs() < 1e-12 && (quarter.1 + 1.0).abs() < 1e-12,
        "{quarter:?}"
    );
}

#[test]
fn the_scale_goes_there_and_back() {
    for hertz in [0.0, 60.0, 999.0, 1000.0, 1001.0, 4000.0, 8000.0] {
        assert!((to_hertz(to_mel(hertz)) - hertz).abs() < 1e-9, "{hertz}");
    }
    assert!((to_mel(1000.0) - 15.0).abs() < 1e-12);
    assert!((to_mel(6400.0) - 42.0).abs() < 1e-12);
}

#[test]
fn each_band_is_evened_out() {
    let mut sound = tone(440.0, RATE / 2);
    sound.extend(tone(2500.0, RATE / 2));
    let (bands, frames) = Bands::default().of(&sound);
    assert_eq!(frames, 100);
    assert_eq!(bands.len(), BANDS * frames);
    for band in bands.chunks(frames) {
        let mean = band.iter().map(|v| f64::from(*v)).sum::<f64>() / 100.0;
        let spread = band
            .iter()
            .map(|v| (f64::from(*v) - mean).powi(2))
            .sum::<f64>()
            / 99.0;
        assert!(mean.abs() < 1e-4, "{mean}");
        assert!((spread - 1.0).abs() < 1e-2, "{spread}");
    }
}

#[test]
fn a_band_is_loud_while_its_pitch_sounds() {
    // Which bands are louder in the second half is which pitch came then.
    let mut sound = tone(440.0, RATE / 2);
    sound.extend(tone(2500.0, RATE / 2));
    let (bands, frames) = Bands::default().of(&sound);
    let rises: Vec<f32> = bands
        .chunks(frames)
        .map(|band| {
            let (first, second) = band.split_at(frames / 2);
            second.iter().sum::<f32>() - first.iter().sum::<f32>()
        })
        .collect();
    // 440 Hz is mel 6.6 and 2500 Hz mel 28.3, of 45.2 for 129 steps.
    assert!(*rises.get(18).unwrap() < -90.0, "{rises:?}");
    assert!(*rises.get(80).unwrap() > 90.0, "{rises:?}");
}

/// Worked out apart from this code, with the window and filters of the model's
/// own `nemo128.onnx` (at the revision `speech_files.rs` pins): any other step
/// on the way changes them.
#[test]
fn the_bands_are_the_models_own() {
    let mut seed = 1_u32;
    let sound: Vec<f32> = (0..3200_u32)
        .map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = f64::from(seed >> 16) / 65536.0 - 0.5;
            let wave = if (i / (8 + i / 400)).is_multiple_of(2) {
                0.3
            } else {
                -0.3
            };
            narrow(wave * (f64::from(i) / 3200.0) + noise * 0.1)
        })
        .collect();
    let (bands, frames) = Bands::default().of(&sound);
    assert_eq!(frames, 20);
    for (band, frame, wanted) in [
        (0, 0, -2.5050),
        (0, 10, 0.2250),
        (5, 3, -1.2797),
        (20, 7, -0.1603),
        (40, 0, -0.3469),
        (40, 19, -0.2383),
        (64, 12, -0.2971),
        (90, 5, 0.2531),
        (110, 15, 1.4951),
        (127, 1, -1.1427),
        (127, 19, 1.2969),
    ] {
        let found = bands.get(band * frames + frame).unwrap();
        assert!((found - wanted).abs() < 2e-4, "{band}, {frame}: {found}");
    }
}

#[test]
fn too_little_sound_has_no_frames() {
    let bands = Bands::default();
    assert_eq!(bands.of(&[]), (Vec::new(), 0));
    assert_eq!(bands.of(&vec![0.1; 2 * HOP - 1]), (Vec::new(), 0));
    assert_eq!(bands.of(&vec![0.1; 2 * HOP]).1, 2);
}

#[test]
fn bytes_are_heard_from_minus_one_to_one() {
    assert_eq!(
        from_bytes(b"\0\0\0\x80\0\x40\x01\0").unwrap(),
        [0.0, -1.0, 0.5, 1.0 / 32768.0]
    );
    assert_eq!(from_bytes(b"\0\0\0"), None);
    assert_eq!(from_bytes(b"").unwrap(), Vec::<f32>::new());
}

#[test]
fn silence_is_only_numbers() {
    let (bands, _) = Bands::default().of(&vec![0.0; RATE]);
    assert!(bands.iter().all(|value| value.is_finite()));
}

#[test]
fn sound_is_cut_at_its_pause() {
    let most = 3 * RATE;
    let mut sound = tone(300.0, 4 * RATE);
    // A quiet fifth of a second, in the last third of what may be taken.
    let quiet = 2 * RATE + RATE / 2;
    sound
        .iter_mut()
        .skip(quiet)
        .take(RATE / 5)
        .for_each(|s| *s *= 0.01);
    let at = pause_before(&sound, most);
    assert!(at.abs_diff(quiet + RATE / 10) <= HOP, "cut at {at}");
    // A quieter one too early isn't taken.
    sound
        .iter_mut()
        .skip(RATE)
        .take(RATE / 5)
        .for_each(|s| *s = 0.0);
    assert_eq!(pause_before(&sound, most), at);
}

#[test]
fn a_cut_is_never_at_the_start_or_past_the_most() {
    for level in [0.0, 0.5] {
        let at = pause_before(&vec![level; 100_000], 80_000);
        assert!((53_000..=80_000).contains(&at), "{at}");
    }
    assert_eq!(pause_before(&[0.0; 10], 80_000), 10);
}

#[test]
fn sound_is_written_as_its_read() {
    assert_eq!(to_bytes(&[0.0, 0.5, -0.5, -1.0]), b"\0\0\0\x40\0\xc0\0\x80");
    // Louder than can be, both ways, and no number at all.
    let most = to_bytes(&[1.0, 7.0, -7.0, f32::NAN]);
    assert_eq!(most, b"\xff\x7f\xff\x7f\0\x80\0\0");
    // To the nearest, not towards nothing.
    assert_eq!(
        to_bytes(&[0.9 / 32768.0, -0.9 / 32768.0]),
        b"\x01\0\xff\xff"
    );
    let sound = from_bytes(b"\x39\x30\xc7\xcf").unwrap();
    assert_eq!(to_bytes(&sound), b"\x39\x30\xc7\xcf");
}
