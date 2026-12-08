#include "bridge.h"
#include "portal.h"

#include <QClipboard>
#include <QCoreApplication>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusUnixFileDescriptor>
#include <QDir>
#include <QEventLoop>
#include <QFileInfo>
#include <QGuiApplication>
#include <QImage>
#include <QMetaObject>
#include <QMouseEvent>
#include <QOffscreenSurface>
#include <QOpenGLContext>
#include <QOpenGLFramebufferObject>
#include <QOpenGLFunctions>
#include <QQmlApplicationEngine>
#include <QQmlComponent>
#include <QQuickGraphicsDevice>
#include <QQuickItem>
#include <QQuickRenderControl>
#include <QQuickRenderTarget>
#include <QQuickWindow>
#include <QScreen>
#include <QSocketNotifier>
#include <QStandardPaths>
#include <QSurfaceFormat>
#include <QUrl>
#include <QUuid>
#include <QVariantMap>

#include <cerrno>
#include <cstring>
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <unistd.h>

namespace {

constexpr uint32_t CLIENT_CONFIG = 1;
constexpr uint32_t CLIENT_POINTER = 2;

constexpr uint32_t SERVER_BUFFER = 1;
constexpr uint32_t SERVER_FRAME = 2;

constexpr unsigned int kGlBgra = 0x80E1;

int create_memfd(const char *name)
{
#ifdef SYS_memfd_create
    return static_cast<int>(syscall(SYS_memfd_create, name, 1u /* MFD_CLOEXEC */));
#else
    Q_UNUSED(name);
    return -1;
#endif
}

QString resolve_display_socket_path()
{
    QString runtimeDir = QString::fromLocal8Bit(qgetenv("XDG_RUNTIME_DIR"));
    if (runtimeDir.isEmpty())
        runtimeDir = QDir::tempPath();
    const QString dir = runtimeDir + QStringLiteral("/undertow");
    QDir().mkpath(dir);
    return dir + QStringLiteral("/display.sock");
}

} // namespace

DisplayBridge::DisplayBridge(QQmlApplicationEngine *engine, QObject *parent)
    : QObject(parent)
    , m_engine(engine)
    , m_socketPath(resolve_display_socket_path())
{
    connect(&m_ticker, &QTimer::timeout, this, &DisplayBridge::onRenderTick);
    m_idleTimer.setSingleShot(true);
    m_idleTimer.setInterval(1500);
    connect(&m_idleTimer, &QTimer::timeout, this, &DisplayBridge::onIdleCooldown);
}

DisplayBridge::~DisplayBridge()
{
    m_ticker.stop();
    m_idleTimer.stop();
    closeClient();

    if (m_acceptNotifier) {
        delete m_acceptNotifier;
        m_acceptNotifier = nullptr;
    }
    if (m_listenFd >= 0) {
        ::close(m_listenFd);
        m_listenFd = -1;
        ::unlink(m_socketPath.toLocal8Bit().constData());
    }

    destroyShmSlots();

    if (m_glCtx && m_offscreen)
        m_glCtx->makeCurrent(m_offscreen);
    delete m_rootItem;
    delete m_fbo;
    delete m_win;
    delete m_rc;
    if (m_glCtx)
        m_glCtx->doneCurrent();
    delete m_offscreen;
    delete m_glCtx;
}

void DisplayBridge::startListening()
{
    if (m_listenFd >= 0)
        return;

    const QByteArray pathBytes = m_socketPath.toLocal8Bit();
    if (pathBytes.size() >= static_cast<qsizetype>(sizeof(sockaddr_un::sun_path))) {
        qWarning("undertow: display socket path too long: %s", pathBytes.constData());
        return;
    }

    int fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0)
        return;

    ::unlink(pathBytes.constData());
    sockaddr_un addr{};
    addr.sun_family = AF_UNIX;
    std::memcpy(addr.sun_path, pathBytes.constData(), static_cast<size_t>(pathBytes.size()));

    if (::bind(fd, reinterpret_cast<sockaddr *>(&addr), sizeof(addr)) < 0 || ::listen(fd, 4) < 0) {
        qWarning("undertow: could not bind display socket %s: %s", pathBytes.constData(), std::strerror(errno));
        ::close(fd);
        return;
    }

    m_listenFd = fd;
    m_acceptNotifier = new QSocketNotifier(m_listenFd, QSocketNotifier::Read, this);
    connect(m_acceptNotifier, &QSocketNotifier::activated, this, &DisplayBridge::onAcceptClient);
}

