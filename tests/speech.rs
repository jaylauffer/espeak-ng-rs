//! The `speech` interface, checked against eSpeak NG's own expected outputs:
//! the WAV hashes of tests/variants.test and tests/klatt.test and the
//! phonemes of the `test_phon en` cases. English data is compiled from this
//! repository's sources once per run, with no CMake build.
#![cfg(feature = "engine")]

use espeak_ng_rs::speech::{
    compile_data, source_tree, version, Alphabet, Error, EventKind, Intonation, Joiner,
    PhonemeFormat, Speaker, Speech, LANGUAGES,
};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn data() -> &'static Path {
    static DATA: OnceLock<PathBuf> = OnceLock::new();
    DATA.get_or_init(|| {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("speech-data");
        compile_data(source_tree(), &out, &["en"]).expect("compile the English data")
    })
}

fn speaker(voice: &str) -> Speaker {
    let mut speaker = Speaker::new(data()).unwrap().with_voice(voice).unwrap();
    // `espeak-ng -D`, which the test_wav cases run with.
    speaker.set_seed(Some(1));
    speaker
}

/// The SHA-1 of what `espeak-ng --stdout` writes: its streaming WAV header
/// (rust/cli_io.rs, lengths left at their placeholders) and the samples.
fn stdout_wav_sha1(speech: &Speech) -> String {
    let mut bytes = vec![
        b'R', b'I', b'F', b'F', 0x24, 0xf0, 0xff, 0x7f, b'W', b'A', b'V', b'E', b'f', b'm', b't',
        b' ', 0x10, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0x10, 0, b'd', b'a', b't',
        b'a', 0, 0xf0, 0xff, 0x7f,
    ];
    bytes[24..28].copy_from_slice(&speech.sample_rate.to_le_bytes());
    bytes[28..32].copy_from_slice(&(speech.sample_rate * 2).to_le_bytes());
    for sample in &speech.samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    sha1_hex(&bytes)
}

/// The engine carries a few samples of state from one synthesis to the next
/// (the C engine does too), and each `test_wav` case is a fresh
/// `espeak-ng -D` process; so each case runs as the first synthesis of a
/// fresh process: this test binary, running `fresh_process_case` alone.
fn first_synthesis_sha1(voice: &str, text: &str) -> String {
    in_fresh_process("fresh_process_case", &[("VOICE", voice), ("TEXT", text)])
}

/// Run the test `name` alone in a fresh process of this binary, with
/// `ESPEAK_SPEECH_CASE_<key>` set for each pair, and return what it prints
/// after `result: `.
fn in_fresh_process(name: &str, case: &[(&str, &str)]) -> String {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("ESPEAK_SPEECH_CASE_DATA", data());
    for (key, value) in case {
        command.env(format!("ESPEAK_SPEECH_CASE_{key}"), value);
    }
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name} {case:?}: {stdout}");
    // --nocapture prints it on the line that announces the test.
    let (_, rest) = stdout
        .split_once("result: ")
        .unwrap_or_else(|| panic!("{name} {case:?}: no result in {stdout}"));
    rest.lines().next().unwrap_or_default().trim().to_owned()
}

fn case(key: &str) -> Option<String> {
    std::env::var(format!("ESPEAK_SPEECH_CASE_{key}")).ok()
}

#[test]
fn fresh_process_case() {
    let (Some(data), Some(voice), Some(text)) = (case("DATA"), case("VOICE"), case("TEXT")) else {
        return; // Only meaningful when in_fresh_process runs it.
    };
    let mut speaker = Speaker::new(data).unwrap().with_voice(&voice).unwrap();
    speaker.set_seed(Some(1));
    let speech = speaker.synthesize(&text).unwrap();
    println!("result: {}", stdout_wav_sha1(&speech));
}

