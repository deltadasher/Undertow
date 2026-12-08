// Application startup and XDG Background portal bridge.
// cxx-qt-lib only offers QGuiApplication, but the tray icon needs a QApplication
// on Plasma (its status-notifier backend builds a QMenu), so these helpers live in C++.
#pragma once

/// Creates the application, loads Main.qml and runs the event loop until quit.
int undertow_run();

/// Requests background autostart via org.freedesktop.portal.Background (Flatpak).
/// Returns 1 if autostart is enabled, 0 if disabled/denied, -1 on D-Bus failure.
int undertow_request_background(bool enable);
