import QtCore
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// What can be done with the open message besides reading it: its files, links, headers and printing.
Item {
    id: root
    objectName: "mailTools"
    property var mail: null
    property bool images: false
    readonly property bool busy: caution.visible || sheet.visible || looker.visible || saver.visible
    signal say(string text)
    signal saved(string path)
    signal notice(string text) // what is shown above the message; empty takes it away

    // ---- files
    function canPreview(f) { return /^image\/(png|jpe?g|gif|webp|bmp|avif)$|^text\/(plain|csv|markdown|x-log)$|^application\/(x-)?pdf$/i.test(f.mime) || /\.(png|jpe?g|gif|webp|txt|csv|md|log|pdf)$/i.test(f.name) }
    function open(f) {
        const id = mail.id
        notice(qsTr("Opening %1…").arg(f.name))
        Mail.call("open_file", {message: id, index: f.index}, (r, e) => {
            notice("")
            if (e) { say(e); return }
            if (r.unsafe) {
                caution.ask(qsTr("%1 could run on your PC").arg(f.name), qsTr("Lorikeet doesn't open this kind of file. Save it only if you know the sender and expected it."),
                            qsTr("Save to Downloads"), "document-save", () => save(f, id))
                return
            }
            if (!Mail.openFile(r.path)) say(qsTr("No app was found to open %1.").arg(f.name))
        })
    }
    function preview(f) {
        Mail.call("preview", {message: mail.id, index: f.index}, (r, e) => {
            if (e) { say(e); return }
            looker.title = r.name
            looker.file = f
            looker.html = r.html ?? ""
            looker.pdf = r.pdf ?? ""
            looker.open()
        })
    }
    function done(r, e) { if (e) { notice(""); say(e) } else saved(r.path) }
    function save(f, id) { notice(qsTr("Saving…")); Mail.call("save", {message: id ?? mail.id, index: f.index}, done) }
    function saveAll() { notice(qsTr("Saving…")); Mail.call("save_all", {message: mail.id}, (r, e) => { done(r, e); if (!e) notice(qsTr("%1 files saved to %2").arg(r.count).arg(r.path.replace(/\/[^\/]*$/, ""))) }) }
    function saveAs(f) { const id = mail.id; saver.ask(f.name, path => Mail.call("save", {message: id, index: f.index, path: path}, done)) }
    function named(ending) { return ((mail.subject || qsTr("Message")).replace(/[\/\\:*?"<>|\x00-\x1f]+/g, " ").trim().slice(0, 80) || "Message") + ending }
    function exportMail() { const id = mail.id; saver.ask(named(".eml"), path => Mail.call("export", {message: id, path: path}, done)) }
    function headers() { Mail.call("headers", {message: mail.id}, (r, e) => { if (e) say(e); else { heads.text = r.text; sheet.open() } }) }

    // ---- links
    function follow(url) {
        const odd = (mail?.falseLinks ?? []).find(l => Mail.sameLink(l.url, url.toString()))
        if (!odd) { Mail.openLink(url); return }
        caution.ask(qsTr("This link goes somewhere else"), qsTr("It reads %1, but it opens %2. That is a common trick in fake messages.").arg(odd.shows).arg(odd.opens),
                    qsTr("Open %1").arg(odd.opens), "internet-services", () => Mail.openLink(url))
    }

    // ---- printing
    property string pdf: ""
    property bool toPrinter: false
    function printMail() { make(Mail.printFile(), true) }
    function savePdf() { saver.ask(named(".pdf"), path => make(path, false)) }
    function make(path, printer) {
        if (!mail) return
        pdf = path
        toPrinter = printer
        press.title = mail.subject || qsTr("Message")
        press.html = Mail.printPage(mail)
        press.active = false
        press.active = true
    }
    Loader {
        id: press
        property string title
        property string html
        active: false
        visible: false
        width: 800
        height: 1000
        source: "HtmlView.qml"
        onLoaded: { item.zoomFactor = 1; item.show(html, root.images) }
        Connections {
            target: press.item
            function onLoadingChanged(info) {
                if (info.status === 2) press.item.printToPdf(root.pdf) // everything is there, pictures too
                else if (info.status === 3) { press.active = false; root.say(qsTr("The page couldn't be made.")) }
            }
            function onPdfPrintingFinished(path, ok) {
                if (!ok) root.say(qsTr("The page couldn't be made."))
                else if (root.toPrinter) Mail.printPdf(path, press.title)
                else root.saved(path)
                Qt.callLater(() => { press.active = false })
            }
        }
    }

    FileDialog {
        id: saver
        property var then
        function ask(name, run) {
            then = run
            selectedFile = StandardPaths.writableLocation(StandardPaths.DownloadLocation) + "/" + encodeURIComponent(name)
            open()
        }
        fileMode: FileDialog.SaveFile
        onAccepted: then(Mail.localPath(selectedFile))
    }
    QQC2.Dialog {
        id: caution
        objectName: "caution"
        property var action
        property string verb
        property string look
        function ask(heading, text, button, icon, run) { title = heading; why.text = text; verb = button; look = icon; action = run; open(); no.forceActiveFocus() }
        parent: QQC2.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent.width - 60, 440)
        modal: true
        QQC2.Label { id: why; width: parent.width; wrapMode: Text.Wrap; textFormat: Text.PlainText }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { text: caution.verb; icon.name: caution.look; onClicked: { caution.close(); caution.action() } }
            QQC2.Button { id: no; text: qsTr("Cancel"); onClicked: caution.close() }
        }
    }
    QQC2.Dialog {
        id: sheet
        objectName: "headerSheet"
        parent: QQC2.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent.width - 40, 820)
        height: Math.min(parent.height - 40, 620)
        modal: true
        title: qsTr("Message headers")
        QQC2.ScrollView {
            anchors.fill: parent
            QQC2.TextArea { id: heads; readOnly: true; selectByMouse: true; textFormat: TextEdit.PlainText; wrapMode: TextEdit.WrapAnywhere; font: Kirigami.Theme.fixedWidthFont ?? Qt.font({family: "monospace"}) }
        }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { icon.name: "edit-copy"; text: qsTr("Copy all"); onClicked: { heads.selectAll(); heads.copy(); heads.deselect() } }
            QQC2.Button { text: qsTr("Close"); onClicked: sheet.close() }
        }
    }
    QQC2.Dialog {
        id: looker
        objectName: "looker"
        property var file: null
        property string html
        property string pdf
        parent: QQC2.Overlay.overlay
        anchors.centerIn: parent
        width: parent.width - 60
        height: parent.height - 60
        modal: true
        onOpened: if (looker.pdf) shown.item?.takeKeys()
        Loader {
            id: shown
            anchors.fill: parent
            active: looker.visible
            source: looker.pdf ? "PdfView.qml" : "HtmlView.qml"
            onLoaded: looker.pdf ? item.show(looker.pdf) : item.show(looker.html, false)
            // Only when the viewer that comes with Qt was left out of the installation.
            onStatusChanged: if (status === Loader.Error) { looker.close(); root.open(looker.file) }
        }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { icon.name: "document-open"; text: qsTr("Open"); onClicked: { looker.close(); root.open(looker.file) } }
            QQC2.Button { icon.name: "document-save"; text: qsTr("Save"); onClicked: { looker.close(); root.save(looker.file) } }
            QQC2.Button { text: qsTr("Close"); onClicked: looker.close() }
        }
    }
}
