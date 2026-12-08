// Offscreen WebEngineView rendered into a GPU FBO for the Wayland display bridge
// and XDG Wallpaper Portal snapshots when wlr-layer-shell is not directly exposed.
import QtQuick
import QtWebEngine

Item {
    id: root

    property string currentUrl: ""
    property string bridgeSource: ""
    property bool paused: false

    signal pageLoaded()

    function emit(event, detailJson) {
        view.runJavaScript("window.undertow && window.undertow._emit(" + JSON.stringify(event) + "," + detailJson + ");")
    }

    function reloadView() {
        view.reload()
    }

    // Flip vertically on the GPU so glReadPixels outputs top-down XRGB8888 directly
    // for wl_shm and QImage without a CPU vertical flip pass.
    transform: Scale {
        yScale: -1
        origin.y: root.height / 2
    }

    WebEngineView {
        id: view
        anchors.fill: parent
        url: root.currentUrl
        audioMuted: true
        backgroundColor: "black"
        lifecycleState: root.paused && recommendedState !== WebEngineView.LifecycleState.Active
                        ? WebEngineView.LifecycleState.Frozen
                        : WebEngineView.LifecycleState.Active

        settings.showScrollBars: false
        settings.playbackRequiresUserGesture: false
        settings.webGLEnabled: true
        settings.accelerated2dCanvasEnabled: true
        settings.localContentCanAccessRemoteUrls: true
        settings.pluginsEnabled: false
        settings.pdfViewerEnabled: false
        settings.dnsPrefetchEnabled: false
        settings.hyperlinkAuditingEnabled: false
        settings.javascriptCanOpenWindows: false
        settings.javascriptCanAccessClipboard: false
        settings.touchIconsEnabled: false
        settings.autoLoadIconsForPage: false
        settings.screenCaptureEnabled: false
        settings.focusOnNavigationEnabled: false

        userScripts.collection: [{
            name: "undertow-bridge",
            sourceCode: root.bridgeSource,
            injectionPoint: WebEngineScript.DocumentCreation,
            worldId: WebEngineScript.MainWorld
        }]

        onContextMenuRequested: request => { request.accepted = true }
        onLoadingChanged: info => {
            if (info.status === WebEngineView.LoadSucceededStatus) {
                root.pageLoaded()
            } else if (info.status === WebEngineView.LoadFailedStatus) {
                console.error("undertow: offscreen failed to load", info.url, "-", info.errorString)
            }
        }
    }
}
