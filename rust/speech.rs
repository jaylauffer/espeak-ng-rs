//! Speech from Rust: eSpeak NG's engine behind a safe interface.
//!
//! Enable the `engine` feature. Cargo then builds the whole engine, the Rust
//! core and the C side (bridges into Rust and read-only tables), with no CMake
//! step. This module is the interface over it:
//!
//! - [`Speaker::phonemize`] turns text into phonemes clause by clause, with
//!   each clause's punctuation and whether it ends a sentence, as neural
//!   text-to-speech front ends need; [`Speaker::phonemes`] gives one string.
//! - [`Speaker::synthesize`] turns text into 16-bit samples, with word,
//!   sentence, mark and phoneme events at their sample offsets.
//! - [`compile_data`] builds the `espeak-ng-data` the engine reads from
//!   eSpeak NG's sources ([`source_tree`]), with the engine's own compilers.
//!
//! ```no_run
//! use espeak_ng_rs::speech::{compile_data, source_tree, Speaker};
//!
//! let data = compile_data(source_tree(), "target/espeak-data", &["en"])?;
//! let speaker = Speaker::new(&data)?;
//! assert_eq!(speaker.phonemes("Hello world.")?, "həlˈəʊ wˈɜːld");
//! let speech = speaker.synthesize("Hello world.")?;
//! std::fs::write("hello.wav", speech.to_wav())?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The engine keeps its state process-wide, so one engine serves the whole
//! process: every call takes a process-wide lock and runs to completion on the
//! calling thread. A [`Speaker`] holds only its own settings (voice, rate,
//! pitch and the rest) and applies them before each call, so speakers with
//! different settings can be used from any thread. The engine reads one data
//! directory per process; [`Error::DataInUse`] reports a second one.
//!
//! As in eSpeak NG's C engine, a synthesis leaves a little state behind, so
//! the same text spoken twice in one process can differ by a few samples
//! (the C engine gives 30,557, then 30,562, then 30,566 samples for one
//! sentence, and so does this one).
//!
//! Translation and synthesis are CPU work. A host with a proactor or a bounded
//! worker pool should call these functions there, not on its event loop.
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::async_command::Voice as RawVoice;
use crate::events::Event as RawEvent;
use std::ffi::{c_char, c_long, c_void, CStr, CString};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, MutexGuard, PoisonError};

// Signatures as `cli_native.rs` declares the same functions (clashing
// declarations of one symbol are a lint error).
extern "C" {
    fn espeak_Info(path: *mut *const c_char) -> *const c_char;
    fn espeak_ListVoices(selector: *mut RawVoice) -> *const *const RawVoice;
    fn espeak_SetSynthCallback(
        callback: Option<unsafe extern "C" fn(*mut i16, i32, *mut RawEvent) -> i32>,
    );
    fn espeak_TextToPhonemesWithTerminator(
        text: *mut *const c_void,
        text_mode: i32,
        phoneme_mode: i32,
        terminator: *mut i32,
    ) -> *const c_char;
    fn espeak_ng_InitializePath(path: *const c_char);
    fn espeak_ng_Initialize(context: *mut *mut c_void) -> i32;
    fn espeak_ng_InitializeOutput(mode: i32, length: i32, device: *const c_char) -> i32;
    fn espeak_ng_GetSampleRate() -> i32;
    fn espeak_ng_GetStatusCodeMessage(status: i32, buffer: *mut c_char, length: usize);
    fn espeak_ng_ClearErrorContext(context: *mut *mut c_void);
    fn espeak_ng_PrintStatusCodeMessage(status: i32, output: *mut libc::FILE, context: *mut c_void);
    fn espeak_ng_SetParameter(parameter: i32, value: i32, relative: i32) -> i32;
    fn espeak_ng_SetPhonemeEvents(enable: i32, ipa: i32) -> i32;
    fn espeak_ng_SetRandSeed(seed: c_long) -> i32;
    fn espeak_ng_SetVoiceByName(name: *const c_char) -> i32;
    fn espeak_ng_Synthesize(
        text: *const c_void,
        size: usize,
        position: u32,
        position_type: i32,
        end_position: u32,
        flags: u32,
        identifier: *mut u32,
        user_data: *mut c_void,
    ) -> i32;
    fn espeak_ng_Synchronize() -> i32;
    fn espeak_ng_CompileDictionary(
        source: *const c_char,
        name: *const c_char,
        output: *mut libc::FILE,
        flags: i32,
        context: *mut *mut c_void,
    ) -> i32;
    fn espeak_ng_CompileIntonationPath(
        source: *const c_char,
        destination: *const c_char,
        output: *mut libc::FILE,
        context: *mut *mut c_void,
    ) -> i32;
    fn espeak_ng_CompilePhonemeDataPath(
        rate: c_long,
        source: *const c_char,
        destination: *const c_char,
        output: *mut libc::FILE,
        context: *mut *mut c_void,
    ) -> i32;
}

