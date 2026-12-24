use company_os_code_index::chunk::chunks;
use std::collections::BTreeSet;

/// A function long enough to stand as its own chunk.
fn function(name: &str, salt: &str) -> String {
    let body: String = (0..20)
        .map(|i| format!("    let value_{i} = compute_{salt}({i}) + offset;\n"))
        .collect();
    format!("/// Does {name}.\nfn {name}() {{\n{body}}}\n")
}

fn assert_covers(path: &str, text: &str) {
    let lines: Vec<&str> = text.lines().collect();
    let mut covered = vec![0; lines.len()];
    let mut last = 0;
    for chunk in chunks(path, text) {
        assert!(chunk.start_line > last, "{path}: chunks out of order");
        last = chunk.end_line;
        assert_eq!(
            chunk.text,
            lines[chunk.start_line - 1..chunk.end_line].join("\n"),
            "{path}: text does not match its lines"
        );
        covered[chunk.start_line - 1..chunk.end_line]
            .iter_mut()
            .for_each(|count| *count += 1);
    }
    for (line, count) in lines.iter().zip(covered) {
        assert!(
            count == 1 || (count == 0 && line.trim().is_empty()),
            "{path}: line covered {count} times: {line:?}"
        );
    }
}

#[test]
fn every_line_is_in_exactly_one_chunk() {
    let rust = [function("a", "x"), function("b", "y"), function("c", "z")].join("\n");
    let huge = format!("fn huge() {{\n{}}}\n", "    step();\n".repeat(2_000));
    let python = "import os\n\n@cache\ndef a(x):\n    return x\n\nclass B:\n    def m(self):\n        pass\n";
    let cases = [
        ("a.rs", rust.as_str()),
        ("huge.rs", &huge),
        ("a.py", python),
        (
            "a.ts",
            "export const f = (x: number) => x;\n\ninterface T { a: string }\n",
        ),
        ("a.tsx", "export const V = () => <div>hi</div>;\n"),
        ("a.js", "function f() { return 1 }\n"),
        ("a.go", "package main\n\nfunc main() {\n}\n"),
        ("A.java", "class A {\n  void m() {}\n}\n"),
        ("a.c", "int main(void) {\n  return 0;\n}\n"),
        ("a.cpp", "namespace n {\nclass C {};\n}\n"),
        ("broken.rs", "fn ( { ]] let\n\nstruct\n"),
        ("notes.md", &"text\n\n".repeat(100)),
        ("crlf.rs", "fn a() {}\r\n\r\nfn b() {}\r\n"),
        ("empty.rs", ""),
        ("blank.rs", "\n\n\n"),
    ];
    for (path, text) in cases {
        assert_covers(path, text);
    }
}

#[test]
fn editing_one_function_changes_only_its_chunk() {
    let source = |salt| [function("a", "x"), function("b", salt), function("c", "z")].join("\n");
    let hashes = |text: String| -> BTreeSet<String> {
        chunks("a.rs", &text)
            .into_iter()
            .map(|chunk| chunk.hash)
            .collect()
    };
    let (before, after) = (hashes(source("y")), hashes(source("edited")));
    assert_eq!(before.len(), 3, "one chunk per function");
    assert_eq!(before.intersection(&after).count(), 2);
}

#[test]
fn a_doc_comment_stays_with_its_function() {
    let text = [function("a", "x"), function("b", "y")].join("\n");
    let second = &chunks("a.rs", &text)[1];
    assert!(second.text.starts_with("/// Does b."), "{}", second.text);
}