#[test]
fn variants_match_the_engines_own_wav_hashes() {
    // tests/variants.test
    for (voice, expected) in [
        ("en", "029983e9084e04384af8a0816fb667e5c5e06389"),
        ("en+nonexisting", "029983e9084e04384af8a0816fb667e5c5e06389"),
        ("en+f1", "dba359ac75ec33cc9cd4bd2af5031a3dbd84427c"),
        ("en+anikaRobot", "d56012d8f4cfb4c36fdad31ad9ad7abda40ef474"),
        ("en+Demonic", "cc24431d23ce6d0a36f6a46df374f995beeb2863"),
        ("en+klatt4", "e03e3c6204de48d3e5b172cca4cca1ff09461ee1"),
    ] {
        assert_eq!(
            first_synthesis_sha1(voice, "Testing variants"),
            expected,
            "voice {voice}"
        );
    }
}

#[test]
fn klatt_voices_match_the_engines_own_wav_hashes() {
    // tests/klatt.test
    for (voice, expected) in [
        ("en+klatt", "696213dbbceecf20c3f80d771aab5757e05181c0"),
        ("en+klatt2", "e55bf0a5cd96d648177f743557c67a791da03f7b"),
        ("en+klatt3", "9ed890d032b1bed4a4ef1e3380b68133d0342429"),
        ("en+klatt4", "77243123d96113ab747200c5312e4945af4e16f3"),
        ("en+klatt5", "6426725d6c5a9053862a5251ff9c1e0a58c29e9b"),
    ] {
        let text = "The quick brown fox jumps over the lazy dog";
        assert_eq!(first_synthesis_sha1(voice, text), expected, "voice {voice}");
    }
}

#[test]
fn ascii_phonemes_match_the_engines_test_phon_cases() {
    let ascii = PhonemeFormat {
        alphabet: Alphabet::Ascii,
        joiner: Joiner::None,
    };
    let speaker = speaker("en");
    for (text, expected) in [
        // tests/language-pronunciation.test
        ("hello", "h@l'oU"),
        ("something important", "s'VmTIN Imp'o@t@nt"),
        ("débuted", "d'eIbju:tI2d"),
        // tests/translate.test
        (
            "The quick brown fox jumps over the lazy dog",
            "D@ kw'Ik br'aUn f'0ks dZ'Vmps ,oUv3 D@ l'eIzi d'0g",
        ),
        // tests/language-numbers-cardinal.test
        (
            "0 1 2 3 4 5 6 7 8 9",
            "z'i@roU w'0n t'u: Tr'i: f'o@ f'aIv s'Iks s'Ev@n 'eIt n'aIn",
        ),
        // tests/dictionary.test
        (
            "adblock adverse absentee gastrointestinal",
            "'adbl0k adv'3:s ,abs@nt'i: g,astroUInt'EstIn@L",
        ),
        (
            "it is not a digest to digest",
            "It Iz n,0t@ d'aIdZEst t@ daIdZ'Est",
        ),
    ] {
        let clauses = speaker.phonemize(text, ascii).unwrap();
        let phonemes: Vec<&str> = clauses.iter().map(|c| c.phonemes.as_str()).collect();
        assert_eq!(phonemes, [expected], "{text:?}");
    }
    // tests/cmd_options.test, `--sep=q`
    let separated = PhonemeFormat {
        alphabet: Alphabet::Ascii,
        joiner: Joiner::Separator('q'),
    };
    let clauses = speaker.phonemize("hello world", separated).unwrap();
    assert_eq!(clauses[0].phonemes, "hq@qlq'oU wq'3:qlqd");
}