// speak_lib.h and espeak_ng.h.
const OUTPUT_SYNCHRONOUS: i32 = 0x0001;
const POSITION_CHARACTER: i32 = 1;
const CHARS_UTF8: i32 = 1;
const FLAG_SSML: u32 = 0x10;
const FLAG_PHONEMES: u32 = 0x100;
const FLAG_END_PAUSE: u32 = 0x1000;
const PHONEMES_IPA: i32 = 0x02;
const PHONEMES_TIE: i32 = 0x80;
const PARAMETER_RATE: i32 = 1;
const PARAMETER_VOLUME: i32 = 2;
const PARAMETER_PITCH: i32 = 3;
const PARAMETER_RANGE: i32 = 4;
const PARAMETER_WORD_GAP: i32 = 7;
const STATUS_COMPILE_ERROR: i32 = 0x1000_01FF;
const STATUS_VOICE_NOT_FOUND: i32 = 0x1000_06FF;
// The rate the command-line program and CMake compile phoneme data at.
const COMPILE_RATE: c_long = 22050;

/// The languages CMake compiles dictionaries for (cmake/data.cmake).
pub const LANGUAGES: &[&str] = &[
    "ab", "af", "am", "an", "ar", "as", "az", "ba", "be", "bg", "bn", "bpy", "bs", "ca", "chr",
    "cmn", "crh", "cs", "cv", "cy", "da", "de", "el", "en", "eo", "es", "et", "eu", "fa", "fi",
    "fo", "fr", "ga", "gd", "gn", "grc", "gu", "hak", "haw", "he", "hi", "hr", "ht", "hu", "hy",
    "ia", "id", "io", "is", "it", "ja", "jbo", "ka", "kaa", "kk", "kl", "kn", "kok", "ko", "ku",
    "ky", "la", "lb", "lfn", "lij", "lt", "lv", "mi", "mk", "ml", "mn", "mr", "ms", "mto", "mt",
    "my", "nci", "ne", "nl", "nog", "no", "om", "or", "pap", "pa", "piqd", "pl", "ps", "pt", "py",
    "qdb", "quc", "qu", "qya", "ro", "ru", "rup", "sd", "shn", "si", "sjn", "sk", "sl", "smj",
    "sq", "sr", "sv", "sw", "ta", "te", "ti", "th", "tk", "tn", "tr", "tt", "ug", "uk", "ur", "uz",
    "vi", "xex", "yue",
];

/// Where this crate's sources were when it was built: the root holding
/// `phsource`, `dictsource` and `espeak-ng-data`, which [`compile_data`]
/// reads. It names a directory on the build machine.
pub fn source_tree() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// eSpeak NG's version, such as `1.53.0`.
pub fn version() -> String {
    // SAFETY: espeak_Info returns a static NUL-terminated string; a null
    // path pointer asks for no data path.
    unsafe { CStr::from_ptr(espeak_Info(ptr::null_mut())) }
        .to_string_lossy()
        .into_owned()
}

/// What went wrong.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The engine returned this `espeak_ng_STATUS`.
    Engine {
        status: u32,
        message: String,
    },
    /// A data compiler failed; its messages are in `log`.
    Compile {
        status: u32,
        message: String,
        log: PathBuf,
    },
    /// The directory holds no compiled `espeak-ng-data` (no `phontab`).
    NoData(PathBuf),
    /// The engine already reads another data directory; one per process.
    DataInUse {
        requested: PathBuf,
        in_use: PathBuf,
    },
    /// [`compile_data`] was called after the engine had started.
    EngineStarted,
    /// No voice of this name.
    VoiceNotFound(String),
    /// Text or a path held a NUL byte, or a path was not UTF-8.
    Invalid(String),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Engine { status, message } => write!(f, "{message} (status {status:#x})"),
            Error::Compile {
                status,
                message,
                log,
            } => write!(
                f,
                "{message} (status {status:#x}); the compiler's messages are in {}",
                log.display()
            ),
            Error::NoData(path) => write!(
                f,
                "{} holds no compiled espeak-ng-data (no phontab); compile_data builds it",
                path.display()
            ),
            Error::DataInUse { requested, in_use } => write!(
                f,
                "the engine already reads {}, not {}; one data directory per process",
                in_use.display(),
                requested.display()
            ),
            Error::EngineStarted => write!(f, "compile data before the engine first speaks"),
            Error::VoiceNotFound(name) => write!(f, "no voice named {name:?}"),
            Error::Invalid(what) => write!(f, "{what}"),
            Error::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Error::Io(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The process-wide engine: which data it reads and which voice it has
/// loaded (loading a voice reads its dictionary, so it is reloaded only when
/// it changes).
struct Engine {
    data: Option<DataDir>,
    voice: Option<CString>,
    sample_rate: u32,
}

#[derive(Clone)]
struct DataDir {
    /// As given (made absolute), which is what the engine is told.
    path: PathBuf,
    /// For comparing two spellings of one directory.
    canonical: PathBuf,
}

static ENGINE: Mutex<Engine> = Mutex::new(Engine {
    data: None,
    voice: None,
    sample_rate: 0,
});

fn engine() -> MutexGuard<'static, Engine> {
    // The engine's state is the C-ABI engine's, not this Rust value's; a
    // panic elsewhere while the lock was held leaves it usable.
    ENGINE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn c_text(text: &str) -> Result<CString> {
    CString::new(text).map_err(|_| Error::Invalid("text holds a NUL byte".into()))
}

fn c_path(path: &Path) -> Result<CString> {
    let text = path
        .to_str()
        .ok_or_else(|| Error::Invalid(format!("{} is not UTF-8", path.display())))?;
    CString::new(text).map_err(|_| Error::Invalid(format!("{} holds a NUL byte", path.display())))
}

fn status_message(status: i32) -> String {
    let mut buffer = [0 as c_char; 512];
    // SAFETY: the buffer is writable for its whole length, which is passed;
    // the engine writes a NUL-terminated message into it.
    unsafe {
        espeak_ng_GetStatusCodeMessage(status, buffer.as_mut_ptr(), buffer.len());
        CStr::from_ptr(buffer.as_ptr())
    }
    .to_string_lossy()
    .into_owned()
}

/// Free an error context the engine may have filled.
fn clear(context: &mut *mut c_void) {
    if !context.is_null() {
        // SAFETY: the context came from the engine and is freed once here.
        unsafe { espeak_ng_ClearErrorContext(context) };
    }
}

fn check(status: i32) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error::Engine {
            status: status as u32,
            message: status_message(status),
        })
    }
}

