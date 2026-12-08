use cxx_qt_build::{CxxQtBuilder, QmlModule};
use std::path::Path;

fn main() {
    let mut builder = CxxQtBuilder::new_qml_module(
        QmlModule::new("dev.undertow").qml_files([
            "qml/Main.qml",
            "qml/WallWindow.qml",
            "qml/OffscreenWall.qml",
            "qml/Picker.qml",
            "qml/PropEditor.qml",
        ]),
    )
    .file("src/backend.rs")
    .cpp_file("cpp/portal.h")
    .cpp_file("cpp/bridge.h")
    .cpp_file("cpp/bridge.cpp")
    .cpp_file("cpp/shim.cpp")
    .include_dir("cpp")
    .qrc_resources(["assets/undertow.svg"])
    .qt_module("DBus")
    .qt_module("Gui")
    .qt_module("OpenGL")
    .qt_module("Widgets")
    .qt_module("Quick");

    // In Flatpak (io.qt.qtwebengine.BaseApp), QtWebEngine is installed under /app
    // instead of qmake's QT_INSTALL_LIBS (/usr), where qt-build-utils looks for .prl files.
    if Path::new("/app/include/QtWebEngineQuick").is_dir() {
        let extra = "/app/include:/app/include/QtWebEngineQuick:/app/include/QtWebEngineCore";
        let merged = match std::env::var("CPLUS_INCLUDE_PATH") {
            Ok(cur) if !cur.is_empty() => format!("{extra}:{cur}"),
            _ => extra.to_string(),
        };
        std::env::set_var("CPLUS_INCLUDE_PATH", merged);
        if let Ok(arch) = std::env::var("FLATPAK_ARCH") {
            println!("cargo::rustc-link-search=/app/lib/{arch}-linux-gnu");
        }
        println!("cargo::rustc-link-search=/app/lib");
        println!("cargo::rustc-link-lib=Qt6WebEngineQuick");
        println!("cargo::rustc-link-lib=Qt6WebEngineCore");
    } else {
        builder = builder.qt_module("WebEngineQuick");
    }

    builder.build();
}
