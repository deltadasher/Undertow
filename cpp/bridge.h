#pragma once

#include <QObject>
#include <QString>
#include <QTimer>
#include <cstddef>
#include <cstdint>

class QOffscreenSurface;
class QOpenGLContext;
class QOpenGLFramebufferObject;
class QQmlApplicationEngine;
class QQuickItem;
class QQuickRenderControl;
class QQuickWindow;
class QSocketNotifier;

struct ShmSlot {
    int fd = -1;
    void *ptr = nullptr;
    size_t size = 0;
};

class DisplayBridge : public QObject {
    Q_OBJECT
    Q_PROPERTY(bool active READ active NOTIFY activeChanged)
    Q_PROPERTY(bool busy READ busy NOTIFY busyChanged)
    Q_PROPERTY(QString socketPath READ socketPath CONSTANT)

public:
    explicit DisplayBridge(QQmlApplicationEngine *engine, QObject *parent = nullptr);
    ~DisplayBridge() override;

    bool active() const { return m_clientFd >= 0; }
    bool busy() const { return m_portalPending; }
    QString socketPath() const { return m_socketPath; }

    void startListening();

    Q_INVOKABLE void setBridgeSource(const QString &source);
    Q_INVOKABLE void setUrl(const QString &url);
    Q_INVOKABLE void setPaused(bool paused);
    Q_INVOKABLE void emitEvent(const QString &event, const QString &detailJson);
    Q_INVOKABLE void reload();
    Q_INVOKABLE void applyStaticPortal();
    Q_INVOKABLE void copyCommand(const QString &text);

signals:
    void activeChanged();
    void busyChanged();
    void pageLoaded();
    void portalResult(bool ok, const QString &message);

private slots:
    void onAcceptClient();
    void onClientReadable();
    void onRenderTick();
    void onIdleCooldown();
    void onOffscreenLoaded();

private:
    bool ensureOffscreen(int width, int height);
    bool resizeSurface(int width, int height);
    void destroyShmSlots();
    bool allocateShmSlots(int width, int height);
    void closeClient();
    bool sendMessage(const uint32_t msg[4], int fdToSend = -1);
    void sendBuffersToClient();
    void updateTickerState();
    void forwardPointer(uint32_t x, uint32_t y, uint32_t kind);
    void finishStaticPortal();

    QQmlApplicationEngine *m_engine = nullptr;
    QString m_socketPath;
    int m_listenFd = -1;
    int m_clientFd = -1;
    QSocketNotifier *m_acceptNotifier = nullptr;
    QSocketNotifier *m_clientNotifier = nullptr;

    QOpenGLContext *m_glCtx = nullptr;
    QOffscreenSurface *m_offscreen = nullptr;
    QQuickRenderControl *m_rc = nullptr;
    QQuickWindow *m_win = nullptr;
    QOpenGLFramebufferObject *m_fbo = nullptr;
    QQuickItem *m_rootItem = nullptr;

    ShmSlot m_slots[2];
    int m_curSlot = 0;
    int m_width = 0;
    int m_height = 0;
    int m_idleFps = 30;
    bool m_boosted = false;

    QString m_bridgeSource;
    QString m_url;
    bool m_paused = false;
    bool m_pageReady = false;
    bool m_portalPending = false;
    int m_portalWarmupFrames = 0;

    QTimer m_ticker;
    QTimer m_idleTimer;
};