/// The engine's data root for `path`: the directory holding
/// `espeak-ng-data`, or `espeak-ng-data` itself (as `espeak_ng_InitializePath`
/// accepts both).
fn data_dir(path: &Path) -> Result<DataDir> {
    let path = std::path::absolute(path)?;
    let data = if path.join("espeak-ng-data/phontab").is_file() {
        path.join("espeak-ng-data")
    } else if path.join("phontab").is_file() {
        path.clone()
    } else {
        return Err(Error::NoData(path));
    };
    // Both spellings name the espeak-ng-data directory itself.
    let canonical = fs::canonicalize(&data)?;
    Ok(DataDir { path, canonical })
}

impl Engine {
    /// Start the engine on `data`, or confirm it already reads it.
    fn open(&mut self, data: &DataDir) -> Result<()> {
        match &self.data {
            Some(open) if open.canonical == data.canonical => Ok(()),
            Some(open) => Err(Error::DataInUse {
                requested: data.path.clone(),
                in_use: open.path.clone(),
            }),
            None => self.start(data),
        }
    }

    fn start(&mut self, data: &DataDir) -> Result<()> {
        let path = c_path(&data.path)?;
        let mut context = ptr::null_mut();
        // SAFETY: the path is NUL-terminated and outlives both calls, which
        // copy it; the context pointer is ours and freed below.
        let status = unsafe {
            espeak_ng_InitializePath(path.as_ptr());
            espeak_ng_Initialize(&mut context)
        };
        clear(&mut context);
        check(status)?;
        // SAFETY: synchronous output with the default buffer and no device;
        // the callback is a plain function that only touches the collector
        // passed as user data.
        unsafe {
            check(espeak_ng_InitializeOutput(
                OUTPUT_SYNCHRONOUS,
                0,
                ptr::null(),
            ))?;
            espeak_SetSynthCallback(Some(synth_callback));
        }
        // SAFETY: a plain query of the initialised engine.
        self.sample_rate = unsafe { espeak_ng_GetSampleRate() }.max(0) as u32;
        self.data = Some(data.clone());
        self.voice = None;
        Ok(())
    }

    fn select(&mut self, voice: &CStr) -> Result<()> {
        if self.voice.as_deref() == Some(voice) {
            return Ok(());
        }
        // A failed load can leave the engine on a partly loaded voice.
        self.voice = None;
        // SAFETY: the name is NUL-terminated and only read during the call.
        let status = unsafe { espeak_ng_SetVoiceByName(voice.as_ptr()) };
        if status == STATUS_VOICE_NOT_FOUND {
            return Err(Error::VoiceNotFound(voice.to_string_lossy().into_owned()));
        }
        check(status)?;
        self.voice = Some(voice.to_owned());
        Ok(())
    }
}

/// How phonemes are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alphabet {
    /// The International Phonetic Alphabet, as UTF-8.
    #[default]
    Ipa,
    /// eSpeak's own ASCII phoneme names, as `espeak-ng -x` prints them.
    Ascii,
}

/// What goes between phonemes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Joiner {
    /// Nothing: phonemes run together within a word.
    #[default]
    None,
    /// This character between every two phonemes, such as `'_'`.
    Separator(char),
    /// This character within multi-letter phoneme names, such as U+0361.
    Tie(char),
}

/// How [`Speaker::phonemize`] writes phonemes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhonemeFormat {
    pub alphabet: Alphabet,
    pub joiner: Joiner,
}

impl PhonemeFormat {
    fn mode(self) -> i32 {
        let alphabet = match self.alphabet {
            Alphabet::Ipa => PHONEMES_IPA,
            Alphabet::Ascii => 0,
        };
        // Bits 8-23 carry the character (speak_lib.h).
        let joiner = match self.joiner {
            Joiner::None => 0,
            Joiner::Separator(c) => ((c as i32) & 0xFFFF) << 8,
            Joiner::Tie(c) => PHONEMES_TIE | (((c as i32) & 0xFFFF) << 8),
        };
        alphabet | joiner
    }
}

/// The intonation a clause ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intonation {
    FullStop,
    Comma,
    Question,
    Exclamation,
    None,
}

/// How a clause ended, as the engine reports it (`CLAUSE_*` in translate.h).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Terminator(pub u32);

