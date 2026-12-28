import QtQuick
import QtWebEngine
import org.kde.kirigami as Kirigami

WebEngineView {
    id: view
    property int turn: 0
    property color paper: "white"
    property real room: 0 // room kept free above the mail for what the window draws over it
    property real at: 0 // how far it is scrolled; scrollPosition says nothing when a new page starts at the top
    signal followed(url link)
    function show(html, images, style) {
        Mail.fillPage(profile, html, images, (style ?? "") + "html{position:relative!important;margin-top:" + room / zoomFactor + "px!important}")
        at = 0
        turn += 1
        url = "lorikeet:message-" + turn
    }
    // A script sent before the first page is there would stop it from loading.
    // Our own few lines run apart from the page, where scripts stay switched off.
    function run(script) { if (contentsSize.height > 0) runJavaScript(script, WebEngineScript.ApplicationWorld) }
    function makeRoom() { run("document.documentElement.style.setProperty('margin-top','" + room / zoomFactor + "px','important')") }
    function scrollBy(pages) { run("scrollBy({top:innerHeight*" + pages + ",behavior:'" + (Kirigami.Units.longDuration > 1 ? "smooth" : "instant") + "'})") }
    function scrollTo(y) { run("scrollTo(0," + (y < 0 ? "document.documentElement.scrollHeight" : y / zoomFactor) + ")") }
    onRoomChanged: makeRoom()
    onContentsSizeChanged: { at = scrollPosition.y; makeRoom() } // a new page is there
    onScrollPositionChanged: at = scrollPosition.y
    onLoadingChanged: info => { if (info.status === WebEngineView.LoadSucceededStatus) { at = scrollPosition.y; makeRoom() } }

    zoomFactor: (Mail.settings.textSize ?? 100) / 100
    backgroundColor: paper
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
