//! Everything Polar Chat knows that is not UI and not specific to one harness:
//! the shared event vocabulary, the harness interface, threads, and storage.

pub mod draft;
pub mod event;
pub mod harness;
pub mod paths;
pub mod runtime;
pub mod settings;
pub mod store;
pub mod thread;
pub mod transcript;

pub use draft::Draft;
pub use event::{
    Decision, FileChange, HarnessEvent, Image, Item, ItemKind, PermissionMode, Request,
    RequestKind, Response, SessionRef, ToolStatus, TurnOutcome,
};
pub use harness::{
    Capabilities, Harness, HarnessId, HarnessRegistry, Session, SessionHandle, SessionOptions,
};
pub use runtime::{Sent, ThreadRuntime, Update};
pub use settings::Settings;
pub use store::ThreadStore;
pub use thread::{DEFAULT_TITLE, ThreadId, ThreadMeta};
pub use transcript::{Change, Transcript};