impl Terminator {
    const INTONATION: u32 = 0x0000_7000;
    const SENTENCE: u32 = 0x0008_0000;
    const PAUSE: u32 = 0x0000_0FFF;
    const PAUSE_LONG: u32 = 0x0080_0000;
    // The punctuation's value without the flag bits above 0x000FFFFF.
    const PERIOD: u32 = 40 | Self::SENTENCE;
    const QUESTION: u32 = 40 | 0x2000 | Self::SENTENCE;
    const EXCLAMATION: u32 = 45 | 0x3000 | Self::SENTENCE;
    const COMMA: u32 = 20 | 0x1000 | 0x0004_0000;
    const COLON: u32 = 30 | 0x0004_0000;
    const SEMICOLON: u32 = 30 | 0x1000 | 0x0004_0000;

    /// The punctuation that ended the clause, when it was one of
    /// `. ? ! , : ;` (the mapping Piper's phonemizer uses).
    pub fn punctuation(self) -> Option<char> {
        match self.0 & 0x000F_FFFF {
            Self::PERIOD => Some('.'),
            Self::QUESTION => Some('?'),
            Self::EXCLAMATION => Some('!'),
            Self::COMMA => Some(','),
            Self::COLON => Some(':'),
            Self::SEMICOLON => Some(';'),
            _ => None,
        }
    }

    pub fn intonation(self) -> Intonation {
        match self.0 & Self::INTONATION {
            0x0000 => Intonation::FullStop,
            0x1000 => Intonation::Comma,
            0x2000 => Intonation::Question,
            0x3000 => Intonation::Exclamation,
            _ => Intonation::None,
        }
    }

    /// Whether the clause ends a sentence.
    pub fn ends_sentence(self) -> bool {
        self.0 & Self::SENTENCE != 0
    }

    /// The pause after the clause, in milliseconds at the normal rate.
    pub fn pause_ms(self) -> u32 {
        let tens = (self.0 & Self::PAUSE) * 10;
        if self.0 & Self::PAUSE_LONG != 0 {
            tens * 32
        } else {
            tens
        }
    }
}

/// One clause of [`Speaker::phonemize`]'s result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clause {
    pub phonemes: String,
    pub terminator: Terminator,
}

/// A voice the data offers ([`Speaker::voices`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voice {
    pub name: String,
    /// Its file under `espeak-ng-data/voices` or `lang`, such as `gmw/en-US`,
    /// with the platform's path separator (`gmw\en-US` on Windows), as the C
    /// engine gives it.
    pub identifier: String,
    /// The languages it speaks, most preferred (lowest priority) first, such
    /// as `("en-us", 2)`.
    pub languages: Vec<(String, u8)>,
    pub gender: Gender,
    /// In years, when the voice states one.
    pub age: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gender {
    Unspecified,
    Male,
    Female,
    Neutral,
}

/// What happened at a point in the speech.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// A word starts; its number in the text, counting from 1.
    Word(u32),
    /// A sentence starts; its number, counting from 1.
    Sentence(u32),
    /// An SSML `<mark name="...">`.
    Mark(String),
    /// An SSML `<audio>` element to be played here.
    Play(String),
    /// A clause or sentence ends.
    End,
    /// A phoneme starts (when [`Speaker::set_phoneme_events`] asks for them).
    Phoneme(String),
}

/// An event in [`Speech`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: EventKind,
    /// Where in the text, in characters, as the engine counts them (the
    /// first character is 1).
    pub text_position: u32,
    /// For a word, its length in characters.
    pub text_length: u32,
    /// Where in [`Speech::samples`].
    pub sample: usize,
    /// The same point in milliseconds.
    pub time_ms: u32,
}

/// Synthesized speech: mono 16-bit samples.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Speech {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
    pub events: Vec<Event>,
}

impl Speech {
    /// A WAV file of the samples (PCM, mono, 16 bits).
    pub fn to_wav(&self) -> Vec<u8> {
        let data = (self.samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&self.sample_rate.to_le_bytes());
        wav.extend_from_slice(&(self.sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes()); // block align
        wav.extend_from_slice(&16u16.to_le_bytes()); // bits
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data.to_le_bytes());
        for sample in &self.samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }

    /// The speech's length in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            0
        } else {
            self.samples.len() as u64 * 1000 / u64::from(self.sample_rate)
        }
    }
}

/// Where the synthesis callback puts what the engine produces.
struct Collector {
    speech: Speech,
}

impl Collector {
    fn push(&mut self, event: &RawEvent) {
        let number = i32::from_ne_bytes([event.id[0], event.id[1], event.id[2], event.id[3]]);
        let name = || {
            let pointer = event.name_pointer() as *const c_char;
            if pointer.is_null() {
                String::new()
            } else {
                // SAFETY: mark and audio events point at NUL-terminated names
                // in the engine's name data, live for this callback.
                unsafe { CStr::from_ptr(pointer) }
                    .to_string_lossy()
                    .into_owned()
            }
        };
        let kind = match event.kind {
            1 => EventKind::Word(number.max(0) as u32),
            2 => EventKind::Sentence(number.max(0) as u32),
            3 => EventKind::Mark(name()),
            4 => EventKind::Play(name()),
            5 => EventKind::End,
            7 => {
                let end = event.id.iter().position(|&b| b == 0).unwrap_or(8);
                EventKind::Phoneme(String::from_utf8_lossy(&event.id[..end]).into_owned())
            }
            8 => {
                self.speech.sample_rate = number.max(0) as u32;
                return;
            }
            // 6, the end of the message, is the engine's bookkeeping.
            _ => return,
        };
        self.speech.events.push(Event {
            kind,
            text_position: event.text_position.max(0) as u32,
            text_length: event.length.max(0) as u32,
            sample: event.sample.max(0) as usize,
            time_ms: event.audio_position.max(0) as u32,
        });
    }
}

