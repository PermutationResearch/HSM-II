//! Exercise the pinned desktop renderer without building the full GPUI app.
//! Run desktop sandbox tests against both the shipped asset and the candidate
//! renderer. The two hosts use byte-identical, pinned Rust sources.
#![cfg(test)]

use std::fs;

#[path = "target/candidate/src/openui_visualization.rs"]
mod openui_visualization;
#[path = "../../../../external/company-os-desktop/crates/ui/src/openui_visualization.rs"]
mod shipped;

mod theme {
    #[derive(Default)]
    pub struct Theme;
}

mod html_visualization {
    pub const HEIGHT_TITLE_PREFIX: &str = "zeron-visual-height:";
    pub const MAX_SOURCE_BYTES: usize = 256 * 1024;

    pub struct Palette {
        pub bg: String,
        pub surface: String,
        pub text: String,
        pub muted: String,
        pub border: String,
        pub accent: String,
        pub dark: bool,
    }

    impl Palette {
        pub fn from_theme(_: &crate::theme::Theme) -> Self {
            Self {
                bg: "#101010".into(),
                surface: "#181818".into(),
                text: "#f0f0f0".into(),
                muted: "#a0a0a0".into(),
                border: "#303030".into(),
                accent: "#4c8dff".into(),
                dark: true,
            }
        }
    }
}

#[test]
fn build_browser_documents() {
    assert!(shipped::enabled() && openui_visualization::enabled());
    let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/documents");
    fs::create_dir_all(&output).unwrap();
    let source = include_str!("../../../../integrations/company-os-openui/fixtures/revenue.openui");
    let revenue = openui_visualization::themed_document(source, &theme::Theme).unwrap();
    let compiled = openui_visualization::compiled_document(&theme::Theme).unwrap();
    for (name, html) in [("revenue.html", revenue), ("compiled.html", compiled)] {
        assert!(
            html.len() < 2 * 1024 * 1024,
            "{name} exceeds inline transport limit"
        );
        let command = serde_json::json!({"cmd": "load-html", "html": &html, "id": 1});
        assert!(serde_json::to_vec(&command).unwrap().len() < 4 * 1024 * 1024);
        fs::write(output.join(name), html).unwrap();
    }
}
