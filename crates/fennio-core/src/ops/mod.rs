//! One file per operation. Each phase owns its files here.

// Phase A: read and understand
pub mod find;
pub mod grep;
pub mod info;
pub mod outline;
pub mod tree;
pub mod view;

// Phase B: change
pub mod apply;
pub mod change;
pub mod edit;
pub mod files;
pub mod replace;
pub mod undo;
pub mod write;

// Phase C: recover and run
pub mod checkpoint;
pub mod jobs;
pub mod run;