/// The engine's synthesis callback (`t_espeak_callback`).
unsafe extern "C" fn synth_callback(wav: *mut i16, count: i32, events: *mut RawEvent) -> i32 {
    if events.is_null() {
        return 0;
    }
    // SAFETY: the engine passes an event list ended by an event of kind 0;
    // every event carries the user data given to espeak_ng_Synthesize.
    let user = unsafe { (*events).user_data };
    if user == 0 {
        return 0;
    }
    // SAFETY: `Speaker::speak` passes a live, exclusively borrowed Collector
    // as user data and holds the engine lock until synthesis has finished.
    let collector = unsafe { &mut *(user as *mut Collector) };
    if !wav.is_null() && count > 0 {
        // SAFETY: the engine passes `count` initialised samples at `wav`.
        let samples = unsafe { std::slice::from_raw_parts(wav, count as usize) };
        collector.speech.samples.extend_from_slice(samples);
    }
    let mut event = events;
    // SAFETY: the list is terminated by kind 0, so each step stays within it.
    unsafe {
        while (*event).kind != 0 {
            collector.push(&*event);
            event = event.add(1);
        }
    }
    0
}

/// A voice and its settings, speaking through the process-wide engine.
#[derive(Clone, Debug)]
pub struct Speaker {
    data: PathBuf,
    voice: CString,
    rate: i32,
    volume: i32,
    pitch: i32,
    range: i32,
    word_gap: i32,
    seed: Option<i64>,
    phoneme_events: Option<Alphabet>,
}

impl Speaker {
    /// A speaker using the voice `en` and the engine's default settings. The
    /// first speaker in a process starts the engine on `data`: the directory
    /// holding a compiled `espeak-ng-data` ([`compile_data`] returns one), or
    /// `espeak-ng-data` itself. The voice is loaded when first used.
    pub fn new(data: impl AsRef<Path>) -> Result<Speaker> {
        let dir = data_dir(data.as_ref())?;
        engine().open(&dir)?;
        Ok(Speaker {
            data: dir.path,
            voice: c"en".to_owned(),
            rate: 175,
            volume: 100,
            pitch: 50,
            range: 50,
            word_gap: 0,
            seed: None,
            phoneme_events: None,
        })
    }

    /// Use the voice `name`: a language such as `en-us`, a voice file's name,
    /// or either with a variant, such as `en+f3` (`espeak-ng -v`'s names).
    pub fn set_voice(&mut self, name: &str) -> Result<()> {
        let voice = c_text(name)?;
        let mut engine = self.engine()?;
        engine.select(&voice)?;
        self.voice = voice;
        Ok(())
    }

    /// The same speaker with the voice `name` ([`Speaker::set_voice`]).
    pub fn with_voice(mut self, name: &str) -> Result<Speaker> {
        self.set_voice(name)?;
        Ok(self)
    }

    pub fn voice(&self) -> &str {
        self.voice.to_str().unwrap_or_default()
    }

    /// Words per minute, 80 to 450; 175 is the default.
    pub fn set_rate(&mut self, words_per_minute: u32) {
        self.rate = words_per_minute.min(i32::MAX as u32) as i32;
    }

    /// 0 is silent, 100 the default; above 100 may distort.
    pub fn set_volume(&mut self, volume: u32) {
        self.volume = volume.min(i32::MAX as u32) as i32;
    }

    /// Base pitch, 0 to 100; 50 is the default.
    pub fn set_pitch(&mut self, pitch: u32) {
        self.pitch = pitch.min(100) as i32;
    }

    /// Pitch range, 0 (monotone) to 100; 50 is the default.
    pub fn set_range(&mut self, range: u32) {
        self.range = range.min(100) as i32;
    }

    /// Extra pause between words, in tens of milliseconds at the default rate.
    pub fn set_word_gap(&mut self, tens_of_ms: u32) {
        self.word_gap = tens_of_ms.min(i32::MAX as u32) as i32;
    }

    /// Seed the engine's random numbers before each synthesis (`espeak-ng -D`
    /// seeds with 1). The engine also carries a few samples of state from one
    /// synthesis to the next, as eSpeak NG's C engine always has, so a seeded
    /// call repeats exactly only after the same history: the first synthesis
    /// after the engine starts gives what `espeak-ng -D` gives.
    pub fn set_seed(&mut self, seed: Option<i64>) {
        self.seed = seed;
    }

    /// Report each phoneme as an [`EventKind::Phoneme`], written in
    /// `alphabet`; `None` (the default) reports none.
    pub fn set_phoneme_events(&mut self, alphabet: Option<Alphabet>) {
        self.phoneme_events = alphabet;
    }

    /// The engine's output sample rate, in Hz.
    pub fn sample_rate(&self) -> Result<u32> {
        Ok(self.engine()?.sample_rate)
    }

