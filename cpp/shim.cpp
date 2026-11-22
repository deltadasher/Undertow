#include "shim.h"

#include <QApplication>
#include <QByteArray>
#include <QIcon>
#include <QQmlApplicationEngine>
#include <QQuickWebEngineProfile>
#include <QUrl>
#include <QtWebEngineQuick>

static void configure_lean_chromium()
{
    // Strip unused desktop browser subsystems (sync, media router, extra renderers,
    // extra raster workers, oversized V8 heap) while preserving full GPU WebGL2/Canvas2D.
    const QByteArray leanFlags = QByteArrayLiteral(
        "--renderer-process-limit=1 "
        "--num-raster-threads=1 "
        "--js-flags=--max-old-space-size=96 "
        "--mute-audio "
        "--no-first-run "
        "--no-default-browser-check "
        "--disable-background-networking "
        "--disable-component-update "
        "--disable-domain-reliability "
        "--disable-sync "
        "--disable-translate "
        "--disable-extensions "
        "--disable-notifications "
        "--disable-breakpad "
        "--disable-speech-api "
        "--disable-features=MediaRouter,AutofillServerCommunication,Translate,"
        "OptimizationHints,InterestFeedContentSuggestions,AudioServiceOutOfProcess"
    );

    const QByteArray existing = qgetenv("QTWEBENGINE_CHROMIUM_FLAGS").trimmed();
    const QByteArray merged = existing.isEmpty() ? leanFlags : (leanFlags + ' ' + existing);
    qputenv("QTWEBENGINE_CHROMIUM_FLAGS", merged);
}

int undertow_run()
{
    static int argc = 1;
    static char name[] = "undertow";
    static char *argv[] = {name, nullptr};

    configure_lean_chromium();

    QCoreApplication::setOrganizationName(QStringLiteral("undertow"));
    QCoreApplication::setApplicationName(QStringLiteral("undertow"));
    // Shares the GPU context between Qt Quick and Chromium; has to precede the application object.
    QtWebEngineQuick::initialize();

    QApplication app(argc, argv);
    // The daemon lives in the tray; closing the picker must not end it.
    QApplication::setQuitOnLastWindowClosed(false);
    QGuiApplication::setDesktopFileName(QStringLiteral("undertow"));
    QGuiApplication::setWindowIcon(QIcon(QStringLiteral(":/qt/qml/dev/undertow/assets/undertow.svg")));

    // Keep the shared default profile strictly off-the-record with a 4 MiB RAM HTTP cache.
    if (auto *prof = QQuickWebEngineProfile::defaultProfile()) {
        prof->setHttpCacheType(QQuickWebEngineProfile::MemoryHttpCache);
        prof->setHttpCacheMaximumSize(4 * 1024 * 1024);
        prof->setPersistentCookiesPolicy(QQuickWebEngineProfile::NoPersistentCookies);
        prof->setSpellCheckEnabled(false);
    }

    QQmlApplicationEngine engine;
    engine.load(QUrl(QStringLiteral("qrc:/qt/qml/dev/undertow/qml/Main.qml")));
    if (engine.rootObjects().isEmpty())
        return 1;
    return app.exec();
}