void DisplayBridge::setBridgeSource(const QString &source)
{
    m_bridgeSource = source;
    if (m_rootItem)
        m_rootItem->setProperty("bridgeSource", m_bridgeSource);
}

void DisplayBridge::setUrl(const QString &url)
{
    if (m_url == url)
        return;
    m_url = url;
    m_pageReady = false;
    if (m_rootItem)
        m_rootItem->setProperty("currentUrl", m_url);
}

void DisplayBridge::setPaused(bool paused)
{
    if (m_paused == paused)
        return;
    m_paused = paused;
    if (m_rootItem)
        m_rootItem->setProperty("paused", m_paused);
    updateTickerState();
}

void DisplayBridge::emitEvent(const QString &event, const QString &detailJson)
{
    if (!m_rootItem)
        return;
    QMetaObject::invokeMethod(
        m_rootItem,
        "emit",
        Q_ARG(QVariant, event),
        Q_ARG(QVariant, detailJson)
    );
}

void DisplayBridge::reload()
{
    if (!m_rootItem)
        return;
    m_pageReady = false;
    QMetaObject::invokeMethod(m_rootItem, "reloadView");
}

void DisplayBridge::copyCommand(const QString &text)
{
    if (auto *cb = QGuiApplication::clipboard())
        cb->setText(text);
}

void DisplayBridge::onAcceptClient()
{
    while (true) {
        int cfd = ::accept4(m_listenFd, nullptr, nullptr, SOCK_NONBLOCK | SOCK_CLOEXEC);
        if (cfd < 0)
            break;

        // Replace any previous stale display client.
        closeClient();
        m_clientFd = cfd;
        m_clientNotifier = new QSocketNotifier(m_clientFd, QSocketNotifier::Read, this);
        connect(m_clientNotifier, &QSocketNotifier::activated, this, &DisplayBridge::onClientReadable);
        emit activeChanged();
        updateTickerState();
    }
}

void DisplayBridge::closeClient()
{
    const bool wasActive = (m_clientFd >= 0);
    if (m_clientNotifier) {
        m_clientNotifier->setEnabled(false);
        delete m_clientNotifier;
        m_clientNotifier = nullptr;
    }
    if (m_clientFd >= 0) {
        ::close(m_clientFd);
        m_clientFd = -1;
    }
    if (wasActive) {
        m_boosted = false;
        emit activeChanged();
        updateTickerState();
    }
}

void DisplayBridge::onClientReadable()
{
    while (m_clientFd >= 0) {
        uint32_t msg[4] = {};
        const ssize_t n = ::recv(m_clientFd, msg, sizeof(msg), MSG_DONTWAIT);
        if (n == 0) {
            closeClient();
            return;
        }
        if (n < 0) {
            if (errno == EAGAIN || errno == EWOULDBLOCK)
                return;
            closeClient();
            return;
        }
        if (n < static_cast<ssize_t>(sizeof(msg)))
            continue;

        if (msg[0] == CLIENT_CONFIG) {
            const int w = qBound(320, static_cast<int>(msg[1]), 7680);
            const int h = qBound(240, static_cast<int>(msg[2]), 4320);
            const int fps = msg[3] > 0 ? qBound(1, static_cast<int>(msg[3]), 60) : 30;
            m_idleFps = fps;
            if (ensureOffscreen(w, h)) {
                sendBuffersToClient();
                updateTickerState();
            }
        } else if (msg[0] == CLIENT_POINTER) {
            forwardPointer(msg[1], msg[2], msg[3]);
        }
    }
}

