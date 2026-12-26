use std::fs;
use std::path::{Path, PathBuf};

use repotrim::{build_graph, render_file};

fn temp_repo(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("repotrim-lang-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn node_content(path: &Path, focal: bool) -> String {
    let source = fs::read_to_string(path).unwrap();
    render_file(path, &source, focal)
}

#[test]
fn go_graph_and_pruning() {
    let dir = temp_repo("go");
    write(&dir, "go.mod", "module example.com/demo\n\ngo 1.22\n");
    write(
        &dir,
        "cmd/app/main.go",
        "package main\nimport \"example.com/demo/internal/store\"\nfunc main() { println(store.Open()) }\n",
    );
    write(
        &dir,
        "internal/store/db.go",
        "package store\nfunc Open() int {\n    secret := 42\n    return secret\n}\n",
    );
    let root = dir.canonicalize().unwrap();
    let entry = root.join("cmd/app/main.go");
    let dep = root.join("internal/store/db.go");
    let graph = build_graph(std::slice::from_ref(&entry)).unwrap();
    assert_eq!(
        graph
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>(),
        vec![entry.clone(), dep.clone()]
    );
    assert!(node_content(&entry, true).contains("store.Open()"));
    let pruned = node_content(&dep, false);
    assert!(pruned.contains("func Open() int { … }"));
    assert!(!pruned.contains("secret := 42"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rust_graph_and_pruning() {
    let dir = temp_repo("rust");
    write(&dir, "Cargo.toml", "[package]\nname = \"demo\"\n");
    write(
        &dir,
        "src/main.rs",
        "mod util;\nfn main() {\n    println!(\"{}\", util::greet());\n}\n",
    );
    write(
        &dir,
        "src/util.rs",
        "pub fn greet() -> &'static str {\n    let secret = \"hello\";\n    secret\n}\n",
    );
    let root = dir.canonicalize().unwrap();
    let entry = root.join("src/main.rs");
    let dep = root.join("src/util.rs");
    let graph = build_graph(std::slice::from_ref(&entry)).unwrap();
    assert_eq!(
        graph
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>(),
        vec![entry.clone(), dep.clone()]
    );
    let pruned = node_content(&dep, false);
    assert!(pruned.contains("pub fn greet() -> &'static str { … }"));
    assert!(!pruned.contains("let secret = \"hello\""));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn c_and_cpp_graphs_and_pruning() {
    let dir = temp_repo("cfamily");
    write(&dir, "CMakeLists.txt", "project(demo)\n");
    write(
        &dir,
        "src/main.c",
        "#include \"util.h\"\nint main(void) { return add(1, 2); }\n",
    );
    write(
        &dir,
        "src/util.h",
        "static int add(int a, int b) {\n    int secret = a + b;\n    return secret;\n}\n",
    );
    write(
        &dir,
        "src/main.cpp",
        "#include \"shape.hpp\"\nint main() { return area(); }\n",
    );
    write(
        &dir,
        "src/shape.hpp",
        "int area() {\n    int secret = 42;\n    return secret;\n}\n",
    );
    let root = dir.canonicalize().unwrap();

    let c_entry = root.join("src/main.c");
    let c_dep = root.join("src/util.h");
    let c_graph = build_graph(std::slice::from_ref(&c_entry)).unwrap();
    assert_eq!(
        c_graph
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>(),
        vec![c_entry, c_dep.clone()]
    );
    let c_pruned = node_content(&c_dep, false);
    assert!(c_pruned.contains("static int add(int a, int b) { … }"));
    assert!(!c_pruned.contains("secret = a + b"));

    let cpp_entry = root.join("src/main.cpp");
    let cpp_dep = root.join("src/shape.hpp");
    let cpp_graph = build_graph(std::slice::from_ref(&cpp_entry)).unwrap();
    assert_eq!(
        cpp_graph
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>(),
        vec![cpp_entry, cpp_dep.clone()]
    );
    let cpp_pruned = node_content(&cpp_dep, false);
    assert!(cpp_pruned.contains("int area() { … }"));
    assert!(!cpp_pruned.contains("secret = 42"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn java_graph_and_pruning() {
    let dir = temp_repo("java");
    write(&dir, "pom.xml", "<project/>");
    write(
        &dir,
        "src/main/java/com/demo/App.java",
        "package com.demo;\nimport com.demo.util.Helper;\npublic class App {\n    public static void main(String[] args) { Helper.run(); }\n}\n",
    );
    write(
        &dir,
        "src/main/java/com/demo/util/Helper.java",
        "package com.demo.util;\npublic class Helper {\n    public static void run() {\n        int secret = 42;\n    }\n}\n",
    );
    let root = dir.canonicalize().unwrap();
    let entry = root.join("src/main/java/com/demo/App.java");
    let dep = root.join("src/main/java/com/demo/util/Helper.java");
    let graph = build_graph(std::slice::from_ref(&entry)).unwrap();
    assert_eq!(
        graph
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>(),
        vec![entry, dep.clone()]
    );
    let pruned = node_content(&dep, false);
    assert!(pruned.contains("public static void run() { … }"));
    assert!(!pruned.contains("int secret = 42"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn csharp_graph_and_pruning() {
    let dir = temp_repo("csharp");
    write(&dir, "src/App/App.csproj", "<Project/>");
    write(
        &dir,
        "src/App/Services/UserService.cs",
        "using App.Models;\nnamespace App.Services;\npublic class UserService {\n    public User Load() {\n        var secret = 42;\n        return new User();\n    }\n}\n",
    );
    write(
        &dir,
        "src/App/Models/User.cs",
        "namespace App.Models;\npublic class User {\n    public string Name { get; set; }\n}\n",
    );
    let root = dir.canonicalize().unwrap();
    let entry = root.join("src/App/Services/UserService.cs");
    let dep = root.join("src/App/Models/User.cs");
    let graph = build_graph(std::slice::from_ref(&entry)).unwrap();
    assert_eq!(
        graph
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>(),
        vec![entry, dep.clone()]
    );
    let pruned = node_content(&dep, false);
    assert!(pruned.contains("public class User"));
    assert!(pruned.contains("public string Name { get; set; }"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn html_css_and_js_graph() {
    let dir = temp_repo("web");
    write(
        &dir,
        "index.html",
        "<html><head><link rel=\"stylesheet\" href=\"styles/site.css\"></head><body><script src=\"scripts/app.js\"></script></body></html>\n",
    );
    write(
        &dir,
        "styles/site.css",
        "@import \"base.css\";\nbody { color: black; }\n",
    );
    write(&dir, "styles/base.css", "body { margin: 0; }\n");
    write(
        &dir,
        "scripts/app.js",
        "function boot() {\n    const secret = 42;\n    return secret;\n}\nboot();\n",
    );
    let root = dir.canonicalize().unwrap();
    let entry = root.join("index.html");
    let css = root.join("styles/site.css");
    let js = root.join("scripts/app.js");
    let base_css = root.join("styles/base.css");
    let graph = build_graph(std::slice::from_ref(&entry)).unwrap();
    let paths: Vec<PathBuf> = graph.files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(
        paths,
        vec![entry.clone(), css.clone(), js.clone(), base_css.clone()]
    );

    let pruned_js = node_content(&js, false);
    assert!(pruned_js.contains("function boot() { … }"));
    assert!(!pruned_js.contains("const secret = 42"));
    // CSS is kept intact, including its local @import.
    let css_content = node_content(&css, false);
    assert!(css_content.contains("@import \"base.css\";"));
    let _ = fs::remove_dir_all(&dir);
}
