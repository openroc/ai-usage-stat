//! Streaming zstd decoding for the `.jsonl.zstd` session files.
//!
//! The harness writes one zstd frame per record, so the files are a concatenation of
//! frames; the decoder below walks all of them and feeds complete lines to a callback
//! as they arrive.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// Reads a zstd file and calls `f` once per line (without the newline).
pub fn for_each_line(path: &Path, mut f: impl FnMut(&str)) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let decoder = zstd::stream::read::Decoder::new(BufReader::with_capacity(256 * 1024, file))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let reader = BufReader::with_capacity(256 * 1024, decoder);

    let mut line = String::new();
    let mut reader = reader;
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim_end_matches(['\n', '\r']);
                if !trimmed.is_empty() {
                    f(trimmed);
                }
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Ok(())
}

/// Reads a whole zstd file into memory.
pub fn read_all(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut decoder = zstd::stream::read::Decoder::new(file)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(out)
}
