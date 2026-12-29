mod config;
mod jingle;
mod media;
#[cfg_attr(target_os = "macos", path = "macos.rs")]
mod portal;
mod transport;
mod ui;
mod xmpp;

fn main() {
    cxx_qt::init_crate!(cxx_qt_lib);
    media::ffi::init_gst();
    std::process::exit(ui::ffi::run_desktop());
}
