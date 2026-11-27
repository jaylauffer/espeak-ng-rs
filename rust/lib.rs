//! Native parts of the eSpeak NG Rust port.
//!
//! The safe API has no C dependencies. The `c-abi` feature lets the existing
//! engine use these implementations while the remaining pipeline is migrated.
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod alternate_translator;
pub mod async_command;
pub mod character_conversion;
pub mod clause_engine;
pub mod clause_input;
pub mod clause_names;
pub mod clause_punctuation;
#[cfg(feature = "c-abi")]
pub mod cli_io;
#[cfg(all(feature = "c-abi", espeak_native_host))]
mod cli_native;
pub mod commands;
pub mod common_primitives;
pub mod common_text;
pub mod compiler_definition;
pub mod compiler_diagnostic;
pub mod compiler_driver;
pub mod compiler_files;
pub mod compiler_items;
mod compiler_items_tables;
pub mod compiler_manifest;
pub mod compiler_output;
pub mod compiler_program;
pub mod compiler_resource;
pub mod compiler_source;
pub mod compiler_tables;
pub mod core_storage;
pub mod dict_list;
pub mod dictionary;
#[cfg(feature = "c-abi")]
pub mod dictionary_compile;
pub mod dictionary_diagnostic;
pub mod dictionary_storage;
pub mod dictionary_trace;
pub mod emoji_fallback;
pub mod encoding;
pub mod engine_audio;
pub mod engine_driver;
pub mod engine_io;
pub mod engine_lifecycle;
pub mod engine_request;
pub mod envelope;
pub mod events;
pub mod formant;
pub mod generate;
pub mod ieee80;
pub mod intonation;
pub mod intonation_compile;
pub mod klatt;
mod klatt_data;
pub mod language;
pub mod language_options;
pub mod legacy_api;
pub mod lengths;
pub mod letter_lookup;
pub mod letters;
pub mod lookup;
pub mod lookup_list;
pub mod lookup_symbol;
pub mod mbrola;
pub mod mbrola_compile;
pub mod mbrola_fill;
pub mod mbrola_generate;
pub mod mbrola_output;
pub mod mbrola_transport;
pub mod mnemonics;
pub mod name_storage;
pub mod number_digits;
pub mod number_frontend;
pub mod number_lookup;
pub mod number_ordinal;
pub mod number_primitives;
pub mod number_roman;
pub mod output;
pub mod parameter_control;
pub mod phoneme;
pub mod phoneme_assets;
pub mod phoneme_context;
pub mod phoneme_data;
pub mod phoneme_encode;
pub mod phoneme_list;
pub mod phoneme_program;
pub mod phoneme_render;
pub mod phoneme_text;
pub mod phoneme_word;
pub mod replacement;
pub mod rule_compile;
pub mod rule_file;
pub mod rule_match;
pub mod rules;
pub mod smoothing;
pub mod sound_icons;
pub mod spect_compile;
pub mod spect_file;
pub mod spectrum;
#[cfg(feature = "engine")]
pub mod speech;
pub mod speech_player;
pub mod speed;
pub mod splayer;
pub mod ssml;
pub mod ssml_clause;
pub mod ssml_control;
pub mod ssml_engine;
pub mod ssml_parameters;
pub mod ssml_prosody;
pub mod ssml_resource;
pub mod ssml_text;
pub mod ssml_voice;
pub mod status;
pub mod suffix;
pub mod synthesis_parameters;
pub mod text_control;
pub mod translate_clause;
pub mod translate_letter;
pub mod translate_rules;
pub mod translate_word;
pub mod translate_word2;
pub mod translator;
pub mod unicode;
pub mod utf8;
pub mod voice;
pub mod voice_backend;
pub mod voice_catalog;
pub mod voice_control;
pub mod voice_current;
pub mod voice_directive;
pub mod voice_load;
pub mod voice_native;
pub mod voice_reader;
pub mod voice_request;
pub mod voice_selection;
pub mod voice_setup;
pub mod voice_storage;
pub mod wave_memory;
pub mod wavegen;
pub mod wavegen_host;
pub mod word_admission;
pub mod word_helpers;
pub mod word_key;
pub mod word_stress;

#[cfg(feature = "npu")]
pub mod acceleration;
#[cfg(feature = "proactor")]
pub mod async_queue;
#[cfg(feature = "proactor")]
pub mod audio_out;
#[cfg(feature = "proactor")]
pub mod data_io;
#[cfg(feature = "proactor")]
pub mod event_delivery;
#[cfg(all(feature = "proactor", unix))]
pub mod mbrola_process;
#[cfg(feature = "proactor")]
pub mod resident;
#[cfg(feature = "proactor")]
pub mod synthesis_loop;

#[cfg(feature = "c-abi")]
mod crt;
#[cfg(feature = "c-abi")]
mod ffi;

/// The size of a C layout whose size depends on pointer width: `w64` on
/// 64-bit targets, `w32` on 32-bit ones. The C side states the same pair as
/// `(sizeof(void *) == 8 ? w64 : w32)`; both assert their own declarations.
#[allow(dead_code)]
pub(crate) const fn by_pointer_width(w64: usize, w32: usize) -> usize {
    if std::mem::size_of::<usize>() == 8 {
        w64
    } else {
        w32
    }
}
