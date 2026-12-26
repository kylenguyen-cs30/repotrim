use super::braced;

pub fn prune(source: &str) -> String {
    braced::prune(
        tree_sitter_rust::LANGUAGE.into(),
        source,
        &["function_item"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_structs_traits_impl_headers_and_prunes_function_bodies() {
        let source = r#"use std::fmt;

pub struct Config {
    pub name: String,
}

pub trait Runner {
    fn run(&self) -> Result<(), String>;
}

impl Runner for Config {
    fn run(&self) -> Result<(), String> {
        let secret = 42;
        println!("{secret}");
        Ok(())
    }
}

pub fn helper(value: u32) -> u32 {
    value * 2
}
"#;
        let pruned = prune(source);
        assert!(pruned.contains("use std::fmt;"));
        assert!(pruned.contains("pub struct Config"));
        assert!(pruned.contains("fn run(&self) -> Result<(), String>;"));
        assert!(pruned.contains("fn run(&self) -> Result<(), String> { … }"));
        assert!(pruned.contains("pub fn helper(value: u32) -> u32 { … }"));
        assert!(!pruned.contains("let secret = 42"));
        assert!(!pruned.contains("value * 2"));
    }
}