    /// The voices the data offers.
    pub fn voices(&self) -> Result<Vec<Voice>> {
        let _engine = self.engine()?;
        let mut voices = Vec::new();
        // SAFETY: a null selector lists every voice; the engine returns a
        // NULL-terminated array of voices that stays valid until the next
        // listing, which the held lock prevents. Each string field is
        // NUL-terminated; `languages` is a list of (priority byte, name, NUL)
        // ended by an empty name.
        unsafe {
            let mut entry = espeak_ListVoices(ptr::null_mut());
            if entry.is_null() {
                return Ok(voices);
            }
            while !(*entry).is_null() {
                let raw = &**entry;
                let text = |p: *const c_char| {
                    if p.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(p).to_string_lossy().into_owned()
                    }
                };
                let mut languages = Vec::new();
                let mut p = raw.languages as *const u8;
                while !p.is_null() && *p != 0 {
                    let priority = *p;
                    let name = CStr::from_ptr(p.add(1).cast());
                    languages.push((name.to_string_lossy().into_owned(), priority));
                    p = p.add(1 + name.to_bytes().len() + 1);
                }
                voices.push(Voice {
                    name: text(raw.name),
                    identifier: text(raw.identifier),
                    languages,
                    gender: match raw.gender {
                        1 => Gender::Male,
                        2 => Gender::Female,
                        3 => Gender::Neutral,
                        _ => Gender::Unspecified,
                    },
                    age: (raw.age != 0).then_some(raw.age),
                });
                entry = entry.add(1);
            }
        }
        Ok(voices)
    }

    /// The text's phonemes in IPA, clause by clause, separated by spaces.
    pub fn phonemes(&self, text: &str) -> Result<String> {
        let clauses = self.phonemize(text, PhonemeFormat::default())?;
        let parts: Vec<&str> = clauses
            .iter()
            .map(|clause| clause.phonemes.as_str())
            .filter(|phonemes| !phonemes.is_empty())
            .collect();
        Ok(parts.join(" "))
    }

    /// The text's phonemes, one [`Clause`] per clause the engine reads, each
    /// with the punctuation that ended it.
    pub fn phonemize(&self, text: &str, format: PhonemeFormat) -> Result<Vec<Clause>> {
        let text = c_text(text)?;
        let mut engine = self.engine()?;
        engine.select(&self.voice)?;
        let mode = format.mode();
        let mut clauses = Vec::new();
        let mut cursor = text.as_ptr().cast::<c_void>();
        while !cursor.is_null() {
            let mut terminator = 0;
            // SAFETY: `cursor` points at NUL-terminated text: first ours, then
            // the engine's own decoder buffer, which it moves the cursor into
            // and which lives until the next translation (the lock is held).
            // The returned phonemes are NUL-terminated and live until then.
            let phonemes = unsafe {
                let result = espeak_TextToPhonemesWithTerminator(
                    &mut cursor,
                    CHARS_UTF8,
                    mode,
                    &mut terminator,
                );
                if result.is_null() {
                    return Err(Error::Invalid(
                        "the engine could not decode the text".into(),
                    ));
                }
                CStr::from_ptr(result).to_string_lossy().into_owned()
            };
            clauses.push(Clause {
                phonemes,
                terminator: Terminator(terminator as u32),
            });
        }
        Ok(clauses)
    }

    /// Speak the text. `[[ ]]` marks phoneme input, as for `espeak-ng`.
    pub fn synthesize(&self, text: &str) -> Result<Speech> {
        self.speak(text, 0)
    }

    /// Speak SSML (`<speak>...</speak>`); `<mark>` gives [`EventKind::Mark`].
    pub fn synthesize_ssml(&self, ssml: &str) -> Result<Speech> {
        self.speak(ssml, FLAG_SSML)
    }

    fn speak(&self, text: &str, flags: u32) -> Result<Speech> {
        let text = c_text(text)?;
        let mut engine = self.engine()?;
        engine.select(&self.voice)?;
        self.apply()?;
        let mut collector = Collector {
            speech: Speech {
                sample_rate: engine.sample_rate,
                ..Speech::default()
            },
        };
        let size = text.as_bytes_with_nul().len();
        // The command-line program's flags, with the text given as UTF-8.
        let flags = CHARS_UTF8 as u32 | FLAG_PHONEMES | FLAG_END_PAUSE | flags;
        // SAFETY: synchronous output, so synthesis has finished and the
        // callback has returned for the last time before Synthesize returns;
        // the collector outlives the calls and nothing else borrows it. The
        // text is NUL-terminated and `size` counts its bytes and the NUL.
        let status = unsafe {
            espeak_ng_Synthesize(
                text.as_ptr().cast(),
                size,
                0,
                POSITION_CHARACTER,
                0,
                flags,
                ptr::null_mut(),
                (&mut collector as *mut Collector).cast(),
            )
        };
        check(status)?;
        // SAFETY: a plain call on the initialised engine; in synchronous mode
        // it returns at once.
        check(unsafe { espeak_ng_Synchronize() })?;
        Ok(collector.speech)
    }

    /// Lock the engine, started on this speaker's data.
    fn engine(&self) -> Result<MutexGuard<'static, Engine>> {
        let mut engine = engine();
        match &engine.data {
            Some(open) if open.path == self.data => {}
            _ => {
                let dir = data_dir(&self.data)?;
                engine.open(&dir)?;
            }
        }
        Ok(engine)
    }

    /// Apply this speaker's settings; the caller holds the engine lock.
    fn apply(&self) -> Result<()> {
        for (parameter, value) in [
            (PARAMETER_RATE, self.rate),
            (PARAMETER_VOLUME, self.volume),
            (PARAMETER_PITCH, self.pitch),
            (PARAMETER_RANGE, self.range),
            (PARAMETER_WORD_GAP, self.word_gap),
        ] {
            // SAFETY: plain settings calls on the initialised engine.
            check(unsafe { espeak_ng_SetParameter(parameter, value, 0) })?;
        }
        let (enable, ipa) = match self.phoneme_events {
            None => (0, 0),
            Some(Alphabet::Ascii) => (1, 0),
            Some(Alphabet::Ipa) => (1, 1),
        };
        // SAFETY: as above.
        check(unsafe { espeak_ng_SetPhonemeEvents(enable, ipa) })?;
        if let Some(seed) = self.seed {
            // SAFETY: as above; c_long is 32 bits on Windows, so the seed is
            // truncated there, as `long` truncates it for C callers.
            check(unsafe { espeak_ng_SetRandSeed(seed as c_long) })?;
        }
        Ok(())
    }
}

