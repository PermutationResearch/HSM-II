//! Optional raw-history ingestion and source-grounded belief proposals.

mod authorship;
mod extract;
mod load;
mod store;
mod types;

pub use extract::RuleExtractor;
pub use load::{load_documents, FileOptions};
pub use types::{
    Archive, Candidate, ExtractionReceipt, Extractor, Hypotheses, IngestResult, RawDocument,
    SourceReceipt,
};
