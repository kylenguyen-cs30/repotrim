use super::braced;

pub fn prune(source: &str) -> String {
    braced::prune(
        tree_sitter_go::LANGUAGE.into(),
        source,
        &["function_declaration", "method_declaration"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_signatures_types_and_imports_and_prunes_bodies() {
        let source = r#"package main

import "fmt"

type Server struct {
    port int
}

func (s *Server) Start() error {
    secret := 42
    fmt.Println(secret)
    return nil
}

func greet(name string) string {
    return "hello " + name
}
"#;
        let pruned = prune(source);
        assert!(pruned.contains("import \"fmt\""));
        assert!(pruned.contains("type Server struct"));
        assert!(pruned.contains("func (s *Server) Start() error { … }"));
        assert!(pruned.contains("func greet(name string) string { … }"));
        assert!(!pruned.contains("secret := 42"));
        assert!(!pruned.contains("return \"hello \""));
    }
}
