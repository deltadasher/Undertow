#include "shim.h"
#include "bridge.h"
#include "portal.h"

#include <QApplication>
#include <QByteArray>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusObjectPath>
#include <QEventLoop>
#include <QFileInfo>
#include <QIcon>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QQuickWebEngineProfile>
#include <QQuickWindow>
#include <QStringList>
#include <QTimer>
#include <QUrl>
#include <QUuid>
#include <QVariantMap>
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

static QString resolve_desktop_file_name()
{
    const QByteArray flatpakId = qgetenv("FLATPAK_ID").trimmed();
    if (!flatpakId.isEmpty())
        return QString::fromLocal8Bit(flatpakId);

    const QByteArray dataDirs = qgetenv("XDG_DATA_DIRS");
    const QString dirs = dataDirs.isEmpty()
        ? QStringLiteral("/usr/local/share:/usr/share")
        : QString::fromLocal8Bit(dataDirs);
    const QString appId = QStringLiteral("io.github.deltadasher.Undertow");
    for (const QString &dir : dirs.split(QLatin1Char(':'), Qt::SkipEmptyParts)) {
        if (QFileInfo::exists(dir + QStringLiteral("/applications/") + appId + QStringLiteral(".desktop")))
            return appId;
    }
    return QStringLiteral("undertow");
}

int undertow_run()
{
    static int argc = 1;
    static char name[] = "undertow";
    static char *argv[] = {name, nullptr};

    configure_lean_chromium();

    QCoreApplication::setOrganizationName(QStringLiteral("undertow"));
    QCoreApplication::setApplicationName(QStringLiteral("undertow"));
    // Ensure Qt Quick uses OpenGL so offscreen QQuickRenderControl FBOs share context with Chromium.
    QQuickWindow::setGraphicsApi(QSGRendererInterface::OpenGL);
    // Shares the GPU context between Qt Quick and Chromium; has to precede the application object.
    QtWebEngineQuick::initialize();

    QApplication app(argc, argv);
    // The daemon lives in the tray; closing the picker must not end it.
    QApplication::setQuitOnLastWindowClosed(false);
    QGuiApplication::setDesktopFileName(resolve_desktop_file_name());
    QGuiApplication::setWindowIcon(QIcon(QStringLiteral(":/qt/qml/dev/undertow/assets/undertow.svg")));

    // Keep the shared default profile strictly off-the-record with a 4 MiB RAM HTTP cache.
    if (auto *prof = QQuickWebEngineProfile::defaultProfile()) {
        prof->setHttpCacheType(QQuickWebEngineProfile::MemoryHttpCache);
        prof->setHttpCacheMaximumSize(4 * 1024 * 1024);
        prof->setPersistentCookiesPolicy(QQuickWebEngineProfile::NoPersistentCookies);
        prof->setSpellCheckEnabled(false);
    }

    QQmlApplicationEngine engine;
    DisplayBridge bridge(&engine);
    bridge.startListening();
    engine.rootContext()->setContextProperty(QStringLiteral("DisplayBridge"), &bridge);
    engine.load(QUrl(QStringLiteral("qrc:/qt/qml/dev/undertow/qml/Main.qml")));
    if (engine.rootObjects().isEmpty())
        return 1;
    return app.exec();
}

int undertow_request_background(bool enable)
{
    auto bus = QDBusConnection::sessionBus();
    if (!bus.isConnected())
        return -1;

    QString sender = bus.baseService();
    if (sender.startsWith(QLatin1Char(':')))
        sender.remove(0, 1);
    sender.replace(QLatin1Char('.'), QLatin1Char('_'));

    const QString token = QStringLiteral("undertow_") + QUuid::createUuid().toString(QUuid::Id128);
    const QString handlePath = QStringLiteral("/org/freedesktop/portal/desktop/request/%1/%2").arg(sender, token);

    QEventLoop loop;
    PortalResponse listener(&loop);
    bus.connect(
        QStringLiteral("org.freedesktop.portal.Desktop"),
        handlePath,
        QStringLiteral("org.freedesktop.portal.Request"),
        QStringLiteral("Response"),
        &listener,
        SLOT(onResponse(uint, QVariantMap))
    );

    QVariantMap options;
    options.insert(QStringLiteral("handle_token"), token);
    options.insert(QStringLiteral("reason"), QStringLiteral("Run interactive live wallpapers at login"));
    options.insert(QStringLiteral("autostart"), enable);
    options.insert(QStringLiteral("background"), true);
    if (enable) {
        options.insert(QStringLiteral("commandline"), QStringList{QStringLiteral("undertow"), QStringLiteral("--background")});
    }

    QDBusMessage msg = QDBusMessage::createMethodCall(
        QStringLiteral("org.freedesktop.portal.Desktop"),
        QStringLiteral("/org/freedesktop/portal/desktop"),
        QStringLiteral("org.freedesktop.portal.Background"),
        QStringLiteral("RequestBackground")
    );
    msg << QString() << options;

    QDBusMessage reply = bus.call(msg);
    if (reply.type() == QDBusMessage::ErrorMessage)
        return -1;

    if (!listener.received) {
        QTimer timer;
        timer.setSingleShot(true);
        QObject::connect(&timer, &QTimer::timeout, &loop, &QEventLoop::quit);
        timer.start(30000);
        loop.exec();
    }

    if (!listener.received)
        return -1;
    if (listener.code != 0)
        return 0;
    return listener.results.value(QStringLiteral("autostart"), enable).toBool() ? 1 : 0;
}
