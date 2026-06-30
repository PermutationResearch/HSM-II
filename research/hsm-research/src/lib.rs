//! Research-module ownership metadata for A2.
//!
//! This crate is the landing zone for research/prototype modules as they move
//! out of the root product crate. The current slice is metadata-only so root
//! imports keep compiling while ownership becomes explicit.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResearchModule {
    pub slug: &'static str,
    pub current_root_path: &'static str,
    pub migration_status: &'static str,
}

pub const RESEARCH_MODULES: &[ResearchModule] = &[
    ResearchModule {
        slug: "cass",
        current_root_path: "src/cass",
        migration_status: "root_crate_compatibility_required",
    },
    ResearchModule {
        slug: "dream",
        current_root_path: "src/dream",
        migration_status: "root_crate_compatibility_required",
    },
    ResearchModule {
        slug: "dspy",
        current_root_path: "src/dspy.rs",
        migration_status: "root_crate_compatibility_required",
    },
    ResearchModule {
        slug: "federation",
        current_root_path: "src/federation",
        migration_status: "root_crate_compatibility_required",
    },
    ResearchModule {
        slug: "harness",
        current_root_path: "src/harness",
        migration_status: "root_crate_compatibility_required",
    },
    ResearchModule {
        slug: "kuramoto",
        current_root_path: "src/kuramoto.rs",
        migration_status: "root_crate_compatibility_required",
    },
    ResearchModule {
        slug: "prolog",
        current_root_path: "src/prolog_engine.rs",
        migration_status: "root_crate_compatibility_required",
    },
];

pub fn research_module(slug: &str) -> Option<&'static ResearchModule> {
    RESEARCH_MODULES.iter().find(|module| module.slug == slug)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn research_manifest_names_current_root_modules() {
        assert_eq!(
            research_module("cass").unwrap().current_root_path,
            "src/cass"
        );
        assert_eq!(
            research_module("prolog").unwrap().current_root_path,
            "src/prolog_engine.rs"
        );
    }
}
