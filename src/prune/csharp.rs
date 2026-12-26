use super::braced;

pub fn prune(source: &str) -> String {
    braced::prune(
        tree_sitter_c_sharp::LANGUAGE.into(),
        source,
        &[
            "method_declaration",
            "constructor_declaration",
            "destructor_declaration",
            "operator_declaration",
            "conversion_operator_declaration",
            "accessor_declaration",
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_usings_classes_and_signatures_and_prunes_bodies() {
        let source = r#"using System;
using System.Collections.Generic;

namespace Demo;

public class Server
{
    private readonly int port;

    public Server(int port)
    {
        this.port = port;
    }

    public int Add(int a, int b)
    {
        int secret = a + b;
        return secret;
    }

    public int Multiply(int a, int b) => a * b;
}
"#;
        let pruned = prune(source);
        assert!(pruned.contains("using System;"));
        assert!(pruned.contains("using System.Collections.Generic;"));
        assert!(pruned.contains("public class Server"));
        assert!(pruned.contains("public Server(int port)"));
        assert!(pruned.contains("public int Add(int a, int b)"));
        assert!(pruned.contains("public int Multiply(int a, int b) => …;"));
        assert_eq!(pruned.matches("{ … }").count(), 2);
        assert!(!pruned.contains("this.port = port"));
        assert!(!pruned.contains("int secret = a + b"));
        assert!(!pruned.contains("a * b"));
    }
}
