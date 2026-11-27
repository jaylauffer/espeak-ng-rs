//! Speak text to a WAV file and print its phonemes, through `speech`.
//!
//!     cargo run --release --features engine --example speak -- "Hello world." --out hello.wav
//!
//! The first run compiles the data for its language into
//! target/espeak-ng-data (a few seconds); later runs reuse it.
use espeak_ng_rs::speech::{compile_data, source_tree, PhonemeFormat, Speaker};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
speak: say text with eSpeak NG's engine, write it as a WAV file and print its phonemes

Usage: speak [options] <text>

  <text>            required; the text to speak
  --voice <name>    optional; a voice, such as en-us or en+f3 (default en)
  --out <file>      optional; the WAV file to write (default speech.wav)
  --rate <wpm>      optional; words per minute, 80 to 450 (default 175)
  --data <dir>      optional; compiled espeak-ng-data to use (default: compile
                    the voice's language into target/espeak-ng-data)
  -h, --help        print this

Example:
  cargo run --release --features engine --example speak -- --voice en-us \"Hello world.\"
";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut text, mut voice, mut out, mut rate, mut data) = (
        None,
        "en".to_owned(),
        PathBuf::from("speech.wav"),
        None,
        None,
    );
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return ExitCode::SUCCESS;
            }
            "--voice" | "--out" | "--rate" | "--data" => {
                let Some(value) = args.next() else {
                    eprintln!("{arg} needs a value; pass --help for usage");
                    return ExitCode::FAILURE;
                };
                match arg.as_str() {
                    "--voice" => voice = value,
                    "--out" => out = value.into(),
                    "--data" => data = Some(PathBuf::from(value)),
                    _ => match value.parse() {
                        Ok(wpm) => rate = Some(wpm),
                        Err(_) => {
                            eprintln!("--rate takes words per minute; pass --help for usage");
                            return ExitCode::FAILURE;
                        }
                    },
                }
            }
            _ if text.is_none() => text = Some(arg),
            _ => {
                eprintln!("one text only (quote it); pass --help for usage");
                return ExitCode::FAILURE;
            }
        }
    }
    let Some(text) = text else {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    };
    match run(&text, &voice, &out, rate, data) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("speak: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    text: &str,
    voice: &str,
    out: &PathBuf,
    rate: Option<u32>,
    data: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let data = match data {
        Some(data) => data,
        None => {
            // A language's dictionary is named by the part before any
            // dialect or variant: en-us and en+f3 both use en.
            let language = voice.split(['-', '+']).next().unwrap_or(voice);
            let dir = source_tree().join("target/espeak-ng-data");
            if !dir
                .join(format!("espeak-ng-data/{language}_dict"))
                .is_file()
            {
                eprintln!("compiling the {language} data into {}", dir.display());
                compile_data(source_tree(), &dir, &[language])?;
            }
            dir
        }
    };
    let mut speaker = Speaker::new(&data)?.with_voice(voice)?;
    if let Some(rate) = rate {
        speaker.set_rate(rate);
    }
    for clause in speaker.phonemize(text, PhonemeFormat::default())? {
        let mark = clause.terminator.punctuation().unwrap_or(' ');
        println!("{}{mark}", clause.phonemes);
    }
    let speech = speaker.synthesize(text)?;
    std::fs::write(out, speech.to_wav())?;
    println!(
        "{} ms at {} Hz, {} events, written to {}",
        speech.duration_ms(),
        speech.sample_rate,
        speech.events.len(),
        out.display()
    );
    Ok(())
}
