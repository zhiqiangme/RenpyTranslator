//! Read only. The workbench normally deduplicates across all scripts, so the
//! caller can also supply an isolated script root for a second extraction.
use renpy_translator_core::pretranslate::extractor::extract_game_queue;
use std::{env, io, path::Path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut output = io::stdout().lock();
    for root in env::args_os().skip(1) {
        let queue = extract_game_queue(Path::new(&root), true)?;
        if queue.stats.compiled_failed > 0 || !queue.stats.warnings.is_empty() {
            return Err(format!("提取不完整，先检查脚本或归档：{:?}", queue.stats).into());
        }
        serde_json::to_writer(&mut output, &queue.items)?;
        io::Write::write_all(&mut output, b"\n")?;
    }
    Ok(())
}