/// Build `espeak-ng-data` under `out` from eSpeak NG's sources (`sources`
/// holds `phsource`, `dictsource` and `espeak-ng-data`; [`source_tree`] is
/// this crate's own), as CMake's `data` target does: the intonations, the
/// phoneme data, and a dictionary for each of `languages` ([`LANGUAGES`] is
/// every one). The sources are copied under `out` first and never written.
/// The compilers' messages go to `out/compile.log`.
///
/// Returns `out`, the directory to give [`Speaker::new`]. Compile before the
/// engine first speaks in this process: afterwards [`Error::EngineStarted`].
pub fn compile_data(
    sources: impl AsRef<Path>,
    out: impl AsRef<Path>,
    languages: &[&str],
) -> Result<PathBuf> {
    let sources = sources.as_ref();
    let out = std::path::absolute(out.as_ref())?;
    let mut engine = engine();
    if engine.data.is_some() {
        return Err(Error::EngineStarted);
    }

    let data = out.join("espeak-ng-data");
    let phsource = out.join("phsource");
    let dictsource = out.join("dictsource");
    fs::create_dir_all(data.join("voices"))?;
    fs::create_dir_all(&dictsource)?;
    copy_tree(&sources.join("espeak-ng-data/lang"), &data.join("lang"))?;
    copy_tree(
        &sources.join("espeak-ng-data/voices/!v"),
        &data.join("voices/!v"),
    )?;
    copy_tree(&sources.join("phsource"), &phsource)?;
    let dictionaries = sources.join("dictsource");
    for language in languages {
        for file in dictionary_files(&dictionaries, language)? {
            let name = file.file_name().expect("a dictionary file name");
            fs::copy(&file, dictsource.join(name))?;
        }
    }

    // Each compiler call writes to its own stream on this file (LogStream).
    let log_path = out.join("compile.log");
    fs::File::create(&log_path)?;
    let compiled = |status: i32, context: &mut *mut c_void| -> Result<()> {
        if status != 0 {
            if let Ok(stream) = LogStream::open(&log_path) {
                // SAFETY: a stream of our own; the context came from the engine.
                unsafe { espeak_ng_PrintStatusCodeMessage(status, stream.0, *context) };
                stream.close();
            }
        }
        clear(context);
        if status == 0 {
            Ok(())
        } else {
            Err(Error::Compile {
                status: status as u32,
                message: status_message(status),
                log: log_path.clone(),
            })
        }
    };

    let data_c = c_path(&data)?;
    let phsource_c = c_path(&phsource)?;
    let mut context = ptr::null_mut();
    let stream = LogStream::open(&log_path)?;
    // SAFETY: NUL-terminated paths outliving the calls; an open stream given
    // over to the compiler; the context is ours. The intonation compiler
    // reads `<data>/../phsource`.
    let status = unsafe {
        espeak_ng_InitializePath(data_c.as_ptr());
        espeak_ng_CompileIntonationPath(data_c.as_ptr(), data_c.as_ptr(), stream.0, &mut context)
    };
    // It leaves the stream open when it completes, with or without errors in
    // the source, and closes it when it fails to read or write.
    if status == 0 || status == STATUS_COMPILE_ERROR {
        stream.close();
    } else {
        stream.give_up();
    }
    compiled(status, &mut context)?;
    let stream = LogStream::open(&log_path)?;
    // SAFETY: as above.
    let status = unsafe {
        espeak_ng_CompilePhonemeDataPath(
            COMPILE_RATE,
            phsource_c.as_ptr(),
            data_c.as_ptr(),
            stream.0,
            &mut context,
        )
    };
    // It closes the stream when it finishes (whatever its status then) and
    // when its output fails; only an early failure leaves it open.
    stream.give_up();
    compiled(status, &mut context)?;

    let dir = DataDir {
        path: out.clone(),
        canonical: fs::canonicalize(&data)?,
    };
    engine.start(&dir)?;
    // The dictionary compiler takes a directory ending in a separator.
    let mut source = c_path(&dictsource)?.into_bytes();
    source.push(std::path::MAIN_SEPARATOR as u8);
    let source = CString::new(source).expect("no NUL in a checked path");
    for language in languages {
        let voice = c_text(language)?;
        // Selecting the language may complain that its dictionary does not
        // exist yet; that is the dictionary being compiled.
        engine.select(&voice)?;
        let stream = LogStream::open(&log_path)?;
        // SAFETY: as above; a null name compiles the selected voice's
        // dictionary into the data directory.
        let status = unsafe {
            espeak_ng_CompileDictionary(source.as_ptr(), ptr::null(), stream.0, 0, &mut context)
        };
        // The dictionary compiler never closes its stream.
        stream.close();
        compiled(status, &mut context)?;
        // The voice was loaded before its dictionary existed.
        engine.voice = None;
    }
    Ok(out)
}

