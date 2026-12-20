//! Everything Polar Chat knows that is not UI and not specific to one harness:
//! the shared event vocabulary, the harness interface, threads, and storage.

pub mod event;
pub mod harness;
pub mod paths;
pub mod settings;
pub mod store;
pub mod thread;
pub mod transcript;

pub use event::{HarnessEvent, Item, ItemKind, PermissionRequest, ToolStatus};
pub use harness::{
    Decision, Harness, HarnessId, HarnessRegistry, Session, SessionHandle, SessionOptions,
};
pub use settings::Settings;
pub use store::ThreadStore;
pub use thread::{ThreadId, ThreadMeta};
pub use transcript::Transcript;
