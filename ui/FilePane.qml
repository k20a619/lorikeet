import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// A file shown where the message is, with the way back to it above.
Rectangle {
    id: root
    objectName: "looker"
    property bool opened: false
    property string title
    property string status // such as where the file was saved
    property var file: null
    property string html
    property string pdf
    readonly property bool typing: opened && (shown.item?.asking ?? false)
    property Item before: null // had the keyboard until now
    signal openFile(var file)
    signal saveFile(var file)

    function show(f, r) {
        close()
        if (!before) before = Window.activeFocusItem
        file = f
        title = r.name
        html = r.html ?? ""
        pdf = r.pdf ?? ""
        opened = true
        takeKeys()
    }
    // For the window's scrolling keys, when the keyboard is somewhere else.
    function scrollPage(by) { if (pdf) shown.item?.scrollPage(by); else shown.item?.scrollBy(by * 0.9) }
    function scrollTo(y) { shown.item?.scrollTo(y) }
    function takeKeys() { if (!opened) return; if (pdf) shown.item?.takeKeys(); else back.forceActiveFocus() }
    function close() {
        if (!opened) return
        if (pdf) shown.item?.leave()
        opened = false
        before?.forceActiveFocus()
        before = null
    }

    visible: opened
    color: Kirigami.Theme.backgroundColor
    Keys.onShortcutOverride: event => event.accepted = event.key === Qt.Key_Escape
    Keys.onEscapePressed: close()
    // Nothing gets through to the message underneath.
    MouseArea { anchors.fill: parent; acceptedButtons: Qt.AllButtons; hoverEnabled: true; onWheel: event => event.accepted = true }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0
        Kirigami.Separator { Layout.fillWidth: true }
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            QQC2.ToolButton { id: back; objectName: "backToMessage"; icon.name: "go-previous"; text: qsTr("Back to message"); onClicked: root.close() }
            QQC2.Label { Layout.fillWidth: true; text: root.title; textFormat: Text.PlainText; elide: Text.ElideMiddle; horizontalAlignment: Text.AlignHCenter; font.bold: true }
            QQC2.ToolButton { icon.name: "document-open"; text: qsTr("Open"); onClicked: root.openFile(root.file); QQC2.ToolTip.visible: hovered; QQC2.ToolTip.text: qsTr("Open in another app") }
            QQC2.ToolButton { icon.name: "document-save"; text: qsTr("Save"); onClicked: root.saveFile(root.file); QQC2.ToolTip.visible: hovered; QQC2.ToolTip.text: qsTr("Save to Downloads") }
        }
        QQC2.Label {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            visible: text !== ""
            text: root.status
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            horizontalAlignment: Text.AlignHCenter
        }
        Kirigami.Separator { Layout.fillWidth: true }
        Loader {
            id: shown
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: root.opened
            source: root.pdf ? "PdfView.qml" : "HtmlView.qml"
            onLoaded: root.pdf ? item.show(root.pdf) : item.show(root.html, false)
        }
    }
}
