use super::braced;

pub fn prune(source: &str) -> String {
    braced::prune(
        tree_sitter_cpp::LANGUAGE.into(),
        source,
        &["function_definition"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_classes_namespaces_and_signatures_and_prunes_bodies() {
        let source = r#"#include <string>

namespace demo {

class Server {
public:
    int port() const {
        return port_;
    }

private:
    int port_;
};

int add(int a, int b) {
    int secret = a + b;
    return secret;
}

}
"#;
        let pruned = prune(source);
        assert!(pruned.contains("#include <string>"));
        assert!(pruned.contains("namespace demo"));
        assert!(pruned.contains("class Server"));
        assert!(pruned.contains("int port() const { … }"));
        assert!(pruned.contains("int add(int a, int b) { … }"));
        assert!(!pruned.contains("int secret = a + b"));
        assert!(!pruned.contains("return port_"));
    }
}
