// SPDX-License-Identifier: MIT
//! LBF Keys — shows key combinations (and optionally typing and mouse buttons) on screen.
//!
//! Privacy: the low-level hooks exist only while LBF Keys runs; the hook callbacks just
//! post the key to the overlay window and return. Nothing is written anywhere. Typed text
//! is off by default and never shown while a password field has focus.
#![windows_subsystem = "windows"]

mod field;
mod overlay;
mod press;

use lbf_core::{AppPaths, CommonSettings, ToolInfo, settings as cfg, single_instance};

pub const TOOL: ToolInfo = ToolInfo { id: "keys", name: "LBF Keys", version: env!("CARGO_PKG_VERSION") };
pub const WINDOW_CLASS: &str = "LBF.Keys.Overlay";
const FTL: &[(&str, &str)] = &[("en", include_str!("../i18n/en/lbfkeys.ftl")), ("fa", include_str!("../i18n/fa/lbfkeys.ftl"))];

fn main() {
    let paths = AppPaths::new(TOOL.id);
    let mut common: CommonSettings = cfg::load(&paths.common_file);
    if let Ok(l) = std::env::var("LBF_LANG") {
        common.language = Some(l);
    }
    lbf_i18n::init(FTL, common.language.as_deref());
    lbf_core::crash::install(TOOL, &paths);
    let instance = single_instance::SingleInstance::acquire(TOOL.id);
    if !instance.is_primary() {
        // Already showing keys; it says so.
        single_instance::forward_to_primary(WINDOW_CLASS, &["--show".to_string()]);
        return;
    }
    let _com = lbf_win::com::ComGuard::sta();
    lbf_ui::init(common.theme);
    overlay::run(paths);
}