void DisplayBridge::forwardPointer(uint32_t x, uint32_t y, uint32_t kind)
{
    if (!m_win || m_width <= 0 || m_height <= 0)
        return;

    // Flip Y back to match the Y-flipped root item inside the offscreen window.
    const QPointF pos(static_cast<qreal>(x), static_cast<qreal>(m_height - 1) - static_cast<qreal>(y));

    if (kind == 0) {
        QMouseEvent ev(QEvent::MouseMove, pos, pos, Qt::NoButton, Qt::NoButton, Qt::NoModifier);
        QCoreApplication::sendEvent(m_win, &ev);
    } else if (kind == 1) {
        QMouseEvent ev(QEvent::MouseButtonPress, pos, pos, Qt::LeftButton, Qt::LeftButton, Qt::NoModifier);
        QCoreApplication::sendEvent(m_win, &ev);
    } else if (kind == 2) {
        QMouseEvent ev(QEvent::MouseButtonRelease, pos, pos, Qt::LeftButton, Qt::NoButton, Qt::NoModifier);
        QCoreApplication::sendEvent(m_win, &ev);
    }

    if (!m_boosted && m_idleFps < 60) {
        m_boosted = true;
        updateTickerState();
    }
    m_idleTimer.start();
}

void DisplayBridge::onIdleCooldown()
{
    if (m_boosted) {
        m_boosted = false;
        updateTickerState();
    }
}

bool DisplayBridge::ensureOffscreen(int width, int height)
{
    if (!m_glCtx) {
        QSurfaceFormat fmt;
        fmt.setDepthBufferSize(24);
        fmt.setStencilBufferSize(8);

        m_glCtx = new QOpenGLContext();
        m_glCtx->setFormat(fmt);
        if (!m_glCtx->create()) {
            qWarning("undertow: failed to create offscreen OpenGL context");
            delete m_glCtx;
            m_glCtx = nullptr;
            return false;
        }

        m_offscreen = new QOffscreenSurface();
        m_offscreen->setFormat(m_glCtx->format());
        m_offscreen->create();
        if (!m_offscreen->isValid()) {
            qWarning("undertow: failed to create QOffscreenSurface");
            return false;
        }

        m_rc = new QQuickRenderControl();
        m_win = new QQuickWindow(m_rc);
        m_win->setGraphicsDevice(QQuickGraphicsDevice::fromOpenGLContext(m_glCtx));

        if (!m_glCtx->makeCurrent(m_offscreen)) {
            qWarning("undertow: makeCurrent failed for offscreen surface");
            return false;
        }
        if (!m_rc->initialize()) {
            qWarning("undertow: QQuickRenderControl::initialize failed");
            return false;
        }

        QQmlComponent comp(m_engine, QUrl(QStringLiteral("qrc:/qt/qml/dev/undertow/qml/OffscreenWall.qml")));
        QObject *obj = comp.create();
        m_rootItem = qobject_cast<QQuickItem *>(obj);
        if (!m_rootItem) {
            qWarning("undertow: failed to instantiate OffscreenWall.qml: %s", qPrintable(comp.errorString()));
            delete obj;
            return false;
        }
        m_rootItem->setParentItem(m_win->contentItem());
        connect(m_rootItem, SIGNAL(pageLoaded()), this, SLOT(onOffscreenLoaded()));

        m_rootItem->setProperty("bridgeSource", m_bridgeSource);
        m_rootItem->setProperty("paused", m_paused);
        if (!m_url.isEmpty())
            m_rootItem->setProperty("currentUrl", m_url);
    }

    if (m_width != width || m_height != height || !m_fbo)
        return resizeSurface(width, height);
    return true;
}

bool DisplayBridge::resizeSurface(int width, int height)
{
    if (!m_glCtx || !m_offscreen || !m_win || !m_rootItem)
        return false;

    if (!m_glCtx->makeCurrent(m_offscreen))
        return false;

    delete m_fbo;
    m_fbo = new QOpenGLFramebufferObject(QSize(width, height), QOpenGLFramebufferObject::CombinedDepthStencil);
    if (!m_fbo->isValid()) {
        qWarning("undertow: invalid offscreen FBO %dx%d", width, height);
        delete m_fbo;
        m_fbo = nullptr;
        return false;
    }

    m_win->setGeometry(0, 0, width, height);
    m_rootItem->setWidth(width);
    m_rootItem->setHeight(height);
    m_win->setRenderTarget(QQuickRenderTarget::fromOpenGLTexture(m_fbo->texture(), QSize(width, height)));

    if (!allocateShmSlots(width, height))
        return false;

    m_width = width;
    m_height = height;
    m_curSlot = 0;
    return true;
}

void DisplayBridge::destroyShmSlots()
{
    for (ShmSlot &s : m_slots) {
        if (s.ptr && s.ptr != MAP_FAILED)
            ::munmap(s.ptr, s.size);
        if (s.fd >= 0)
            ::close(s.fd);
        s = ShmSlot{};
    }
}

