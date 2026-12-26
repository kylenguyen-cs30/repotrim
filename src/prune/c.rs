use super::braced;

pub fn prune(source: &str) -> String {
    braced::prune(
        tree_sitter_c::LANGUAGE.into(),
        source,
        &["function_definition"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_includes_types_and_signatures_and_prunes_bodies() {
        let source = r#"#include "server.h"

typedef struct {
    int port;
} Server;

static int add(int a, int b) {
    int secret = a + b;
    return secret;
}
"#;
        let pruned = prune(source);
        assert!(pruned.contains("#include \"server.h\""));
        assert!(pruned.contains("typedef struct"));
        assert!(pruned.contains("static int add(int a, int b) { … }"));
        assert!(!pruned.contains("int secret = a + b"));
        assert!(!pruned.contains("return secret"));
    }
}