#[test]
fn ipa_and_clauses() {
    // Phonemes and terminators as the original C engine's
    // espeak_TextToPhonemesWithTerminator gives them (a USE_RUST_CORE=OFF
    // build, 2026-11-27).
    let speaker = speaker("en");
    assert_eq!(speaker.phonemes("Hello world.").unwrap(), "həlˈəʊ wˈɜːld");
    let clauses = speaker
        .phonemize(
            "Hello, world! Is it raining? Yes; it is: today",
            PhonemeFormat::default(),
        )
        .unwrap();
    let c_engine = [
        ("həlˈəʊ", 0x41014),
        ("wˈɜːld", 0x8302d),
        ("ɪz ɪt ɹˈeɪnɪŋ", 0x82028),
        ("jˈɛs", 0x4101e),
        ("ɪt ˈɪz", 0x4001e),
        ("tədˈeɪ", 0x90028),
    ];
    let ours: Vec<(&str, u32)> = clauses
        .iter()
        .map(|c| (c.phonemes.as_str(), c.terminator.0))
        .collect();
    assert_eq!(ours, c_engine);
    let tied = PhonemeFormat {
        alphabet: Alphabet::Ipa,
        joiner: Joiner::Tie('\u{361}'),
    };
    assert_eq!(
        speaker.phonemize("hello", tied).unwrap()[0].phonemes,
        "həlˈə͡ʊ"
    );
    let punctuation: Vec<Option<char>> =
        clauses.iter().map(|c| c.terminator.punctuation()).collect();
    assert_eq!(
        punctuation,
        [Some(','), Some('!'), Some('?'), Some(';'), Some(':'), None]
    );
    let sentences: Vec<bool> = clauses
        .iter()
        .map(|c| c.terminator.ends_sentence())
        .collect();
    assert_eq!(sentences, [false, true, true, false, false, true]);
    assert_eq!(clauses[2].terminator.intonation(), Intonation::Question);
}

#[test]
fn events_mark_words_sentences_and_phonemes() {
    let mut speaker = speaker("en");
    speaker.set_phoneme_events(Some(Alphabet::Ipa));
    let speech = speaker.synthesize("Hello world. Goodbye.").unwrap();
    assert_eq!(speech.sample_rate, 22050);
    assert!(!speech.samples.is_empty());
    let words: Vec<(u32, u32, u32)> = speech
        .events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Word(n) => Some((n, e.text_position, e.text_length)),
            _ => None,
        })
        .collect();
    assert_eq!(words, [(1, 1, 5), (2, 7, 5), (3, 14, 7)]);
    let sentences = speech
        .events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Sentence(_)))
        .count();
    assert_eq!(sentences, 2);
    let phonemes: String = speech
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Phoneme(p) => Some(p.as_str()),
            _ => None,
        })
        .collect();
    assert!(phonemes.contains("həl"), "{phonemes}");
    let mut last = 0;
    for event in &speech.events {
        assert!(event.sample >= last && event.sample <= speech.samples.len());
        last = event.sample;
    }
    let wav = speech.to_wav();
    assert_eq!(wav.len(), 44 + 2 * speech.samples.len());
}

