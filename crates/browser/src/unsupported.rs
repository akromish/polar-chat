use std::convert::Infallible;
use std::ffi::c_void;
use std::ptr::NonNull;

use anyhow::{Result, bail};
use async_channel::Sender;

use crate::page::{BrowserEvent, Page};

pub struct WebView(Infallible);

impl WebView {
    pub fn new(_events: Sender<BrowserEvent>) -> Result<Self> {
        bail!("the browser needs macOS")
    }

    pub fn ns_view(&self) -> NonNull<c_void> {
        match self.0 {}
    }

    pub fn page(&self) -> Page {
        match self.0 {}
    }

    pub fn load(&self, _address: &str) -> Result<()> {
        match self.0 {}
    }

    pub fn back(&self) {
        match self.0 {}
    }

    pub fn forward(&self) {
        match self.0 {}
    }

    pub fn reload(&self) {
        match self.0 {}
    }

    pub fn stop(&self) {
        match self.0 {}
    }
}