/// The files CMake copies to compile `language`'s dictionary
/// (cmake/data.cmake): its rules and list, the extra list when there is one,
/// and its emoji list.
fn dictionary_files(dictsource: &Path, language: &str) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for suffix in ["_rules", "_list"] {
        let file = dictsource.join(format!("{language}{suffix}"));
        if !file.is_file() {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no dictionary source {}", file.display()),
            )));
        }
        files.push(file);
    }
    let extra = dictsource.join(format!("extra/{language}_listx"));
    let listx = dictsource.join(format!("{language}_listx"));
    if extra.is_file() {
        files.push(extra);
    } else if listx.is_file() {
        files.push(listx);
    }
    let emoji = dictsource.join(format!("{language}_emoji"));
    if emoji.is_file() {
        files.push(emoji);
    }
    Ok(files)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// A C stream appending to the compile log, for one compiler call.
///
/// The compilers' public API differs in who closes the stream it is given,
/// as eSpeak NG's C engine always has (the command-line program passes
/// stdout or stderr, which they never close): the intonation compiler closes
/// it when it fails to read or write, the phoneme compiler when it finishes
/// or its output fails, the dictionary compiler never. So each call gets its
/// own stream, and the caller says which way it ended: [`LogStream::close`]
/// where the compiler left it open, [`LogStream::give_up`] where it closed
/// it or may have. Nothing closes a stream on drop, so it is closed at most
/// once; a stream an early failure left open is not reused (a bounded leak).
struct LogStream(*mut libc::FILE);

impl LogStream {
    fn open(path: &Path) -> Result<LogStream> {
        let name = c_path(path)?;
        // SAFETY: NUL-terminated name and mode.
        let file = unsafe { libc::fopen(name.as_ptr(), c"a".as_ptr()) };
        if file.is_null() {
            return Err(Error::Io(io::Error::last_os_error()));
        }
        Ok(LogStream(file))
    }

    /// Close a stream the compiler left open.
    fn close(self) {
        // SAFETY: opened by fopen, still open, and closed only here.
        unsafe { libc::fclose(self.0) };
    }

    /// Never touch a stream the compiler closed, or may have.
    fn give_up(self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminators_decode_as_piper_reads_them() {
        let period = Terminator(40 | 0x0008_0000);
        assert_eq!(period.punctuation(), Some('.'));
        assert!(period.ends_sentence());
        assert_eq!(period.intonation(), Intonation::FullStop);
        assert_eq!(period.pause_ms(), 400);
        let comma = Terminator(20 | 0x1000 | 0x0004_0000);
        assert_eq!(comma.punctuation(), Some(','));
        assert!(!comma.ends_sentence());
        assert_eq!(comma.intonation(), Intonation::Comma);
        let question = Terminator(40 | 0x2000 | 0x0008_0000);
        assert_eq!(question.punctuation(), Some('?'));
        assert_eq!(question.intonation(), Intonation::Question);
        assert_eq!(Terminator(0x4000).intonation(), Intonation::None);
        assert_eq!(Terminator(5 | 0x0080_0000).pause_ms(), 1600);
    }

    #[test]
    fn phoneme_modes_match_speak_lib() {
        assert_eq!(PhonemeFormat::default().mode(), 0x02);
        let ascii = PhonemeFormat {
            alphabet: Alphabet::Ascii,
            joiner: Joiner::Separator('_'),
        };
        assert_eq!(ascii.mode(), (b'_' as i32) << 8);
        let tie = PhonemeFormat {
            alphabet: Alphabet::Ipa,
            joiner: Joiner::Tie('\u{361}'),
        };
        assert_eq!(tie.mode(), 0x02 | 0x80 | (0x361 << 8));
    }

    #[test]
    fn wav_header_states_its_lengths() {
        let speech = Speech {
            samples: vec![1, -2, 3],
            sample_rate: 22050,
            events: Vec::new(),
        };
        let wav = speech.to_wav();
        assert_eq!(wav.len(), 44 + 6);
        assert_eq!(&wav[4..8], &(36u32 + 6).to_le_bytes());
        assert_eq!(&wav[24..28], &22050u32.to_le_bytes());
        assert_eq!(&wav[40..44], &6u32.to_le_bytes());
        assert_eq!(&wav[44..], &[1, 0, 0xFE, 0xFF, 3, 0]);
        assert_eq!(speech.duration_ms(), 0);
    }
}
