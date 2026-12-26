use super::braced;

pub fn prune(source: &str) -> String {
    braced::prune(
        tree_sitter_java::LANGUAGE.into(),
        source,
        &[
            "method_declaration",
            "constructor_declaration",
            "compact_constructor_declaration",
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_package_imports_classes_and_signatures_and_prunes_bodies() {
        let source = r#"package demo;

import java.util.List;

public class Server {
    private final int port;

    public Server(int port) {
        this.port = port;
    }

    public int add(int a, int b) {
        int secret = a + b;
        return secret;
    }

    public List<String> names() {
        return List.of("a");
    }
}
"#;
        let pruned = prune(source);
        assert!(pruned.contains("package demo;"));
        assert!(pruned.contains("import java.util.List;"));
        assert!(pruned.contains("public class Server"));
        assert!(pruned.contains("public Server(int port) { … }"));
        assert!(pruned.contains("public int add(int a, int b) { … }"));
        assert!(pruned.contains("public List<String> names() { … }"));
        assert!(!pruned.contains("this.port = port"));
        assert!(!pruned.contains("int secret = a + b"));
    }
}
