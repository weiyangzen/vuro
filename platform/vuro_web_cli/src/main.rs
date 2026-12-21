// SPDX-License-Identifier: Apache-2.0
use std::{env, fs, io::Write, path::Path, process::ExitCode};

const USAGE:&str="vuro-web build <file.vuro> --interface <spec.web.json> --target wasm32-simd128,wasm32-scalar,glsl300 --out-dir <dir>";

fn publish(dir: &Path, name: &str, data: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let result = file
        .write_all(data)
        .and_then(|_| file.flush())
        .and_then(|_| fs::rename(&tmp, dir.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return Ok(());
        }
        Some("--version") => {
            println!("vuro-web {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("build") => {}
        _ => return Err(USAGE.into()),
    }
    let source = args.next().ok_or(USAGE)?;
    let (mut spec, mut target, mut dir) = (None, None, None);
    while let Some(key) = args.next() {
        let slot = match key.as_str() {
            "--interface" => &mut spec,
            "--target" => &mut target,
            "--out-dir" => &mut dir,
            _ => return Err(format!("unknown option {key}")),
        };
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {key}"))?;
        if value.is_empty() || value.starts_with("--") || slot.replace(value).is_some() {
            return Err(format!("missing or duplicate option {key}"));
        }
    }
    let spec = spec.ok_or(USAGE)?;
    let dir = dir.ok_or(USAGE)?;
    let dir = Path::new(&dir);
    let read = |file: &str| fs::read_to_string(file).map_err(|e| format!("{file}: {e}"));
    let mut files = vuro_web_cli::build(&read(&source)?, &read(&spec)?, &target.ok_or(USAGE)?)?;
    let manifest = files.remove("manifest.json").ok_or("missing manifest")?;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, data) in files {
        publish(dir, &name, &data).map_err(|e| format!("{name}: {e}"))?;
    }
    publish(dir, "manifest.json", &manifest).map_err(|e| format!("manifest.json: {e}"))?;
    println!("{}", dir.join("manifest.json").display());
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vuro-web: {e}");
            ExitCode::FAILURE
        }
    }
}
