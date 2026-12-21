mod address;
mod agent;
mod page;
#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(target_os = "macos")]
mod web_view;

pub use address::resolve;
pub use agent::Action;
pub use page::{BrowserEvent, Color, Page, parse_css_color};
#[cfg(not(target_os = "macos"))]
pub use unsupported::WebView;
#[cfg(target_os = "macos")]
pub use web_view::WebView;