#[test]
fn ssml_marks_come_back_as_events() {
    let speech = speaker("en")
        .synthesize_ssml(r#"<speak>Hello <mark name="here"/> world</speak>"#)
        .unwrap();
    let marks: Vec<&str> = speech
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Mark(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(marks, ["here"]);
}

fn peak(speech: &Speech) -> i32 {
    speech
        .samples
        .iter()
        .map(|&s| i32::from(s).abs())
        .max()
        .unwrap_or(0)
}

#[test]
fn fresh_process_settings() {
    let Some(data) = case("DATA") else {
        return; // Only meaningful when in_fresh_process runs it.
    };
    let text = "Settings stay with their speaker";
    let mut plain = Speaker::new(data).unwrap();
    plain.set_seed(Some(1));
    let mut fast = plain.clone().with_voice("en+f1").unwrap();
    fast.set_rate(400);
    fast.set_volume(10);
    let mut f1 = plain.clone().with_voice("en+f1").unwrap();
    f1.set_seed(Some(1));
    let mut lengths = Vec::new();
    for speaker in [&plain, &fast, &plain, &plain, &f1, &plain] {
        lengths.push(speaker.synthesize(text).unwrap().samples.len().to_string());
    }
    println!("result: {}", lengths.join(" "));
}

#[test]
fn settings_belong_to_their_speaker() {
    // The same six calls, each voice and setting applied before its call,
    // made to the original C engine (a USE_RUST_CORE=OFF build) on
    // 2026-11-27 gave these lengths. Its third call is not its first's:
    // the state a synthesis leaves behind (see first_synthesis_sha1).
    assert_eq!(
        in_fresh_process("fresh_process_settings", &[]),
        "39910 16412 40129 40354 40205 40149"
    );
    let text = "Settings stay with their speaker";
    let plain = speaker("en");
    let before = plain.synthesize(text).unwrap();
    let mut quiet = speaker("en");
    quiet.set_volume(10);
    assert!(peak(&quiet.synthesize(text).unwrap()) < peak(&before) / 4);
    assert!(peak(&plain.synthesize(text).unwrap()) > peak(&before) * 9 / 10);
}

#[test]
fn speaking_leaves_phonemes_unchanged() {
    let speaker = speaker("en");
    let text = "Phonemes do not depend on what was spoken before.";
    let before = speaker.phonemes(text).unwrap();
    speaker.synthesize("Something else entirely.").unwrap();
    assert_eq!(speaker.phonemes(text).unwrap(), before);
}

#[test]
fn voices_are_listed() {
    let voices = speaker("en").voices().unwrap();
    assert!(voices.len() > 100, "{} voices", voices.len());
    // The engine writes identifiers with the platform's separator.
    let english = voices
        .iter()
        .find(|v| v.identifier.replace('\\', "/") == "gmw/en")
        .expect("the English voice");
    assert!(english.languages.iter().any(|(name, _)| name == "en"));
}

#[test]
fn errors_say_what_is_wrong() {
    let mut speaker = speaker("en");
    assert!(matches!(
        speaker.set_voice("zz-no-such-voice"),
        Err(Error::VoiceNotFound(_))
    ));
    // The speaker keeps its voice after a failed change.
    assert_eq!(speaker.voice(), "en");
    assert_eq!(speaker.phonemes("hello").unwrap(), "həlˈəʊ");
    assert!(matches!(speaker.phonemes("a\0b"), Err(Error::Invalid(_))));

    let empty = Path::new(env!("CARGO_TARGET_TMPDIR")).join("speech-no-data");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(matches!(Speaker::new(&empty), Err(Error::NoData(_))));

    let other = Path::new(env!("CARGO_TARGET_TMPDIR")).join("speech-other-data");
    std::fs::create_dir_all(other.join("espeak-ng-data")).unwrap();
    std::fs::write(other.join("espeak-ng-data/phontab"), b"").unwrap();
    assert!(matches!(Speaker::new(&other), Err(Error::DataInUse { .. })));
    // The same directory by another spelling is the same engine.
    Speaker::new(data().join("espeak-ng-data")).unwrap();

    assert!(matches!(
        compile_data(source_tree(), &other, &["en"]),
        Err(Error::EngineStarted)
    ));
}

#[test]
fn every_compiler_writes_to_its_own_live_log_stream() {
    // The phoneme compiler closes the stream it is given (as the C engine's
    // does); the dictionary compiler's lines after it show that it got a
    // stream of its own, not the closed one.
    let log = std::fs::read_to_string(data().join("compile.log")).unwrap();
    let at = |text: &str| {
        log.find(text)
            .unwrap_or_else(|| panic!("no {text:?} in {log}"))
    };
    assert!(at("intonation tunes: 0 errors") < at("Compiled phonemes: 0 errors"));
    assert!(at("Compiled phonemes: 0 errors") < at("Using phonemetable: 'en'"));
    assert!(at("Using phonemetable: 'en'") < at("en_rules"));
    assert!(log.contains(" rules, "), "{log}");
}

#[test]
fn languages_are_cmakes_list() {
    let cmake = std::fs::read_to_string(source_tree().join("cmake/data.cmake")).unwrap();
    let list = cmake
        .split_once("list(APPEND _dict_compile_list")
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(list, _)| list)
        .unwrap();
    let names: Vec<&str> = list.split_whitespace().collect();
    assert_eq!(names, LANGUAGES);
}

#[test]
fn version_is_cmakes() {
    let cmake = std::fs::read_to_string(source_tree().join("CMakeLists.txt")).unwrap();
    assert!(
        cmake.contains(&format!("VERSION {}", version())),
        "{}",
        version()
    );
}

/// SHA-1 (FIPS 180-4), for comparing with the hashes the shell tests use.
fn sha1_hex(message: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut padded = message.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&((message.len() as u64) * 8).to_be_bytes());
    for block in padded.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (state, value) in h.iter_mut().zip([a, b, c, d, e]) {
            *state = state.wrapping_add(value);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

#[test]
fn sha1_is_sha1() {
    assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(
        sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
    );
}
