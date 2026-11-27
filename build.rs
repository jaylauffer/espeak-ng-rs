// Two ways to build the engine:
//
// - CMake (`ESPEAK_NATIVE_HOST=1`): CMake compiles the C side itself and links
//   this crate's static library into libespeak-ng.
// - Cargo alone (the `engine` feature): this script compiles the C side, which
//   is only bridges into Rust and read-only tables, so that `speech::Speaker`
//   works with nothing but `cargo build`.
//
// Without either, Cargo's standalone tests must not export adapters that
// require the C host.
use std::env;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(espeak_native_host)");
    println!("cargo:rerun-if-env-changed=ESPEAK_NATIVE_HOST");
    let cmake_host = match env::var("ESPEAK_NATIVE_HOST") {
        Ok(value) if value == "1" => true,
        Err(env::VarError::NotPresent) => false,
        _ => panic!("ESPEAK_NATIVE_HOST must be unset or 1 (the CMake engine host)"),
    };
    if cmake_host || cfg!(feature = "engine") {
        println!("cargo:rustc-cfg=espeak_native_host");
    }
    #[cfg(feature = "engine")]
    engine::compile();
}

#[cfg(feature = "engine")]
mod engine {
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};

    /// The library's C sources in a CMake `USE_RUST_CORE` build
    /// (src/libespeak-ng/CMakeLists.txt), without the async and MBROLA options.
    const C_SOURCES: &[&str] = &[
        "common.c",
        "error.c",
        "compiledata.c",
        "compiledict.c",
        "dictionary.c",
        "langopts.c",
        "numbers.c",
        "readclause.c",
        "soundicon.c",
        "spect.c",
        "ssml.c",
        "tr_languages.c",
        "translate.c",
        "translateword.c",
        "voices.c",
        "speech.c",
        "espeak_api.c",
        "rust_clause_postprocess.c",
        "rust_synthdata.c",
        "rust_synthesize.c",
        "rust_wavegen.c",
        "rust_mbrola_compile.c",
        "rust_mbrola.c",
    ];

    fn manifest_dir() -> PathBuf {
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
    }

    pub fn compile() {
        let root = manifest_dir();
        let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
        let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
        let msvc = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc");

        let config_dir = out.join("include");
        fs::create_dir_all(&config_dir).expect("create the config.h directory");
        write_config_h(&config_dir.join("config.h"), &target_os, msvc);

        let lib = root.join("src/libespeak-ng");
        let mut build = cc::Build::new();
        for source in C_SOURCES {
            let path = lib.join(source);
            println!("cargo:rerun-if-changed={}", path.display());
            build.file(path);
        }
        for dir in ["src/include/espeak-ng", "src/include/compat"] {
            rerun_if_headers_changed(&root.join(dir));
        }
        rerun_if_headers_changed(&lib);
        build
            .include(&config_dir)
            .include(root.join("src/include"))
            .include(root.join("src/include/compat"))
            .include(root.join("src/ucd-tools/src/include"))
            .include(root.join("src/speechPlayer/include"))
            .include(&lib)
            .define("USE_RUST_CORE", "1")
            .define("LIBESPEAK_NG_EXPORT", "1")
            // Only the fallback when no data path is given; `Speaker` gives one.
            .define("PATH_ESPEAK_DATA", "\"/usr/share/espeak-ng-data\"")
            // The C files are bridges; their warnings are CMake's business
            // (src/libespeak-ng/CMakeLists.txt states the warning set).
            .warnings(false);
        if env::var_os("CARGO_FEATURE_PROACTOR").is_some() {
            build.define("USE_PROACTOR", "1");
        }
        if env::var_os("CARGO_FEATURE_AUDIO").is_some() {
            build.define("USE_RUST_AUDIO", "1");
        }
        if msvc {
            // The C sources check layouts with C11 _Static_assert (CMakeLists.txt).
            build.flag("/std:c11");
        } else {
            build
                .flag("-fwrapv")
                .flag("-fno-exceptions")
                .flag("-fvisibility=hidden");
        }
        build.compile("espeak_ng_c_bridges");
    }

    /// cmake/config.cmake's checks, answered for the target instead of probed.
    fn write_config_h(path: &Path, target_os: &str, msvc: bool) {
        let bsd = matches!(
            target_os,
            "macos"
                | "ios"
                | "tvos"
                | "watchos"
                | "visionos"
                | "freebsd"
                | "netbsd"
                | "openbsd"
                | "dragonfly"
        );
        let have = |yes: bool| if yes { 1 } else { 0 };
        let text = format!(
            "/* Written by build.rs for a Cargo build of the engine (see cmake/config.cmake). */\n\
             #define HAVE_MKSTEMP {mkstemp}\n\
             #define HAVE_NBTOOL_CONFIG_H 0\n\
             #define HAVE_DECL_OPTRESET {optreset}\n\
             #define HAVE_SYS_ENDIAN_H {endian}\n\
             #define HAVE_ISWBLANK 1\n\
             \n\
             #define USE_ASYNC 0\n\
             #define USE_KLATT 1\n\
             #define USE_LIBPCAUDIO 0\n\
             #define USE_LIBSONIC 0\n\
             #define USE_MBROLA 0\n\
             #define USE_SPEECHPLAYER 1\n\
             \n\
             #define PACKAGE_VERSION \"{version}\"\n",
            mkstemp = have(!msvc && target_os != "windows"),
            optreset = have(bsd),
            endian = have(bsd),
            version = engine_version(),
        );
        // Rewriting an unchanged file would rebuild every C object.
        if fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
            fs::write(path, text).expect("write config.h");
        }
    }

    /// The engine's version is the CMake project's, not this crate's.
    fn engine_version() -> String {
        let cmake = manifest_dir().join("CMakeLists.txt");
        println!("cargo:rerun-if-changed={}", cmake.display());
        let text = fs::read_to_string(&cmake).expect("read CMakeLists.txt");
        let after = text
            .split_once("project(espeak-ng")
            .and_then(|(_, rest)| rest.split_once("VERSION"))
            .map(|(_, rest)| rest.trim_start())
            .expect("CMakeLists.txt names the project's VERSION");
        after
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .next()
            .filter(|version| !version.is_empty())
            .expect("a dotted version after VERSION")
            .to_owned()
    }

    fn rerun_if_headers_changed(dir: &Path) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "h") {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
}
