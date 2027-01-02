mod config;
mod echo;
mod jingle;
mod media;
#[cfg_attr(target_os = "macos", path = "macos.rs")]
mod portal;
mod transport;
mod ui;
mod updates;
mod xmpp;

fn main() {
    let arg = std::env::args_os().nth(1);
    if arg.as_ref().is_some_and(|arg| arg == "--version") {
        println!("{}", env!("JITSI_VERSION"));
        return;
    }
    cxx_qt::init_crate!(cxx_qt_lib);
    media::ffi::init_gst();
    let check = arg.is_some_and(|arg| arg == "--verify-update");
    let status = ui::ffi::run_desktop(check);
    if check && status == 0 {
        println!("{}", env!("JITSI_VERSION"));
    }
    std::process::exit(status);
}
