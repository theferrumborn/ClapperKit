//! Strict SRT import uses the scene's exact integer sample clock.
use rve_project::subtitle_cues::parse_srt_cues;

#[test]
fn multilingual_multiline_srt_uses_nonanticipating_fractional_samples() {
    let input = "\u{feff}1\r\n00:00:00,001 --> 00:00:00,003\r\nMerhaba\r\n世界\r\n\r\n2\r\n00:00:00,003 --> 00:00:00,010\r\nمرحبا\r\n";
    let cues = parse_srt_cues(input.as_bytes(), 44_100).unwrap();
    assert_eq!((cues[0].start_sample, cues[0].end_sample), (45, 133));
    assert_eq!((cues[1].start_sample, cues[1].end_sample), (133, 441));
    assert_eq!(cues[0].text, "Merhaba\n世界");
    assert_eq!(cues[1].text, "مرحبا");
}

#[test]
fn malformed_overlapping_and_unrepresentable_inputs_fail_closed() {
    let invalid = [
        "2\n00:00:00,001 --> 00:00:00,002\nA\n",
        "1\n00:00:60,001 --> 00:01:00,002\nA\n",
        "1\n00:00:00,002 --> 00:00:00,001\nA\n",
        "1\n00:00:00,001 --> 00:00:00,010\nA\n\n2\n00:00:00,009 --> 00:00:00,011\nB\n",
        "1\n00:00:00,001 --> 00:00:00,002\n\n",
        "1\n999999999999999999999999:00:00,000 --> 999999999999999999999999:00:00,001\nA\n",
    ];
    for input in invalid {
        assert!(parse_srt_cues(input.as_bytes(), 44_100).is_err(), "{input}");
    }
    assert!(parse_srt_cues(b"1\n00:00:00,001 --> 00:00:00,002\nA\n", 1).is_err());
    assert!(parse_srt_cues(&vec![b'x'; 1_048_577], 44_100).is_err());
    assert!(parse_srt_cues(&[0xff], 44_100).is_err());
}

#[test]
fn srt_limit_errors_identify_the_rejected_input() {
    let input = b"1\n00:00:00,000 --> 00:00:00,001\nA\n";
    // Check both sides of the allowed sample-rate range and its upper endpoint.
    for rate in [0, 384_001] {
        let error = parse_srt_cues(input, rate).unwrap_err().to_string();
        assert!(error.contains("between 1 and 384000 Hz"), "{error}");
    }
    assert!(parse_srt_cues(input, 384_000).is_ok());
    let error = parse_srt_cues(&vec![b'x'; 1_048_577], 48_000)
        .unwrap_err()
        .to_string();
    assert!(error.contains("1 MiB byte limit"), "{error}");
}
