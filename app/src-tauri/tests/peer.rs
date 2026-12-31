//! A separate target, so the Windows CI job runs these without the libraries a Tauri app loads.

#[path = "../../../src/peer.rs"]
#[allow(dead_code)]
mod peer;

#[path = "../../../src/extlog.rs"]
#[allow(dead_code)]
mod extlog;
