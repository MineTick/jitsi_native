use std::{path::PathBuf, process::Command};

fn pip_support() -> Option<Vec<PathBuf>> {
    let qt = pkg_config::Config::new()
        .atleast_version("6.9")
        .cargo_metadata(false)
        .probe("Qt6WaylandClient")
        .ok()?;
    let protocols = pkg_config::get_variable("wayland-protocols", "pkgdatadir").ok()?;
    let mut includes = Vec::new();
    let root = qt
        .include_paths
        .iter()
        .find(|p| p.ends_with("QtWaylandClient"))?
        .parent()?;
    for module in ["QtCore", "QtGui", "QtWaylandClient", "QtWaylandGlobal"] {
        let versioned = root.join(module).join(&qt.version);
        if !versioned.exists() {
            return None;
        }
        includes.extend([versioned.join(module), versioned]);
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let mut build = cc::Build::new();
    for file in [
        format!("{protocols}/stable/xdg-shell/xdg-shell.xml"),
        "src/xx-pip-v1.xml".into(),
    ] {
        println!("cargo:rerun-if-changed={file}");
        let name = std::path::Path::new(&file).file_stem()?.to_str()?;
        for (mode, ext) in [("client-header", "h"), ("private-code", "c")] {
            let path = out.join(format!("{name}.{ext}"));
            if !Command::new("wayland-scanner")
                .args([mode, &file])
                .arg(&path)
                .status()
                .ok()?
                .success()
            {
                return None;
            }
            if ext == "c" {
                build.file(path);
            }
        }
    }
    build.compile("pip_protocols");
    pkg_config::probe_library("wayland-client").unwrap();
    includes.push(out);
    Some(includes)
}

fn main() {
    let mut version = env!("CARGO_PKG_VERSION").to_owned();
    if let Some(run) = option_env!("GITHUB_RUN_NUMBER") {
        let run = run.parse::<u64>().expect("Invalid GITHUB_RUN_NUMBER");
        let end = version.find('+').unwrap_or(version.len());
        let separator = if version[..end].contains('-') {
            '.'
        } else {
            '-'
        };
        version.insert_str(end, &format!("{separator}dev.{run}"));
    }
    println!("cargo:rustc-env=JITSI_VERSION={version}");
    println!("cargo:rerun-if-changed=src/native.h");
    println!("cargo:rerun-if-changed=src/display.h");
    println!("cargo:rerun-if-changed=src/audio.h");
    println!("cargo:rerun-if-changed=src/echo.h");
    println!("cargo:rerun-if-changed=src/media_socket.h");
    let mut builder = cxx_qt_build::CxxQtBuilder::new()
        .crate_include_root(None)
        .include_dir(".")
        .qt_module("Gui")
        .qt_module("Qml")
        .qt_module("Quick")
        .file("src/ui.rs")
        .file("src/media.rs")
        .cpp_file("src/desktop.cpp")
        .cpp_file("src/audio.cpp")
        .cpp_file("src/media.cpp")
        .qrc("app.qrc");
    let macos = std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos";
    let pip = if macos {
        println!("cargo:rustc-link-arg=-Wl,-headerpad_max_install_names");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Resources/gstreamer/lib");
        let qmake = std::env::var_os("QMAKE").unwrap_or_else(|| "qmake".into());
        let plugins = Command::new(qmake)
            .args(["-query", "QT_INSTALL_PLUGINS"])
            .output()
            .expect("Failed to run qmake");
        assert!(plugins.status.success(), "Cannot locate Qt plugins");
        let plugins = String::from_utf8(plugins.stdout).unwrap();
        let plugins = plugins.trim();
        println!("cargo:rustc-link-search=native={plugins}/permissions");
        // Qt links permission checks and requests separately
        println!("cargo:rustc-link-lib=static=qdarwinmicrophonepermission");
        println!("cargo:rustc-link-arg=-Wl,-u,_QDarwinMicrophonePermissionRequest");
        println!("cargo:rustc-link-lib=static=qdarwincamerapermission");
        println!("cargo:rustc-link-arg=-Wl,-u,_QDarwinCameraPermissionRequest");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=IOKit");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        println!("cargo:rustc-link-lib=objc");
        None
    } else {
        builder = builder.qt_module("DBus");
        pip_support()
    };
    if pip.is_some() {
        builder = builder.qt_module("WaylandClient").cpp_file("src/pip.cpp");
    } else if !macos {
        println!("cargo:warning=Wayland PiP headers unavailable, using a floating window");
    }
    let includes = [
        "gstreamer-webrtc-1.0",
        "gstreamer-sdp-1.0",
        "gstreamer-app-1.0",
        "gstreamer-video-1.0",
        "gstreamer-rtp-1.0",
    ]
    .map(|name| pkg_config::probe_library(name).unwrap().include_paths);
    let nice = if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        pkg_config::Config::new()
            .atleast_version("0.1.17")
            .probe("nice")
            .ok()
    } else {
        None
    };
    // GStreamer headers do not change the Qt or CXX ABI
    unsafe {
        builder.cc_builder(|cc| {
            cc.define("JITSI_VERSION", format!("\"{version}\"").as_str());
            cc.define("GST_USE_UNSTABLE_API", None);
            if let Some(nice) = &nice {
                cc.define("JITSI_NATIVE_TCP_QUEUE", None);
                cc.includes(&nice.include_paths);
            }
            if let Some(paths) = &pip {
                cc.define("JITSI_WAYLAND_PIP", None).includes(paths);
            }
            cc.includes(includes.iter().flatten());
        })
    }
    .build();
}
