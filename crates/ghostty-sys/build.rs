use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

fn zig_target(target: &str) -> &'static str {
    match target {
        "aarch64-apple-darwin" => "aarch64-macos",
        "x86_64-apple-darwin" => "x86_64-macos",
        "aarch64-unknown-linux-gnu" => "aarch64-linux-gnu",
        "x86_64-unknown-linux-gnu" => "x86_64-linux-gnu",
        other => panic!("polar-ghostty-sys: no Zig target for {other}"),
    }
}

fn ghostty_source() -> PathBuf {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let source = manifest.join("../../vendor/ghostty");
    if !source.join("build.zig").exists() {
        panic!(
            "vendor/ghostty is empty. Run `git submodule update --init --depth 1` in the repository."
        );
    }
    source.canonicalize().unwrap()
}

fn answer(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}

fn unchanged_commit(source: &Path) -> Option<String> {
    let git = |args: &[&str]| {
        answer(
            Command::new("git")
                .arg("-C")
                .arg(source)
                .args(args)
                .env("GIT_OPTIONAL_LOCKS", "0")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE"),
        )
    };
    let is_its_own_repository = git(&["rev-parse", "--show-prefix"])?.is_empty();
    let is_unchanged = git(&["status", "--porcelain", "--untracked-files=all"])?.is_empty();
    (is_its_own_repository && is_unchanged).then(|| git(&["rev-parse", "HEAD"]))?
}

fn shared_library(source: &Path, zig: &str, options: &[String]) -> Option<PathBuf> {
    let commit = unchanged_commit(source)?;
    let version = answer(Command::new(zig).arg("version"))?;
    let caches = match cfg!(target_os = "macos") {
        true => "Library/Caches",
        false => ".cache",
    };
    let options = options.join("").replace("-D", "-");
    Some(
        PathBuf::from(env::var_os("HOME")?)
            .join(caches)
            .join("polar-ghostty-sys")
            .join(format!("{commit}-zig-{version}{options}.a")),
    )
}

fn share(library: &Path, shared: &Path) -> io::Result<()> {
    let unfinished = shared.with_extension(format!("{}.partial", process::id()));
    fs::create_dir_all(shared.parent().unwrap())?;
    fs::copy(library, &unfinished)?;
    fs::rename(&unfinished, shared)
}

fn run_zig(zig: &str, options: &[String], source: &Path, out: &Path) -> PathBuf {
    let status = Command::new(zig)
        .current_dir(source)
        .arg("build")
        .args(options)
        .arg("--prefix")
        .arg(out.join("zig-out"))
        .arg("--cache-dir")
        .arg(out.join("zig-cache"))
        .status()
        .unwrap_or_else(|error| {
            panic!(
                "could not run {zig:?}; libghostty-vt needs Zig 0.17 (brew install zig): {error}"
            )
        });
    assert!(
        status.success(),
        "zig build of libghostty-vt failed: {status}"
    );
    out.join("zig-out/lib/libghostty-vt.a")
}

fn build_library(source: &Path, out: &Path) -> PathBuf {
    let zig = env::var("ZIG").unwrap_or_else(|_| "zig".into());
    let target = zig_target(&env::var("TARGET").unwrap());
    let options = [
        "-Demit-lib-vt".to_owned(),
        "-Demit-xcframework=false".to_owned(),
        "-Doptimize=ReleaseFast".to_owned(),
        format!("-Dtarget={target}"),
    ];
    let lib = out.join("lib");
    let library = lib.join("libghostty-vt.a");
    fs::create_dir_all(&lib).unwrap();

    let shared = shared_library(source, &zig, &options);
    if let Some(shared) = &shared
        && fs::copy(shared, &library).is_ok()
    {
        return lib;
    }
    fs::copy(run_zig(&zig, &options, source, out), &library).unwrap();
    if let Some(shared) = &shared
        && share(&library, shared).is_ok()
    {
        fs::remove_dir_all(out.join("zig-cache")).ok();
        fs::remove_dir_all(out.join("zig-out")).ok();
    }
    lib
}

fn generate_bindings(source: &Path, out: &Path) {
    let include = source.join("include");
    let mut builder = bindgen::Builder::default()
        .header(include.join("ghostty/vt.h").to_string_lossy())
        .clang_arg(format!("-I{}", include.display()));
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && let Ok(sdk) = Command::new("xcrun").arg("--show-sdk-path").output()
    {
        let sdk = String::from_utf8_lossy(&sdk.stdout);
        builder = builder.clang_arg(format!("-isysroot{}", sdk.trim()));
    }
    builder
        .allowlist_function("ghostty_.*")
        .allowlist_type("Ghostty.*")
        .allowlist_var("GHOSTTY_.*")
        .prepend_enum_name(false)
        .derive_default(true)
        .generate_comments(false)
        .layout_tests(false)
        .generate()
        .expect("bindgen could not read ghostty/vt.h")
        .write_to_file(out.join("bindings.rs"))
        .unwrap();
}

fn main() {
    let source = ghostty_source();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    for path in ["src", "pkg", "build.zig", "build.zig.zon", "include"] {
        println!("cargo:rerun-if-changed={}", source.join(path).display());
    }
    println!("cargo:rerun-if-env-changed=ZIG");

    let lib = build_library(&source, &out);
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-lib=c++");
    }

    generate_bindings(&source, &out);
}