bool DisplayBridge::allocateShmSlots(int width, int height)
{
    destroyShmSlots();
    const size_t bytes = static_cast<size_t>(width) * static_cast<size_t>(height) * 4u;
    for (int i = 0; i < 2; ++i) {
        int fd = create_memfd("undertow-frame");
        if (fd < 0 || ::ftruncate(fd, static_cast<off_t>(bytes)) < 0) {
            if (fd >= 0)
                ::close(fd);
            destroyShmSlots();
            return false;
        }
        void *ptr = ::mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        if (ptr == MAP_FAILED) {
            ::close(fd);
            destroyShmSlots();
            return false;
        }
        m_slots[i] = ShmSlot{fd, ptr, bytes};
    }
    return true;
}

bool DisplayBridge::sendMessage(const uint32_t msg[4], int fdToSend)
{
    if (m_clientFd < 0)
        return false;

    iovec iov{};
    iov.iov_base = const_cast<uint32_t *>(msg);
    iov.iov_len = sizeof(uint32_t) * 4;

    msghdr hdr{};
    hdr.msg_iov = &iov;
    hdr.msg_iovlen = 1;

    char ctrlBuf[CMSG_SPACE(sizeof(int))] = {};
    if (fdToSend >= 0) {
        hdr.msg_control = ctrlBuf;
        hdr.msg_controllen = sizeof(ctrlBuf);
        cmsghdr *cmsg = CMSG_FIRSTHDR(&hdr);
        cmsg->cmsg_level = SOL_SOCKET;
        cmsg->cmsg_type = SCM_RIGHTS;
        cmsg->cmsg_len = CMSG_LEN(sizeof(int));
        std::memcpy(CMSG_DATA(cmsg), &fdToSend, sizeof(int));
    }

    const ssize_t sent = ::sendmsg(m_clientFd, &hdr, MSG_NOSIGNAL);
    if (sent < static_cast<ssize_t>(iov.iov_len)) {
        if (errno == EAGAIN || errno == EWOULDBLOCK)
            return true; // drop frame under backpressure instead of disconnecting
        closeClient();
        return false;
    }
    return true;
}

void DisplayBridge::sendBuffersToClient()
{
    if (m_clientFd < 0 || m_width <= 0 || m_height <= 0)
        return;
    for (uint32_t i = 0; i < 2; ++i) {
        const uint32_t msg[4] = {SERVER_BUFFER, i, static_cast<uint32_t>(m_width), static_cast<uint32_t>(m_height)};
        if (!sendMessage(msg, m_slots[i].fd))
            return;
    }
}

void DisplayBridge::updateTickerState()
{
    const bool needFrames = (m_clientFd >= 0 && !m_paused && m_fbo != nullptr) || m_portalPending;
    if (!needFrames) {
        m_ticker.stop();
        return;
    }
    const int fps = (m_boosted || m_portalPending) ? 60 : m_idleFps;
    const int intervalMs = qMax(16, 1000 / qMax(1, fps));
    if (!m_ticker.isActive() || m_ticker.interval() != intervalMs)
        m_ticker.start(intervalMs);
}

void DisplayBridge::onOffscreenLoaded()
{
    m_pageReady = true;
    emit pageLoaded();
}

void DisplayBridge::onRenderTick()
{
    if (!m_glCtx || !m_offscreen || !m_rc || !m_fbo)
        return;

    if (!m_glCtx->makeCurrent(m_offscreen))
        return;

    m_rc->polishItems();
    m_rc->beginFrame();
    m_rc->sync();
    m_rc->render();
    m_rc->endFrame();

    const int slot = m_curSlot;
    if (m_slots[slot].ptr) {
        m_fbo->bind();
        m_glCtx->functions()->glReadPixels(
            0, 0, m_width, m_height, kGlBgra, GL_UNSIGNED_BYTE, m_slots[slot].ptr
        );
        m_fbo->release();
    }

    if (m_clientFd >= 0 && !m_paused) {
        const uint32_t msg[4] = {
            SERVER_FRAME,
            static_cast<uint32_t>(slot),
            static_cast<uint32_t>(m_width),
            static_cast<uint32_t>(m_height)
        };
        sendMessage(msg);
    }

    if (m_portalPending) {
        if (m_pageReady)
            m_portalWarmupFrames++;
        if (m_portalWarmupFrames >= 25) {
            finishStaticPortal();
        }
    }

    m_curSlot ^= 1;
}

