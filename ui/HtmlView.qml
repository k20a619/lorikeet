import QtQuick
import QtWebEngine

WebEngineView {
    id: view
    property int turn: 0
    signal followed(url link)
    function show(html, images) { Mail.fillPage(profile, html, images); turn += 1; url = "lorikeet:message-" + turn }

    zoomFactor: (Mail.settings.textSize ?? 100) / 100
    backgroundColor: "white"
    profile: WebEngineProfile {
        offTheRecord: true
        Component.onCompleted: Mail.attachProfile(this)
    }
    settings {
        javascriptEnabled: false
        javascriptCanOpenWindows: false
        localStorageEnabled: false
        localContentCanAccessFileUrls: false
        localContentCanAccessRemoteUrls: false
        pluginsEnabled: false
        autoLoadIconsForPage: false
        dnsPrefetchEnabled: false
        hyperlinkAuditingEnabled: false
        focusOnNavigationEnabled: false
    }
    onNavigationRequested: request => {
        if (request.url.toString().startsWith("lorikeet:message-")) return
        request.reject()
        if (request.navigationType === WebEngineNavigationRequest.LinkClickedNavigation) followed(request.url)
    }
    onNewWindowRequested: request => { if (request.userInitiated) followed(request.requestedUrl) }
    onContextMenuRequested: request => request.accepted = request.selectedText === "" && request.linkUrl.toString() === ""
    onPermissionRequested: permission => permission.deny()
}
