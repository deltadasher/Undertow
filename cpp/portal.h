#pragma once

#include <QEventLoop>
#include <QObject>
#include <QVariantMap>

class PortalResponse : public QObject {
    Q_OBJECT
public:
    explicit PortalResponse(QEventLoop *loop, QObject *parent = nullptr)
        : QObject(parent), m_loop(loop) {}

    bool received = false;
    uint code = 2;
    QVariantMap results;

public slots:
    void onResponse(uint responseCode, const QVariantMap &responseResults)
    {
        received = true;
        code = responseCode;
        results = responseResults;
        if (m_loop)
            m_loop->quit();
    }

private:
    QEventLoop *m_loop = nullptr;
};