void DisplayBridge::applyStaticPortal()
{
    if (m_portalPending)
        return;
    if (m_url.isEmpty()) {
        emit portalResult(false, QStringLiteral("No wallpaper selected"));
        return;
    }

    int targetW = m_width;
    int targetH = m_height;
    if (targetW <= 0 || targetH <= 0) {
        if (QScreen *scr = QGuiApplication::primaryScreen()) {
            const QSize sz = scr->size() * scr->devicePixelRatio();
            targetW = qBound(640, sz.width(), 3840);
            targetH = qBound(360, sz.height(), 2160);
        } else {
            targetW = 1920;
            targetH = 1080;
        }
    }

    if (!ensureOffscreen(targetW, targetH)) {
        emit portalResult(false, QStringLiteral("Could not initialize offscreen renderer"));
        return;
    }

    m_portalPending = true;
    m_portalWarmupFrames = m_pageReady ? 18 : 0;
    emit busyChanged();
    updateTickerState();
}

void DisplayBridge::finishStaticPortal()
{
    m_portalPending = false;
    emit busyChanged();
    updateTickerState();

    const int slot = m_curSlot;
    if (!m_slots[slot].ptr || m_width <= 0 || m_height <= 0) {
        emit portalResult(false, QStringLiteral("No rendered frame available"));
        return;
    }

    QImage img(
        reinterpret_cast<const uchar *>(m_slots[slot].ptr),
        m_width,
        m_height,
        m_width * 4,
        QImage::Format_ARGB32
    );

    const QString cacheDir = QStandardPaths::writableLocation(QStandardPaths::CacheLocation);
    QDir().mkpath(cacheDir);
    const QString pngPath = cacheDir + QStringLiteral("/portal-wallpaper.png");
    if (!img.save(pngPath, "PNG")) {
        emit portalResult(false, QStringLiteral("Failed to write snapshot image"));
        return;
    }

    const int fd = ::open(pngPath.toLocal8Bit().constData(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        emit portalResult(false, QStringLiteral("Failed to open snapshot file"));
        return;
    }

    auto bus = QDBusConnection::sessionBus();
    if (!bus.isConnected()) {
        ::close(fd);
        emit portalResult(false, QStringLiteral("Session D-Bus unavailable"));
        return;
    }

    QString sender = bus.baseService();
    if (sender.startsWith(QLatin1Char(':')))
        sender.remove(0, 1);
    sender.replace(QLatin1Char('.'), QLatin1Char('_'));

    const QString token = QStringLiteral("undertow_wp_") + QUuid::createUuid().toString(QUuid::Id128);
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

    QDBusUnixFileDescriptor dbusFd(fd);
    ::close(fd);

    QVariantMap options;
    options.insert(QStringLiteral("handle_token"), token);
    options.insert(QStringLiteral("show-preview"), false);
    options.insert(QStringLiteral("set-on"), QStringLiteral("background"));

    QDBusMessage msg = QDBusMessage::createMethodCall(
        QStringLiteral("org.freedesktop.portal.Desktop"),
        QStringLiteral("/org/freedesktop/portal/desktop"),
        QStringLiteral("org.freedesktop.portal.Wallpaper"),
        QStringLiteral("SetWallpaperFile")
    );
    msg << QString() << QVariant::fromValue(dbusFd) << options;

    QDBusMessage reply = bus.call(msg);
    if (reply.type() == QDBusMessage::ErrorMessage) {
        emit portalResult(false, QStringLiteral("Wallpaper portal error: ") + reply.errorMessage());
        return;
    }

    if (!listener.received) {
        QTimer timer;
        timer.setSingleShot(true);
        QObject::connect(&timer, &QTimer::timeout, &loop, &QEventLoop::quit);
        timer.start(15000);
        loop.exec();
    }

    if (listener.received && listener.code == 0) {
        emit portalResult(true, QStringLiteral("Applied static wallpaper via desktop portal"));
    } else if (listener.received && listener.code == 1) {
        emit portalResult(false, QStringLiteral("Wallpaper portal request cancelled"));
    } else {
        emit portalResult(false, QStringLiteral("Desktop portal did not accept wallpaper"));
    }
}
