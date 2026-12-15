//! Token counting with the `cl100k_base` BPE.
//!
//! `tiktoken-rs` embeds the `cl100k_base` vocabulary in the binary at compile
//! time (`include_str!` of its bundled `assets/cl100k_base.tiktoken`), so
//! counting never touches the network or downloads tokenizer data at runtime.

use std::sync::LazyLock;

use tiktoken_rs::CoreBPE;

static CL100K_BASE: LazyLock<CoreBPE> = LazyLock::new(|| {
    tiktoken_rs::cl100k_base().expect("bundled cl100k_base tokenizer should initialize")
});

/// Count tokens in `text` using the `cl100k_base` encoding.
pub fn count(text: &str) -> usize {
    CL100K_BASE.encode_ordinary(text).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_known_cl100k_base_reference_strings() {
        // Reference token counts for cl100k_base:
        // "Hello, world!" -> [9906, 11, 1917, 0]
        // "tiktoken is great!" -> [83, 1609, 5963, 374, 2294, 0]
        assert_eq!(count(""), 0);
        assert_eq!(count("hello world"), 2);
        assert_eq!(count("Hello, world!"), 4);
        assert_eq!(count("tiktoken is great!"), 6);
    }

    #[test]
    fn counts_are_deterministic() {
        let sample = "export function add(a: number, b: number): number { … }\n";
        let first = count(sample);
        for _ in 0..5 {
            assert_eq!(count(sample), first);
        }
        assert!(first > 0);
    }
}
